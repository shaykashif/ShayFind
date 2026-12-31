//! Small C API boundary for the same LibRaw and libheif builds as Photos.
//! Native model setup verifies both archives before extracting the libraries.
use super::{Cursor, RgbImage, bounds, raster};
use anyhow::{Context, Result, ensure};
#[cfg(unix)]
use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
#[cfg(windows)]
use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};
use std::{ffi::c_void, path::Path, ptr::null_mut, slice, sync::OnceLock};

type Ptr = *mut c_void;
type Release = unsafe extern "C" fn(Ptr);
struct Owned(Ptr, Release);
impl Drop for Owned {
    fn drop(&mut self) {
        // Release each successful allocation before unloading its library.
        unsafe { (self.1)(self.0) }
    }
}

#[cfg(windows)]
const RAW: &str = "raw_r.dll";
#[cfg(windows)]
const HEIF: &str = "libheif-75127e764628a95f6db9f5070bfc87cb.dll";
#[cfg(target_os = "linux")]
const RAW: &str = "libraw_r.so.25.0.0";
#[cfg(target_os = "linux")]
const HEIF: &str = "libheif-7a3e919c.so.1.23.0";
#[cfg(target_os = "macos")]
const RAW: &str = "libraw_r.25.0.0.dylib";
#[cfg(target_os = "macos")]
const HEIF: &str = "libheif.1.23.0.dylib";

