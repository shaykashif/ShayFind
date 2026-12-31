//! All default tests are offline, use fake bytes and have disposable profiles.
use super::*;
use std::io::Cursor;
use zip::{ZipWriter, write::SimpleFileOptions};

fn test_dir() -> Result<tempfile::TempDir> {
    // On macOS /var and /tmp are symbolic links into /private.
    Ok(tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)?)
}

fn item(path: &str, data: &[u8]) -> Item {
    Item {
        path: path.into(),
        size: data.len() as u64,
        sha256: plan::hex(&Sha256::digest(data)),
        url: "https://github.com/example".into(),
    }
}

fn zip_data(source: &str) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let settings = SimpleFileOptions::default();
    for (path, _) in archive::files(source).unwrap() {
        zip.start_file(path, settings)?;
        zip.write_all(path.as_bytes())?;
    }
    for ignored in [
        "../escape",
        "other.dll",
        "startup.pth",
        "extension.pyd",
        "import.py",
    ] {
        zip.start_file(ignored, settings)?;
        zip.write_all(b"ignored")?;
    }
    Ok(zip.finish()?.into_inner())
}

#[test]
fn list_is_offline_and_does_not_create_storage() -> Result<()> {
    let root = test_dir()?;
    let home = root.path().join("profile");
    let app = root.path();
    let state = setup(&["list".into()], &home, app)?;
    assert_eq!(state["complete"], true);
    let packs = state["packs"].as_array().unwrap();
    assert_eq!(packs.len(), 4);
    for (key, row) in KEYS.into_iter().zip(packs) {
        assert_eq!(row["id"], key);
        assert_eq!(row["installed"], false);
        assert!(row["bytes"].as_u64().unwrap() > 0);
    }
    println!("{state}");
    for args in [
        vec![],
        vec!["unknown".to_owned()],
        vec!["photos".into(), "injected".into()],
    ] {
        let err = setup(&args, &home, app).unwrap_err();
        assert_eq!(err.downcast_ref::<&str>(), Some(&"Unknown pack."));
    }
    assert!(!home.exists());
    Ok(())
}

#[test]
fn native_assets_install_without_bindings_or_stale_files() -> Result<()> {
    let dir = test_dir()?;
    let home = dir.path().join("profile");
    let cancel = AtomicBool::new(false);
    for (key, mut items) in plan()? {
        if key == "assistant" {
            continue;
        } // enforced real GGUF size
        let mut bytes = BTreeMap::new();
        for entry in &mut items {
            let data = if archive::files(&entry.path).is_some() {
                zip_data(&entry.path)?
            } else {
                b"test asset".to_vec()
            };
            *entry = item(&entry.path, &data);
            bytes.insert(entry.path.clone(), data);
        }
        let mut last = 0;
        install(
            &home,
            dir.path(),
            &key,
            &items,
            &cancel,
            |e| Ok(Box::new(Cursor::new(bytes.remove(&e.path).unwrap()))),
            |n, expected, _| {
                assert!(last <= n && n <= expected);
                last = n;
                assert!(packs::location(&home, dir.path(), &key).is_none());
                Ok(())
            },
        )?;
        assert_eq!(last, total(&items));
        let target = packs::location(&home, dir.path(), &key).unwrap();
        assert_eq!(target, home.join(STORE).join(folder(&key)));
        let manifest: Value = serde_json::from_slice(&fs::read(target.join("installed.json"))?)?;
        for name in manifest["files"].as_object().unwrap().keys() {
            assert!(!name.ends_with(".py") && !name.ends_with(".pyd") && !name.ends_with(".pth"));
            assert_ne!(fs::read(target.join(name))?, b"ignored");
        }
        install(
            &home,
            dir.path(),
            &key,
            &items,
            &cancel,
            |_| panic!("a verified pack must skip downloading"),
            |_, _, _| unreachable!(),
        )?;
        fs::remove_file(target.join(&items[0].path))?;
        let err = install(
            &home,
            dir.path(),
            &key,
            &items,
            &cancel,
            |_| panic!("must not overwrite partial installs"),
            |_, _, _| unreachable!(),
        )
        .unwrap_err();
        assert_eq!(err.to_string(), INCOMPLETE);
    }
    Ok(())
}

