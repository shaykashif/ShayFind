//! User-initiated model setup. This entry point has no index connection.
//! Listing installed models does not start a network session.
#![cfg(any(windows, target_os = "linux", target_os = "macos"))]

mod archive;
mod https;
#[path = "../../src/packs.rs"]
pub mod packs;
mod plan;
#[cfg(unix)]
mod posix;
#[cfg(unix)]
pub use posix::configure_cpu;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use plan::{Item, KEYS, plan, total};
#[cfg(unix)]
use posix::{prepare, space};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use std::{
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, PathBuf, Prefix},
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};

use packs::STORE;
const MIB: u64 = 1 << 20;
const STORAGE: &str = "Model storage must be a local folder.";
const CANCELLED: &str = "Download cancelled.";
const FAILED: &str = "Could not install the pack. Check storage and permissions, then retry.";
const INCOMPLETE: &str =
    "The installed pack is incomplete. Check the model folder before reinstalling.";

fn check(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Acquire), CANCELLED);
    Ok(())
}

fn folder(key: &str) -> &str {
    if key == "photos" { "photos-vit" } else { key }
}

#[cfg(windows)]
fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

// Probe each ancestor before entering it. Never follow a junction or prompt a
// cloud provider to fetch a placeholder. Avoid create_dir_all on unchecked paths.
#[cfg(windows)]
fn prepare(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), STORAGE);
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        match component {
            Component::Prefix(p)
                if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
            {
                continue;
            }
            Component::RootDir => {
                // SAFETY: terminated drive root lives through the call.
                let drive = unsafe { GetDriveTypeW(wide_path(&current).as_ptr()) };
                ensure!(matches!(drive, 2 | 3 | 6), STORAGE); // removable, fixed, RAM
            }
            Component::Normal(_) => (),
            _ => bail!(STORAGE),
        }
        match fs::symlink_metadata(&current) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => fs::create_dir(&current)?,
            Err(err) => return Err(err.into()),
            Ok(meta) => ensure!(
                meta.is_dir() && meta.file_attributes() & 0x441400 == 0,
                STORAGE
            ),
        }
    }
    Ok(())
}

