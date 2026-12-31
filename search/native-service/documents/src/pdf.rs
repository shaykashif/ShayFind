//! PDFium C interface. A single local handle stays open
//! throughout decoding. No navigation, JavaScript or form APIs are initialized.
use crate::{Passage, ocr, passages};
use anyhow::{Context, Result, bail, ensure};
#[cfg(unix)]
use libloading::os::unix::Library;
#[cfg(windows)]
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::{FileExt, MetadataExt};
use std::{
    ffi::{c_ulong, c_void},
    fs::File,
    io::Read,
    path::Path,
    ptr,
    sync::Mutex,
};

type Raw = *mut c_void;
type Close = unsafe extern "C" fn(Raw);

// FPDF_FILEACCESS uses unsigned long (32 bits on Win64, 64 on LP64).
#[repr(C)]
struct Access {
    length: c_ulong,
    read: unsafe extern "C" fn(*const File, c_ulong, *mut u8, c_ulong) -> i32,
    file: *const File,
}

#[repr(C)]
#[derive(Default)]
struct Bounds {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

unsafe extern "C" fn read_block(
    file: *const File,
    start: c_ulong,
    data: *mut u8,
    size: c_ulong,
) -> i32 {
    if file.is_null()
        || data.is_null()
        || size > isize::MAX as c_ulong
        || start.checked_add(size).is_none()
    {
        return 0;
    }
    // PDFium provides a writable block for exactly size bytes. It need not
    // be initialized before the callback. Access and File outlive the document.
    unsafe {
        ptr::write_bytes(data, 0, size as usize);
        let mut buffer = std::slice::from_raw_parts_mut(data, size as usize);
        #[cfg(windows)]
        let mut offset = u64::from(start);
        #[cfg(unix)]
        let mut offset = start;
        while !buffer.is_empty() {
            #[cfg(windows)]
            let read = (*file).seek_read(buffer, offset);
            #[cfg(unix)]
            let read = (*file).read_at(buffer, offset);
            match read {
                Ok(0) | Err(_) => return 0,
                Ok(n) => {
                    offset += n as u64;
                    buffer = &mut buffer[n..];
                }
            }
        }
    }
    1
}

fn load_library(app: &Path) -> Result<Library> {
    use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
    let path = app.join(format!("{DLL_PREFIX}pdfium{DLL_SUFFIX}"));
    ensure!(path.is_absolute(), "Expected absolute PDFium path");
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file(), "Expected local PDFium library");
    // Load only the verified application copy. Reject reparse points and
    // resolve Windows imports from system directories only.
    #[cfg(windows)]
    {
        ensure!(
            meta.file_attributes() & 0x441400 == 0,
            "Expected local PDFium library"
        );
        Ok(unsafe { Library::load_with_flags(path, LOAD_LIBRARY_SEARCH_SYSTEM32)? })
    }
    #[cfg(unix)]
    {
        Ok(unsafe { Library::new(path)? })
    }
}

// Resolve all ABI declarations before initializing PDFium. Keep the loaded
// module alive until every PDF object and the global state are released.
macro_rules! pdfium {
    ($( $name:ident($($arg:ty),*) $(-> $res:ty)?; )*) => {
        #[allow(non_snake_case)]
        struct Pdfium {
            $( $name: unsafe extern "C" fn($($arg),*) $(-> $res)?, )*
            _dll: Library,
        }

        impl Pdfium {
            fn load(app:&Path) -> Result<Self> {
                let lib = load_library(app)?;
                unsafe {
                    let api = Self {
                        $( $name: *lib.get(stringify!($name))?, )*
                        _dll: lib,
                    };
                    (api.FPDF_InitLibrary)();
                    Ok(api)
                }
            }
        }
    }
}

pdfium! {
    FPDF_InitLibrary();
    FPDF_DestroyLibrary();
    FPDF_LoadCustomDocument(*mut Access,*const u8)->Raw;
    FPDF_CloseDocument(Raw);
    FPDF_GetLastError()->c_ulong;
    FPDF_GetPageCount(Raw)->i32;
    FPDF_LoadPage(Raw,i32)->Raw;
    FPDF_ClosePage(Raw);
    FPDF_GetPageWidthF(Raw)->f32;
    FPDF_GetPageHeightF(Raw)->f32;
    FPDF_GetPageBoundingBox(Raw,*mut Bounds)->i32;
    FPDFText_LoadPage(Raw)->Raw;
    FPDFText_ClosePage(Raw);
    FPDFText_GetBoundedText(Raw,f64,f64,f64,f64,*mut u16,i32)->i32;
    FPDFBitmap_CreateEx(i32,i32,i32,Raw,i32)->Raw;
    FPDFBitmap_Destroy(Raw);
    FPDF_RenderPageBitmap(Raw,Raw,i32,i32,i32,i32,i32,i32);
}

impl Drop for Pdfium {
    fn drop(&mut self) {
        unsafe { (self.FPDF_DestroyLibrary)() }
    }
}

struct Handle(Raw, Close);
impl Handle {
    fn new(raw: Raw, close: Close) -> Result<Self> {
        ensure!(!raw.is_null(), "Unavailable PDF object");
        Ok(Self(raw, close))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { (self.1)(self.0) }
    }
}

