//! Launch only on an explicit action on an existing catalog row. Keep editor
//! choices and file allowlists synchronized with privacy.py and unix_local.py.
use crate::{names, walker};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use shay_store::rusqlite::{Connection, params};
use std::{
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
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

#[cfg(target_os = "macos")]
const OPEN: &str = "/usr/bin/open";
#[cfg(target_os = "linux")]
const OPEN: &str = "/usr/bin/xdg-open";

fn launch_command(path: &Path, reveal: bool) -> Result<Command> {
    ensure!(path.is_absolute(), "Expected a local file");
    let mut open = Command::new(OPEN);
    if reveal {
        #[cfg(target_os = "macos")]
        open.arg("-R").arg(path);
        #[cfg(target_os = "linux")]
        open.arg(path.parent().context("missing folder")?);
        return Ok(open);
    }
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file(), "Expected a regular file");
    let executable = meta.permissions().mode() & 0o111 != 0;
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
        #[cfg(target_os = "macos")]
        open.arg("-t");
        #[cfg(target_os = "linux")]
        {
            // Force scripts and markup through a text editor, never an
            // interpreter, browser or executable selected from PATH.
            let editor = [
                "gnome-text-editor",
                "gedit",
                "kate",
                "kwrite",
                "mousepad",
                "xed",
                "pluma",
                "leafpad",
            ]
            .iter()
            .map(|name| Path::new("/usr/bin").join(name))
            .find(|bin| bin.is_file());
            if let Some(bin) = editor {
                open = Command::new(bin);
            } else if executable || !has("txt md csv log") {
                bail!("No supported text editor found. Use Show folder.");
            }
        }
    } else if executable || !(has(DOCUMENT) || has(MEDIA)) {
        bail!("This file cannot be opened directly. Use Show folder.");
    }
    open.arg(path);
    Ok(open)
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
    let mut child = launch_command(&file, reveal)?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    // Reap the helper asynchronously. A text editor may outlive the service.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    if !reveal && let Some(q) = req["query"].as_str().filter(|s| !s.is_empty()) {
        learn(db, id, q)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_dispatch_executables_or_scripts_to_a_default_handler() -> Result<()> {
        use std::fs;
        let dir = tempfile::tempdir()?;
        let document = dir.path().join("Résumé.pdf");
        fs::write(&document, [])?;
        assert_eq!(launch_command(&document, false)?.get_program(), OPEN);
        fs::set_permissions(&document, fs::Permissions::from_mode(0o700))?;
        assert!(launch_command(&document, false).is_err());
        let unknown = dir.path().join("report.pdf.bin");
        fs::write(&unknown, [])?;
        assert!(launch_command(&unknown, false).is_err());
        let script = dir.path().join("script.sh");
        fs::write(&script, [])?;
        #[cfg(target_os = "macos")]
        assert_eq!(
            launch_command(&script, false)?.get_args().next().unwrap(),
            "-t"
        );
        #[cfg(target_os = "linux")]
        if let Ok(editor) = launch_command(&script, false) {
            assert_ne!(editor.get_program(), OPEN);
            assert!(Path::new(editor.get_program()).starts_with("/usr/bin"));
        }
        Ok(())
    }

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
        assert!(launch_command(Path::new("relative.txt"), true).is_err());
        let file = Path::new("/home/test/path with spaces");
        let cmd = launch_command(file, true).unwrap();
        assert_eq!(cmd.get_program(), OPEN);
        #[cfg(target_os = "linux")]
        assert!(cmd.get_args().eq(["/home/test"]));
        #[cfg(target_os = "macos")]
        assert!(cmd.get_args().eq(["-R", "/home/test/path with spaces"]));
    }

    #[test]
    fn feedback_is_normalized_and_capped() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE feedback(query BLOB,file INTEGER,votes INTEGER,PRIMARY KEY(query,file));
            CREATE TABLE state(revision INTEGER);INSERT INTO state VALUES(0);",
        )?;
        for _ in 0..10 {
            learn(&mut db, 7, " Straße_KIT! ")?;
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
