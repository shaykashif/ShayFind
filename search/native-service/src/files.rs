//! Open only a current catalog row. Keep the same launch policy as privacy.py.
use crate::{names, walker};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use shay_store::rusqlite::{Connection, params};
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        System::{
            Com::{CoInitialize, CoUninitialize},
            SystemInformation::GetSystemDirectoryW,
        },
        UI::{
            Shell::{
                CSIDL_PROGRAM_FILES, CSIDL_PROGRAM_FILESX86, ILCreateFromPathW, ILFree,
                SHGetFolderPathW, SHOpenFolderAndSelectItems, ShellExecuteW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::w,
};

const TEXT: &str = "txt md markdown rst org tex log csv tsv json jsonl yaml yml
toml ini cfg conf xml html htm css scss svg sql ipynb py
pyi pyw js jsx ts tsx mjs cjs rs go c cpp cc cxx h hpp
cs csproj java kt kts rb php swift lua sh bat cmd ps1 r
dart vue svelte srt vtt ass vbs pl scala fs vb gradle";
const MEDIA: &str = "mp3 m4a flac ogg oga opus wav aac wma aiff aif m4b webm
mp4 mov mkv avi m4v mpg mpeg wmv flv mts m2ts 3gp";
const DOCUMENT: &str = "pdf docx xlsx pptx odt ods odp jpg jpeg jpe png webp bmp
gif heic heif avif tif tiff dng cr2 cr3 nef arw orf raf
rw2 pef srw nrw raw 3fr rwl sr2 jfif";

#[derive(Debug, PartialEq)]
enum Launch {
    Text,
    Media,
    Document,
    Reveal,
}

fn plan(path: &Path, reveal: bool) -> Result<Launch> {
    if reveal {
        return Ok(Launch::Reveal);
    }
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let has = |set: &str| set.split_ascii_whitespace().any(|item| item == ext);
    if has(TEXT)
        || matches!(
            name.as_str(),
            "license" | "readme" | "makefile" | "dockerfile"
        )
    {
        Ok(Launch::Text)
    } else if has(MEDIA) {
        Ok(Launch::Media)
    } else if has(DOCUMENT) {
        Ok(Launch::Document)
    } else {
        bail!("unsupported file type")
    }
}

fn vlc() -> Option<PathBuf> {
    for folder in [CSIDL_PROGRAM_FILES, CSIDL_PROGRAM_FILESX86] {
        let mut buf = [0u16; 260];
        // SAFETY: SHGetFolderPathW takes a writable MAX_PATH buffer.
        if unsafe { SHGetFolderPathW(null_mut(), folder as i32, null_mut(), 0, buf.as_mut_ptr()) }
            == 0
        {
            let end = buf.iter().position(|&c| c == 0)?;
            let exe = PathBuf::from(OsString::from_wide(&buf[..end])).join("VideoLAN/VLC/vlc.exe");
            if exe.is_absolute() && exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

fn spawn(cmd: &mut Command) -> Result<()> {
    // Never hand service protocol handles to an editor or player.
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

fn launch(file: &Path, kind: Launch, start: Option<f64>) -> Result<()> {
    if kind == Launch::Text {
        let mut buf = [0u16; 260];
        // SAFETY: buffer length is passed in UTF-16 units.
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        ensure!(n > 0 && n < buf.len(), "missing system directory");
        let exe = PathBuf::from(OsString::from_wide(&buf[..n])).join("notepad.exe");
        return spawn(Command::new(exe).arg(file));
    }
    if kind == Launch::Media
        && let Some(t) = start
    {
        ensure!(t.is_finite() && t >= 0.0, "invalid playback time");
        if let Some(exe) = vlc() {
            return spawn(
                Command::new(exe)
                    .arg("--no-metadata-network-access")
                    .arg(format!("--start-time={t:.3}"))
                    .arg("--")
                    .arg(file),
            );
        }
    }
    let path: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: path is a validated, nul-terminated absolute local path. Shell
    // IDs are freed before releasing COM, and no pointer escapes this block.
    unsafe {
        let hr = CoInitialize(null());
        ensure!(hr >= 0 || hr == -2147417850, "COM unavailable");
        let ok = if kind == Launch::Reveal {
            let id = ILCreateFromPathW(path.as_ptr());
            if id.is_null() {
                false
            } else {
                let shown = SHOpenFolderAndSelectItems(id, 0, null(), 0) >= 0;
                ILFree(id);
                shown
            }
        } else {
            ShellExecuteW(
                null_mut(),
                w!("open"),
                path.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            ) as isize
                > 32
        };
        if hr >= 0 {
            CoUninitialize()
        }
        ensure!(ok, "shell action failed");
    }
    Ok(())
}

pub(crate) fn identity(query: &str) -> [u8; 32] {
    let key = names::words(&names::fold(query))
        .collect::<Vec<_>>()
        .join(" ");
    Sha256::digest(key.as_bytes()).into()
}

fn learn(db: &mut Connection, id: i64, query: &str) -> Result<()> {
    let digest = identity(query);
    let tx = db.transaction()?;
    tx.execute(
        "INSERT INTO feedback VALUES(?,?,1)
        ON CONFLICT(query,file) DO UPDATE SET votes=min(8,votes+1)",
        params![&digest[..], id],
    )?;
    tx.execute("UPDATE state SET revision=revision+1", [])?;
    tx.commit()?;
    Ok(())
}

pub fn action(db: &mut Connection, req: &Value) -> Result<()> {
    let id = req["file"].as_i64().context("missing id")?;
    let stored: String = db.query_row("SELECT path FROM files WHERE id=?", [id], |r| r.get(0))?;
    let file = walker::safe_file(Path::new(&stored)).context("unavailable file")?;
    let reveal = req["op"] == "reveal";
    launch(&file, plan(&file, reveal)?, req["start"].as_f64())?;
    if !reveal && let Some(q) = req["query"].as_str().filter(|s| !s.is_empty()) {
        learn(db, id, q)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_allowlist_matches_release() {
        let source = include_str!("../../privacy.py");
        for (set, key) in [(TEXT, "_TEXT"), (MEDIA, "_MEDIA"), (DOCUMENT, "_DOCUMENTS")] {
            let raw = source
                .split_once(&format!("{key} = set("))
                .unwrap()
                .1
                .split("\"\"\"")
                .nth(1)
                .unwrap();
            assert!(
                raw.split_whitespace()
                    .map(|s| &s[1..])
                    .eq(set.split_whitespace())
            );
        }
        assert_eq!(plan(Path::new("example.cmd"), false).unwrap(), Launch::Text);
        assert_eq!(
            plan(Path::new("photo.PnG"), false).unwrap(),
            Launch::Document
        );
        assert!(plan(Path::new("test.txt.exe"), false).is_err());
        assert_eq!(
            plan(Path::new("file.unknown"), true).unwrap(),
            Launch::Reveal
        );
    }
    #[test]
    fn feedback_is_normalized_and_capped() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE feedback(query BLOB,file INTEGER,votes INTEGER,PRIMARY KEY(query,file));
            CREATE TABLE state(revision INTEGER);INSERT INTO state VALUES(0);",
        )?;
        for _ in 0..10 {
            learn(&mut db, 7, " Straße_KIT! ")?
        }
        let hash = Sha256::digest(b"strasse kit");
        let n: i64 = db.query_row(
            "SELECT votes FROM feedback WHERE query=? AND file=7",
            [&hash[..]],
            |r| r.get(0),
        )?;
        assert_eq!(n, 8);
        Ok(())
    }
}