fn load(pack: &Path, name: &str, cache: &'static OnceLock<Library>) -> Result<&'static Library> {
    let file = pack.join("lib").join(name);
    ensure!(file.is_absolute(), "expected absolute pack");
    if let Some(lib) = cache.get() {
        return Ok(lib);
    }
    ensure!(file.symlink_metadata()?.is_file(), "expected local codec");
    // The installer allowlists the DLLs. Dependency resolution excludes CWD and PATH.
    #[cfg(windows)]
    let library = unsafe {
        Library::load_with_flags(
            file,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR
                | LOAD_LIBRARY_SEARCH_SYSTEM32
                | LOAD_LIBRARY_SEARCH_APPLICATION_DIR,
        )?
    };
    #[cfg(unix)]
    let library = unsafe { Library::open(Some(file), RTLD_NOW | RTLD_LOCAL)? };
    // Native codec thread pools can outlive a single decode. Keep the
    // verified libraries mapped until the short-lived worker exits.
    Ok(cache.get_or_init(|| library))
}

#[repr(C)]
struct RawImage {
    format: i32,
    height: u16,
    width: u16,
    colors: u16,
    bits: u16,
    size: u32,
    // Packed pixel data follows the 16-byte header.
}

pub fn raw(path: &Path, pack: &Path) -> Result<RgbImage> {
    static LIB: OnceLock<Library> = OnceLock::new();
    let dll = load(pack, RAW, &LIB)?;
    let mut data = std::fs::read(path)?;
    // The input stays alive until libraw_close. All symbols are C exports of
    // the pinned 64-bit build. Copy pixels before releasing the processed image.
    unsafe {
        let close = *dll.get::<Release>(b"libraw_close")?;
        let clear = *dll.get::<Release>(b"libraw_dcraw_clear_mem")?;
        let init = dll.get::<unsafe extern "C" fn(u32) -> Ptr>(b"libraw_init")?;
        let handle = init(0);
        ensure!(!handle.is_null(), "cannot allocate raw context");
        let _owner = Owned(handle, close);
        let open =
            dll.get::<unsafe extern "C" fn(Ptr, *mut u8, usize) -> i32>(b"libraw_open_buffer")?;
        ensure!(
            open(handle, data.as_mut_ptr(), data.len()) == 0,
            "unreadable camera file"
        );
        type Action = unsafe extern "C" fn(Ptr) -> i32;
        type Create = unsafe extern "C" fn(Ptr, *mut i32) -> Ptr;
        let mut err = 0;
        let mut image = null_mut();
        if dll.get::<Action>(b"libraw_unpack_thumb")?(handle) == 0 {
            image = dll.get::<Create>(b"libraw_dcraw_make_mem_thumb")?(handle, &mut err);
        }
        if image.is_null() {
            type Dimension = unsafe extern "C" fn(Ptr) -> i32;
            let width = dll.get::<Dimension>(b"libraw_get_raw_width")?(handle);
            let height = dll.get::<Dimension>(b"libraw_get_raw_height")?(handle);
            bounds(width.try_into()?, height.try_into()?)?;
            ensure!(
                dll.get::<Action>(b"libraw_unpack")?(handle) == 0,
                "unsupported camera data"
            );
            ensure!(
                dll.get::<Action>(b"libraw_dcraw_process")?(handle) == 0,
                "camera conversion failed"
            );
            image = dll.get::<Create>(b"libraw_dcraw_make_mem_image")?(handle, &mut err);
        }
        ensure!(!image.is_null(), "no raw image");
        let _pixels = Owned(image, clear);
        let info = &*image.cast::<RawImage>();
        ensure!(info.size <= 512 << 20, "oversize image");
        let bytes = slice::from_raw_parts(
            image.cast::<RawImage>().add(1).cast::<u8>(),
            info.size as usize,
        );
        if info.format == 1 {
            return raster(Cursor::new(bytes));
        }
        let (w, h) = (u32::from(info.width), u32::from(info.height));
        bounds(w, h)?;
        ensure!(
            info.format == 2 && info.bits == 8 && info.colors == 3 && info.size == w * h * 3,
            "unsupported raw bitmap"
        );
        RgbImage::from_raw(w, h, bytes.to_vec()).context("invalid camera image")
    }
}

#[repr(C)]
struct HeifError {
    code: i32,
    subcode: i32,
    message: *const u8,
}
impl HeifError {
    fn check(self) -> Result<()> {
        ensure!(self.code == 0, "HEIF decode failed");
        Ok(())
    }
}

pub fn heif(path: &Path, pack: &Path) -> Result<RgbImage> {
    static LIB: OnceLock<Library> = OnceLock::new();
    // Unlike the macOS build, Linux libheif has no relative RPATH. Open
    // its exact dependency first without changing the loader search path.
    #[cfg(target_os = "linux")]
    {
        static DE265: OnceLock<Library> = OnceLock::new();
        load(pack, "libde265-90fb0ce1.so.0.2.0", &DE265)?;
    }
    let dll = load(pack, HEIF, &LIB)?;
    let data = std::fs::read(path)?;
    // The image, handle and context have separate lifetimes and must be
    // destroyed in that order. Use the actual decoded plane dimensions.
    unsafe {
        let ctx_free = *dll.get::<Release>(b"heif_context_free")?;
        let handle_free = *dll.get::<Release>(b"heif_image_handle_release")?;
        let image_free = *dll.get::<Release>(b"heif_image_release")?;
        let ctx = dll.get::<unsafe extern "C" fn() -> Ptr>(b"heif_context_alloc")?();
        ensure!(!ctx.is_null(), "cannot allocate HEIF context");
        let _context = Owned(ctx, ctx_free);
        dll.get::<unsafe extern "C" fn(Ptr, *const u8, usize, Ptr) -> HeifError>(
            b"heif_context_read_from_memory_without_copy",
        )?(ctx, data.as_ptr(), data.len(), null_mut())
        .check()?;
        let mut handle = null_mut();
        dll.get::<unsafe extern "C" fn(Ptr, *mut Ptr) -> HeifError>(
            b"heif_context_get_primary_image_handle",
        )?(ctx, &mut handle)
        .check()?;
        ensure!(!handle.is_null(), "no HEIF handle");
        let _handle = Owned(handle, handle_free);
        type Dim = unsafe extern "C" fn(Ptr) -> i32;
        let w = dll.get::<Dim>(b"heif_image_handle_get_width")?(handle);
        let h = dll.get::<Dim>(b"heif_image_handle_get_height")?(handle);
        bounds(w.try_into()?, h.try_into()?)?;
        let mut img = null_mut();
        dll.get::<unsafe extern "C" fn(Ptr, *mut Ptr, i32, i32, Ptr) -> HeifError>(
            b"heif_decode_image",
        )?(handle, &mut img, 1, 10, null_mut())
        .check()?;
        ensure!(!img.is_null(), "no HEIF image");
        let _image = Owned(img, image_free);
        type PlaneDim = unsafe extern "C" fn(Ptr, i32) -> i32;
        ensure!(
            dll.get::<PlaneDim>(b"heif_image_get_width")?(img, 10) == w
                && dll.get::<PlaneDim>(b"heif_image_get_height")?(img, 10) == h,
            "invalid HEIF dimensions"
        );
        let mut stride = 0;
        let plane = dll.get::<unsafe extern "C" fn(Ptr, i32, *mut i32) -> *const u8>(
            b"heif_image_get_plane_readonly",
        )?(img, 10, &mut stride);
        ensure!(!plane.is_null() && stride >= 3 * w, "invalid HEIF stride");
        let mut out = RgbImage::new(w as u32, h as u32);
        for (n, row) in out.as_mut().chunks_exact_mut(3 * w as usize).enumerate() {
            row.copy_from_slice(slice::from_raw_parts(
                plane.add(n * stride as usize),
                row.len(),
            ));
        }
        Ok(out)
    }
}
