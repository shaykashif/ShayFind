#![cfg(windows)]
use anyhow::Result;
use shay_store::connect;
use std::fs;
use tempfile::TempDir;

#[test]
fn private_fts_roundtrip() -> Result<()> {
    let dir = TempDir::new()?;
    let home = dir.path();
    let db = connect(home, true)?;
    let mode: String = db.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    assert_eq!(mode, "wal");
    for (setting, expected) in [
        ("foreign_keys", 1),
        ("secure_delete", 1),
        ("cache_size", -8192),
        ("synchronous", 1),
        ("temp_store", 2),
    ] {
        assert_eq!(
            db.query_row(&format!("PRAGMA {setting}"), [], |r| r.get::<_, i32>(0))?,
            expected
        );
    }
    db.execute_batch(
        "INSERT INTO folders(path) VALUES('sample');
        INSERT INTO files(folder,path,name,folded,kind,ext,modified,size,family)
        VALUES(1,'sample/Sunrise','Sunrise','sunrise','document','txt',1,100,'sunrise');
        INSERT INTO parts(file,body) VALUES(1,'watching whales');
        INSERT INTO passages(rowid,body) VALUES(1,'watching whales');",
    )?;
    let reader = connect(home, false)?;
    for sql in [
        "SELECT count(*) FROM names WHERE names MATCH 'sun*'",
        "SELECT count(*) FROM substrings WHERE substrings MATCH 'nri'",
        "SELECT count(*) FROM passages WHERE passages MATCH 'whale'",
    ] {
        assert_eq!(reader.query_row(sql, [], |r| r.get::<_, i32>(0))?, 1);
    }
    db.execute("DELETE FROM folders", [])?;
    assert_eq!(
        reader.query_row("SELECT files+passages FROM state", [], |r| r
            .get::<_, i32>(0))?,
        0
    );
    drop(reader);
    drop(db);
    assert!(!fs::read(home.join("catalog.db"))?.starts_with(b"SQLite format 3"));
    Ok(())
}

#[test]
fn key_errors_do_not_replace_existing_catalog() -> Result<()> {
    let dir = TempDir::new()?;
    let home = dir.path();
    assert!(connect(home, false).is_err());
    drop(connect(home, true)?);
    let path = home.join("key.dpapi");
    let key = fs::read(&path)?;
    fs::remove_file(&path)?;
    assert!(connect(home, true).is_err());
    assert!(!path.exists());
    let other = TempDir::new()?;
    drop(connect(other.path(), true)?);
    fs::copy(other.path().join("key.dpapi"), &path)?;
    assert!(connect(home, true).is_err());
    fs::write(path, key)?;
    drop(connect(home, false)?);
    Ok(())
}