fn output(stage: &Path, relative: &str) -> Result<File> {
    // Input paths are either from the hash-pinned manifest or literal mappings.
    ensure!(
        relative.split('/').all(|part| !part.is_empty()
            && !part.ends_with('.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))),
        STORAGE
    );
    let path = stage.join(relative);
    prepare(path.parent().context(STORAGE)?)?;
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(windows)]
    options.share_mode(0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    Ok(options.open(path)?)
}

#[cfg(windows)]
fn space(store: &Path, minimum: u64) -> Result<()> {
    let mut available = 0;
    // SAFETY: path is NUL terminated, available is writable for this call.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide_path(store).as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    ensure!(available >= minimum, "Free up disk space and try again.");
    Ok(())
}

fn download(
    item: &Item,
    file: &mut File,
    cancel: &AtomicBool,
    open: &mut impl FnMut(&Item) -> Result<Box<dyn Read>>,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    let mut buffer = vec![0u8; 256 * 1024];
    for attempt in 0..3 {
        check(cancel)?;
        file.rewind()?;
        file.set_len(0)?;
        let result = (|| -> Result<()> {
            let mut source = open(item)?;
            let mut hash = Sha256::new();
            let mut n = 0u64;
            loop {
                check(cancel)?;
                let len = source.read(&mut buffer)?;
                if len == 0 {
                    break;
                }
                n += len as u64;
                ensure!(
                    n <= item.size,
                    "Unexpected download size. Nothing was installed."
                );
                file.write_all(&buffer[..len])?;
                hash.update(&buffer[..len]);
                progress(n)?;
            }
            if n != item.size {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            ensure!(
                plan::hex(&hash.finalize()) == item.sha256,
                "Checksum verification failed. Nothing was installed."
            );
            Ok(())
        })();
        match result {
            Ok(()) => return Ok(()),
            Err(err) if err.is::<io::Error>() => {
                if attempt < 2 {
                    for _ in 0..10 * (attempt + 1) {
                        check(cancel)?;
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
            Err(err) => return Err(err),
        }
    }
    bail!("Download failed. Check your connection and available space, then retry.")
}

fn install(
    home: &Path,
    app: &Path,
    key: &str,
    items: &[Item],
    cancel: &AtomicBool,
    mut open: impl FnMut(&Item) -> Result<Box<dyn Read>>,
    mut report: impl FnMut(u64, u64, &str) -> Result<()>,
) -> Result<()> {
    ensure!(KEYS.contains(&key), "Unknown pack.");
    if packs::location(home, app, key).is_some() {
        return Ok(());
    }
    check(cancel)?;
    let store = home.join(STORE);
    prepare(&store)?;
    let target = store.join(folder(key));
    ensure!(
        matches!(fs::symlink_metadata(&target),
        Err(e) if e.kind() == io::ErrorKind::NotFound),
        INCOMPLETE
    );
    let bytes = total(items);
    space(
        &store,
        bytes + if key == "recordings" { 210 } else { 90 } * MIB,
    )?;
    report(0, bytes, "Downloading")?;
    // Keep the same relative layout in the private stage so we can apply
    // the service's real offline validation before an atomic directory rename.
    let temp = tempfile::Builder::new()
        .prefix("setup-")
        .tempdir_in(&store)?;
    let stage = temp.path().join(STORE).join(folder(key));
    prepare(&stage)?;
    let mut sizes = BTreeMap::new();
    let mut done = 0;
    for item in items {
        check(cancel)?;
        let mapping = archive::files(&item.path);
        let mut file = if mapping.is_some() || item.path == "runtime.tar.gz" {
            tempfile::tempfile_in(temp.path())?
        } else {
            output(&stage, &item.path)?
        };
        download(item, &mut file, cancel, &mut open, |n| {
            report(done + n, bytes, "Downloading")
        })?;
        done += item.size;
        #[cfg(unix)]
        if item.path == "runtime.tar.gz" {
            file.rewind()?;
            posix::unpack_runtime(file, &stage, &mut sizes, cancel)?;
            posix::check_runtime(&stage, cancel)?;
            continue;
        }
        if let Some(mapping) = mapping {
            file.rewind()?;
            archive::unpack(file, mapping, &stage, &mut sizes, cancel)?;
        } else {
            sizes.insert(item.path.clone(), item.size);
        }
    }
    report(done, bytes, "Verifying")?;
    let marker = json!({"pack": key, "files": sizes});
    serde_json::to_writer(output(&stage, "installed.json")?, &marker)?;
    ensure!(
        packs::location(temp.path(), app, key).as_ref() == Some(&stage),
        "Pack verification failed."
    );
    check(cancel)?;
    fs::rename(stage, target)?;
    Ok(())
}

fn emit(msg: Value) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{msg}")?;
    out.flush()?;
    Ok(())
}

fn setup(args: &[String], home: &Path, app: &Path) -> Result<Value> {
    let [action] = args else {
        bail!("Unknown pack.")
    };
    ensure!(
        !app.join("TEXT-ONLY.txt").is_file(),
        "This preview does not support optional models."
    );
    let plan = plan()?;
    if action == "list" {
        let flags = packs::flags(home, app);
        let packs = KEYS.map(|key| {
            json!({
                "id": key, "bytes": total(&plan[key]), "installed": flags[key]
            })
        });
        return Ok(json!({"complete": true, "packs": packs}));
    }
    let items = plan.get(action).context("Unknown pack.")?;
    let cancel = Arc::new(AtomicBool::new(false));
    let stopped = cancel.clone();
    thread::spawn(move || {
        // Closing stdin on Cancel or desktop exit signals this worker.
        let _ = io::stdin().read(&mut [0u8; 1]);
        stopped.store(true, Ordering::Release);
    });
    let mut last = None;
    install(
        home,
        app,
        action,
        items,
        &cancel,
        |item| Ok(Box::new(https::open(&item.url, &cancel)?)),
        |received, total, stage| {
            let now = Instant::now();
            if received == total
                || last.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(80))
            {
                last = Some(now);
                emit(json!({"progress": {"received": received, "total": total, "stage": stage}}))?;
            }
            Ok(())
        },
    )?;
    Ok(json!({"complete": true}))
}

/// Handle only the arguments after --install-packs. Report one terminal
/// JSON message and let the caller return a failure exit code on errors.
pub fn run(args: &[String], home: &Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    match setup(args, home, exe.parent().context(FAILED)?) {
        Ok(msg) => emit(msg),
        Err(err) => {
            // Do not expose local paths, temporary URLs or raw transport errors.
            let error = err
                .downcast_ref::<&'static str>()
                .copied()
                .unwrap_or(FAILED);
            emit(json!({"error": error}))?;
            Err(err)
        }
    }
}