#[test]
fn rejection_and_cancel_discard_partial_stages() -> Result<()> {
    let dir = test_dir()?;
    let home = dir.path().join("profile");
    let cancel = AtomicBool::new(false);
    let items = [
        item("multi/model_quantized.onnx", b"xyz"),
        item("multi/tokenizer.json", b"xyz"),
    ];
    for (body, expected) in [
        (b"abc".as_slice(), "Checksum"),
        (b"longer", "Unexpected download size"),
    ] {
        let result = install(
            &home,
            dir.path(),
            "languages",
            &items,
            &cancel,
            |_| Ok(Box::new(Cursor::new(body))),
            |_, _, _| Ok(()),
        );
        assert!(result.unwrap_err().to_string().contains(expected));
        assert_eq!(fs::read_dir(home.join(STORE))?.count(), 0);
    }
    for phase in ["Downloading", "Verifying"] {
        cancel.store(false, Ordering::Release);
        let result = install(
            &home,
            dir.path(),
            "languages",
            &items,
            &cancel,
            |_| Ok(Box::new(Cursor::new(b"xyz"))),
            |n, _, status| {
                if n > 0 && status == phase {
                    cancel.store(true, Ordering::Release);
                }
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err().to_string(), CANCELLED);
        assert_eq!(fs::read_dir(home.join(STORE))?.count(), 0);
    }
    Ok(())
}

#[test]
fn truncated_download_rewinds_before_retry() -> Result<()> {
    let mut output = tempfile::tempfile()?;
    let cancel = AtomicBool::new(false);
    let mut opened = 0;
    download(
        &item("target", b"abc"),
        &mut output,
        &cancel,
        &mut |_| {
            opened += 1;
            Ok(Box::new(Cursor::new(if opened == 1 {
                b"ab".as_slice()
            } else {
                b"abc"
            })))
        },
        |_| Ok(()),
    )?;
    assert_eq!(opened, 2);
    output.rewind()?;
    assert_eq!(io::read_to_string(output)?, "abc");
    Ok(())
}

#[test]
fn unpack_uses_allowlist_and_rejects_selected_symlinks() -> Result<()> {
    let temp = test_dir()?;
    let target = temp.path().join("stage");
    let cancel = AtomicBool::new(false);
    let archive_name = if cfg!(windows) {
        "runtime.zip"
    } else {
        "imageio-ffmpeg"
    };
    let map = archive::files(archive_name).unwrap();
    let mut contents = tempfile::tempfile()?;
    contents.write_all(&zip_data(archive_name)?)?;
    contents.rewind()?;
    let mut files = BTreeMap::new();
    archive::unpack(contents, map, &target, &mut files, &cancel)?;
    assert_eq!(files.len(), if cfg!(windows) { 22 } else { 2 });
    assert!(!temp.path().join("escape").exists());
    assert!(!target.join("other.dll").exists());
    #[cfg(windows)]
    assert!(target.join("assistant/llama-completion.exe").is_file());
    #[cfg(unix)]
    assert!(target.join("ffmpeg/ffmpeg").is_file());
    let mut zip = ZipWriter::new(tempfile::tempfile()?);
    let raw = archive::files("rawpy").unwrap();
    let (name, dest) = raw.first().unwrap();
    zip.add_symlink(*name, "unsafe", SimpleFileOptions::default())?;
    let mut source = zip.finish()?;
    source.rewind()?;
    assert!(
        archive::unpack(
            source,
            archive::files("rawpy").unwrap(),
            &target,
            &mut files,
            &cancel
        )
        .is_err()
    );
    assert!(!target.join(dest).exists());
    Ok(())
}

#[test]
fn storage_rejects_unsafe_paths() -> Result<()> {
    let root = test_dir()?;
    for p in ["../escape", "/absolute", "x:y", "x\\y", "name.", " dir/foo"] {
        assert!(output(root.path(), p).is_err(), "{p}");
    }
    assert!(prepare(Path::new(r"\\share\folder")).is_err());
    let junction = root.path().join("junction");
    let target = root.path().join("real");
    fs::create_dir(&target)?;
    #[cfg(unix)]
    use std::os::unix::fs::symlink as symlink_dir;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_dir;
    if symlink_dir(&target, &junction).is_ok() {
        assert!(prepare(&junction.join("models")).is_err());
        assert!(!target.join("models").exists());
    }
    Ok(())
}

#[test]
#[ignore = "developer opt-in. Checks a tiny public configuration and licenses over HTTPS"]
fn live_small_verified_files() -> Result<()> {
    let cancel = AtomicBool::new(false);
    let mut count = 0;
    for items in plan()?.values() {
        for source in items.iter().filter(|e| e.size < 36_000) {
            println!("Checking {}", source.path);
            download(
                source,
                &mut tempfile::tempfile()?,
                &cancel,
                &mut |e| Ok(Box::new(https::open(&e.url, &cancel)?)),
                |_| Ok(()),
            )?;
            count += 1;
        }
    }
    assert_eq!(count, 6);
    Ok(())
}

#[cfg(unix)]
#[test]
#[ignore = "developer opt-in. Fetches pinned native runtimes and verifies offline startup without models"]
fn live_native_archives() -> Result<()> {
    use std::process::{Command, Stdio};
    let root = test_dir()?;
    let cancel = AtomicBool::new(false);
    let mut count = 0;
    let mut bytes = 0;
    for (key, items) in plan()? {
        let stage = root.path().join(&key);
        let mut sizes = BTreeMap::new();
        for item in items {
            let mapping = archive::files(&item.path);
            if mapping.is_none() && item.path != "runtime.tar.gz" {
                continue;
            }
            println!("Checking {key}/{} ({} bytes)", item.path, item.size);
            let mut archive = tempfile::tempfile()?;
            download(
                &item,
                &mut archive,
                &cancel,
                &mut |e| Ok(Box::new(https::open(&e.url, &cancel)?)),
                |_| Ok(()),
            )?;
            archive.rewind()?;
            if let Some(files) = mapping {
                archive::unpack(archive, files, &stage, &mut sizes, &cancel)?;
            } else {
                posix::unpack_runtime(archive, &stage, &mut sizes, &cancel)?;
                posix::check_runtime(&stage, &cancel)?;
            }
            bytes += item.size;
            count += 1;
        }
        if key == "recordings" {
            assert!(
                Command::new(stage.join("ffmpeg/ffmpeg"))
                    .arg("-version")
                    .env_clear()
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .status()?
                    .success()
            );
        }
        for (path, size) in sizes {
            let meta = fs::symlink_metadata(stage.join(&path))?;
            assert!(meta.is_file() && meta.len() == size, "{path}");
            assert!(
                !path.contains("cpython") && !path.ends_with(".py"),
                "{path}"
            );
        }
    }
    assert_eq!(count, 6);
    println!("Verified {bytes} bytes in {count} native archives.");
    Ok(())
}
