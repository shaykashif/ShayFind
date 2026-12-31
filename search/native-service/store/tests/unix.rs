#![cfg(unix)]

use anyhow::Result;
use shay_store::{accept_key, connect, send_key, unlock};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Stdio},
};

#[test]
fn encrypted_worker_roundtrip() -> Result<()> {
    const CHILD: &str = "SHAY_STORE_UNIX_TEST_READER";
    if let Some(path) = std::env::var_os(CHILD) {
        let home = PathBuf::from(path);
        accept_key(&home)?;
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        assert_eq!(line, "search\n");
        let db = connect(&home, false)?;
        let count: i64 = db.query_row(
            "SELECT count(*) FROM names WHERE names MATCH 'sun*'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(count, 1);
        return Ok(());
    }

    let tmp = tempfile::tempdir()?;
    let home = tmp.path().canonicalize()?.join("Private Library");
    assert!(connect(&home, true).is_err());
    assert!(unlock(&home, b"short").is_err());
    unlock(&home, "test library 🍏".as_bytes())?;
    assert_eq!(fs::metadata(&home)?.permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(home.join("library.salt"))?.len(), 32);
    assert!(connect(&home.join("other"), true).is_err());
    let db = connect(&home, true)?;
    db.execute_batch(
        "INSERT INTO folders(path) VALUES('sample');
        INSERT INTO files(folder,path,name,folded,kind,ext,modified,size,family)
        VALUES(1,'sample/Sunrise','Sunrise','sunrise','document','txt',1,100,'sunrise');",
    )?;
    let bytes = fs::read(home.join("catalog.db"))?;
    assert!(!bytes.is_empty() && !bytes.starts_with(b"SQLite format 3"));
    assert!(!bytes.windows(7).any(|text| text == b"Sunrise"));
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "encrypted_worker_roundtrip"])
        .env(CHILD, &home)
        .stdin(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    send_key(&home, &mut input)?;
    input.write_all(b"search\n")?;
    drop(input);
    assert!(child.wait()?.success());
    assert!(
        unlock(&home, b"wrong passphrase")
            .unwrap_err()
            .to_string()
            .contains("Cannot unlock")
    );
    Ok(())
}