impl Pdfium {
    fn text(&self, page: &Handle) -> Result<String> {
        let mut area = Bounds::default();
        // Query the UTF-16 size using precisely the same rectangle as the
        // second call, which is limited to the number of code units allocated.
        unsafe {
            let layer = Handle::new((self.FPDFText_LoadPage)(page.0), self.FPDFText_ClosePage)?;
            ensure!(
                (self.FPDF_GetPageBoundingBox)(page.0, &mut area) != 0,
                "No PDF page bounds"
            );
            let read = |ptr, len| {
                (self.FPDFText_GetBoundedText)(
                    layer.0,
                    area.left.into(),
                    area.top.into(),
                    area.right.into(),
                    area.bottom.into(),
                    ptr,
                    len,
                )
            };
            let len = read(ptr::null_mut(), 0);
            ensure!(
                (0..=16 * 1024 * 1024).contains(&len),
                "Invalid PDF text length"
            );
            if len == 0 {
                return Ok(String::new());
            }
            let mut units = vec![0u16; len as usize];
            ensure!(
                read(units.as_mut_ptr(), len) == len,
                "Truncated PDF text layer"
            );
            let text: String = char::decode_utf16(units).flatten().collect();
            Ok(text.replace("\r\n", "\n").trim().to_owned())
        }
    }

    fn scan(&self, page: &Handle) -> Result<String> {
        let (width, height) = unsafe {
            (
                f64::from((self.FPDF_GetPageWidthF)(page.0)),
                f64::from((self.FPDF_GetPageHeightF)(page.0)),
            )
        };
        if !width.is_finite() || !height.is_finite() || width.min(height) <= 0. {
            return Ok(String::new());
        }
        let scale = 3f64.min(3000. / width.max(height));
        let w = (width * scale).ceil().clamp(1., 3000.) as usize;
        let h = (height * scale).ceil().clamp(1., 3000.) as usize;
        let stride = w.next_multiple_of(4);
        let mut pixels = vec![255u8; stride * h];
        // Gray8, limited image cache, no annotation or form rendering. The
        // external backing store stays valid until FPDFBitmap_Destroy.
        unsafe {
            let bitmap = Handle::new(
                (self.FPDFBitmap_CreateEx)(
                    w as i32,
                    h as i32,
                    1,
                    pixels.as_mut_ptr().cast(),
                    stride as i32,
                ),
                self.FPDFBitmap_Destroy,
            )?;
            (self.FPDF_RenderPageBitmap)(
                bitmap.0,
                page.0,
                0,
                0,
                w as i32,
                h as i32,
                0,
                0x08 | 0x200,
            );
        }
        if stride != w {
            for row in 1..h {
                pixels.copy_within(row * stride..row * stride + w, row * w);
            }
            pixels.truncate(w * h);
        }
        ocr::recognize(pixels, w, h)
    }
}

pub fn extract(path: &Path, app: &Path) -> Result<Vec<Passage>> {
    // PDFium's library state is process-global and not thread-safe.
    static LIBRARY: Mutex<()> = Mutex::new(());
    let _guard = LIBRARY
        .lock()
        .map_err(|_| anyhow::anyhow!("PDFium state unavailable"))?;
    let mut file = File::open(path)?;
    let mut head = [0u8; 1024];
    let n = file.read(&mut head)?;
    ensure!(
        head[..n].windows(5).any(|w| w == b"%PDF-"),
        "Invalid PDF header"
    );
    let mut access = Access {
        length: c_ulong::try_from(file.metadata()?.len())
            .context("PDF exceeds the PDFium file size limit")?,
        read: read_block,
        file: &file,
    };
    let api = Pdfium::load(app)?;
    // Locals drop in reverse order, so the callbacks and library outlive
    // document, page, text and bitmap handles, including on every error path.
    let raw = unsafe { (api.FPDF_LoadCustomDocument)(&mut access, ptr::null()) };
    if raw.is_null() {
        if unsafe { (api.FPDF_GetLastError)() } == 4 {
            bail!("Password-protected PDF");
        }
        bail!("Unreadable PDF");
    }
    let document = Handle::new(raw, api.FPDF_CloseDocument)?;
    let pages = unsafe { (api.FPDF_GetPageCount)(document.0) };
    ensure!(pages >= 0, "Invalid PDF page count");
    let mut output = Vec::new();
    let mut remaining = 96usize << 20;
    for number in 0..pages {
        let page = Handle::new(
            unsafe { (api.FPDF_LoadPage)(document.0, number) },
            api.FPDF_ClosePage,
        )?;
        let mut text = api.text(&page)?;
        if text.chars().take(48).count() < 48 {
            let ocr = api.scan(&page)?;
            if !ocr.is_empty() && !text.contains(&ocr) {
                text = if ocr.contains(&text) {
                    ocr
                } else {
                    format!("{text}\n{ocr}")
                };
            }
        }
        remaining = remaining
            .checked_sub(text.len())
            .context("PDF exceeds text budget")?;
        output.extend(passages(&text, Some(number as i64 + 1)));
    }
    Ok(output)
}
