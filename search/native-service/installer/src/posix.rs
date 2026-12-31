//! Native components for the two supported POSIX targets. Archive member
//! names are lookup keys only. Never follow links or trust archive modes.
use super::{MIB, STORAGE, archive, check};
use anyhow::{Result, bail, ensure};
use flate2::read::GzDecoder;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::CString,
    fs::{self, File},
    io,
    mem::MaybeUninit,
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(super) fn prepare(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), STORAGE);
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        match component {
            Component::RootDir => continue,
            Component::Normal(_) => (),
            _ => bail!(STORAGE),
        }
        match fs::symlink_metadata(&current) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::DirBuilder::new().mode(0o700).create(&current)?
            }
            Err(err) => return Err(err.into()),
            Ok(meta) => ensure!(meta.is_dir(), STORAGE),
        }
    }
    Ok(())
}

pub(super) fn space(store: &Path, minimum: u64) -> Result<()> {
    let path = CString::new(store.as_os_str().as_bytes())?;
    let mut storage = MaybeUninit::uninit();
    // SAFETY: NUL-terminated path and writable statvfs. Read only on success.
    let info = unsafe {
        if libc::statvfs(path.as_ptr(), storage.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error().into());
        }
        storage.assume_init()
    };
    ensure!(
        u128::from(info.f_bavail) * u128::from(info.f_frsize) >= u128::from(minimum),
        "Free up disk space and try again."
    );
    Ok(())
}

pub(super) fn libraries(source: &str) -> archive::Mapping {
    // Preserve the loader-relative paths used by LibRaw. Exclude extension
    // modules and duplicate copies of the versioned libraries.
    let files: &[(&str, &str)] = match source {
        #[cfg(target_os = "linux")]
        "pi-heif" => &[
            ("pi_heif.libs/libde265-90fb0ce1.so.0.2.0", "lib"),
            ("pi_heif.libs/libheif-7a3e919c.so.1.23.0", "lib"),
        ],
        #[cfg(target_os = "linux")]
        "rawpy" => &[
            ("rawpy/libraw_r.so.25.0.0", "lib"),
            ("rawpy.libs/libgomp-962b742a.so.1.0.0", "rawpy.libs"),
            ("rawpy.libs/libjasper-5b68ace6.so.7.0.0", "rawpy.libs"),
            ("rawpy.libs/libjpeg-8995ad9f.so.8.3.2", "rawpy.libs"),
            ("rawpy.libs/liblcms2-ff8c4a65.so.2.0.10", "rawpy.libs"),
        ],
        #[cfg(target_os = "linux")]
        "ctranslate2" => &[
            (
                "ctranslate2.libs/libctranslate2-8e20a9c9.so.4.9.5",
                "ctranslate2",
            ),
            ("ctranslate2.libs/libgomp-e985bcbb.so.1.0.0", "ctranslate2"),
        ],
        #[cfg(target_os = "macos")]
        "pi-heif" => &[
            ("pi_heif/.dylibs/libde265.0.2.0.dylib", "lib"),
            ("pi_heif/.dylibs/libheif.1.23.0.dylib", "lib"),
        ],
        #[cfg(target_os = "macos")]
        "rawpy" => &[
            ("rawpy/libraw_r.25.0.0.dylib", "lib"),
            ("rawpy/.dylibs/liblcms2.2.dylib", "lib/.dylibs"),
            ("rawpy/.dylibs/libjasper.7.0.0.dylib", "lib/.dylibs"),
            ("rawpy/.dylibs/libjpeg.8.3.2.dylib", "lib/.dylibs"),
        ],
        #[cfg(target_os = "macos")]
        "ctranslate2" => &[(
            "ctranslate2/.dylibs/libctranslate2.4.9.5.dylib",
            "ctranslate2",
        )],
        _ => &[],
    };
    files
        .iter()
        .map(|&(name, folder)| {
            let file = name.rsplit('/').next().unwrap();
            (name, format!("{folder}/{file}"))
        })
        .collect()
}

// Only files needed by llama-completion from llama.cpp b13791. Reconstruct
// known SONAME aliases with hard links to the verified regular files.
fn runtime_files() -> (BTreeSet<String>, Vec<(String, String)>) {
    let mut files = BTreeSet::from(["llama-completion".to_owned()]);
    let mut aliases = Vec::new();
    let mac = cfg!(target_os = "macos");
    let mut libraries = vec![
        ("libllama", "1.2.0"),
        ("libllama-common", "1.2.0"),
        ("libggml", "1.3.0"),
        ("libggml-base", "1.3.0"),
    ];
    if mac {
        files.insert("libllama-completion-impl.dylib".into());
        libraries.extend(
            [
                "libggml-cpu",
                "libggml-blas",
                "libggml-metal",
                "libggml-rpc",
            ]
            .map(|name| (name, "1.3.0")),
        );
    } else {
        files.insert("libllama-completion-impl.so".into());
        for arch in [
            "alderlake",
            "cannonlake",
            "cascadelake",
            "cooperlake",
            "haswell",
            "icelake",
            "ivybridge",
            "piledriver",
            "sandybridge",
            "sapphirerapids",
            "skylakex",
            "sse42",
            "x64",
            "zen4",
        ] {
            files.insert(format!("libggml-cpu-{arch}.so"));
        }
    }
    for (name, version) in libraries {
        let (full, links) = if mac {
            (
                format!("{name}.{version}.dylib"),
                [format!("{name}.1.dylib"), format!("{name}.dylib")],
            )
        } else {
            (
                format!("{name}.so.{version}"),
                [format!("{name}.so.1"), format!("{name}.so")],
            )
        };
        aliases.extend(links.map(|alias| (full.clone(), alias)));
        files.insert(full);
    }
    (files, aliases)
}

pub(super) fn unpack_runtime(
    source: File,
    stage: &Path,
    sizes: &mut BTreeMap<String, u64>,
    cancel: &AtomicBool,
) -> Result<()> {
    let (mut required, aliases) = runtime_files();
    let mut tar = tar::Archive::new(GzDecoder::new(source));
    let mut remaining = 256 * MIB;
    let mut buffer = vec![0; 256 * 1024];
    for entry in tar.entries()? {
        check(cancel)?;
        let item = entry?;
        let path = item.path_bytes();
        let Some(name) = std::str::from_utf8(&path)?.strip_prefix("llama-b13791/") else {
            continue;
        };
        if !required.remove(name) {
            continue;
        }
        let size = item.size();
        ensure!(
            item.header().entry_type().is_file() && (1..=remaining).contains(&size),
            "Unexpected assistant archive contents."
        );
        let target = format!("assistant/{name}");
        archive::extract(item, size, stage, &target, cancel, &mut buffer)?;
        remaining -= size;
        sizes.insert(target, size);
    }
    ensure!(required.is_empty(), "Incomplete assistant runtime.");
    for (from, alias) in aliases {
        let file = format!("assistant/{from}");
        let link = format!("assistant/{alias}");
        ensure!(
            fs::symlink_metadata(stage.join(&file))?.is_file(),
            "Invalid assistant library."
        );
        fs::hard_link(stage.join(&file), stage.join(&link))?;
        sizes.insert(link, sizes[&file]);
    }
    Ok(())
}

/// Keep the install probe and offline inference on the same CPU backend.
pub fn configure_cpu(cmd: &mut Command, folder: &Path) {
    cmd.args(["--device", "none", "--gpu-layers", "0"]);
    #[cfg(target_os = "linux")]
    cmd.env("LD_LIBRARY_PATH", folder);
    #[cfg(target_os = "macos")]
    {
        // llama.cpp enumerates Metal devices before parsing --device. On a
        // virtual Mac even the version probe can block during that step.
        // The pinned dylibs already have @loader_path install names.
        let _ = folder;
        cmd.env("GGML_METAL_DEVICES", "0");
    }
}

pub(super) fn check_runtime(stage: &Path, cancel: &AtomicBool) -> Result<()> {
    check(cancel)?;
    let folder = stage.join("assistant");
    let mut cmd = Command::new(folder.join("llama-completion"));
    cmd.current_dir(&folder).env_clear().arg("--offline");
    configure_cpu(&mut cmd, &folder);
    let mut child = cmd
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(if cfg!(test) {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                if cfg!(test) {
                    eprintln!("Assistant startup returned {status}");
                }
                break;
            }
            Ok(None)
                if !cancel.load(Ordering::Acquire)
                    && start.elapsed()
                        < Duration::from_secs(if cfg!(target_os = "macos") { 45 } else { 15 }) =>
            {
                thread::sleep(Duration::from_millis(50))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                check(cancel)?;
                break;
            }
        }
    }
    #[cfg(target_os = "linux")]
    bail!("The assistant needs glibc 2.34+, libstdc++ (GCC 12+), OpenSSL 3 and libgomp.");
    #[cfg(target_os = "macos")]
    bail!("The assistant could not start on this Mac.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::{
        io::Seek,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };

    fn runtime(link: bool) -> Result<File> {
        let gzip = GzEncoder::new(tempfile::tempfile()?, Compression::fast());
        let mut tar = tar::Builder::new(gzip);
        let mut files = runtime_files().0;
        files.insert("llama-server".into());
        files.insert("start.py".into());
        for name in files {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o777);
            let path = format!("llama-b13791/{name}");
            if link && name == "llama-completion" {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                tar.append_link(&mut header, path, "../../outside")?;
            } else {
                header.set_size(3);
                tar.append_data(&mut header, path, b"abc".as_slice())?;
            }
        }
        let mut file = tar.into_inner()?.finish()?;
        file.rewind()?;
        Ok(file)
    }

    #[test]
    fn runtime_ignores_unrequested_members_and_rebuilds_trusted_aliases() -> Result<()> {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)?;
        let stage = root.path().join("stage");
        let mut sizes = BTreeMap::new();
        let cancel = AtomicBool::new(false);
        unpack_runtime(runtime(false)?, &stage, &mut sizes, &cancel)?;
        let dir = stage.join("assistant");
        assert!(!dir.join("llama-server").exists());
        assert!(!dir.join("start.py").exists());
        let (files, aliases) = runtime_files();
        assert_eq!(sizes.len(), files.len() + aliases.len());
        for entry in files {
            let meta = fs::symlink_metadata(dir.join(&entry))?;
            assert_eq!(
                meta.permissions().mode() & 0o777,
                if entry == "llama-completion" {
                    0o700
                } else {
                    0o600
                }
            );
        }
        for (name, alias) in aliases {
            let meta = fs::symlink_metadata(dir.join(alias))?;
            assert!(meta.is_file());
            assert_eq!(meta.ino(), fs::symlink_metadata(dir.join(name))?.ino());
        }
        let failed = root.path().join("failed");
        assert!(unpack_runtime(runtime(true)?, &failed, &mut BTreeMap::new(), &cancel).is_err());
        assert!(fs::symlink_metadata(failed.join("assistant/llama-completion")).is_err());
        Ok(())
    }
}
