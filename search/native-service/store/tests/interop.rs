//! Optional developer-only interop check. The service never launches Python.
#![cfg(windows)]
use anyhow::{Result, ensure};
use shay_store::connect;
use std::{path::Path, process::Command};
use tempfile::TempDir;

fn beta(home: &Path, action: &str) -> Result<()> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap();
    let python = std::env::var_os("SHAY_BETA_PYTHON")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| repo.join(".search-env/Scripts/python.exe"));
    let status = Command::new(python)
        .env("SHAYFIND_TEST_HOME",home)
        .args(["-I","-B","-c", r#"
import sys
sys.path.insert(0, sys.argv[1])
import catalog
from contextlib import closing
with closing(catalog.connect(initialize=True)) as db:
    assert db.execute('PRAGMA cipher_version').fetchone()[0]
    if sys.argv[2]=='check':
        assert db.execute("SELECT path FROM files WHERE id=1").fetchone()[0]=='notes/Résumé.txt'
        assert db.execute("SELECT count(*) FROM names WHERE names MATCH 'resume'").fetchone()[0]==1
    else:
        db.execute("INSERT INTO folders(path) VALUES('sandbox')")
        db.execute("INSERT INTO files(folder,path,name,folded,kind,ext,modified,size,family) VALUES(1,'sandbox/Green.txt','Green.txt','green.txt','document','txt',1,3,'green')")
    db.execute("INSERT INTO parts(file,body) VALUES(1,'juniper cabin')")
    db.execute("INSERT INTO passages(rowid,body) VALUES(1,'juniper cabin')")
"#])
        .arg(repo.join("search")).arg(action).status()?;
    ensure!(status.success(), "Python beta check failed");
    Ok(())
}

#[test]
#[ignore = "Needs the local Python development environment with sqlcipher3"]
fn beta_and_native_read_one_another() -> Result<()> {
    let first = TempDir::new()?;
    let second = TempDir::new()?;
    let db = connect(first.path(), true)?;
    db.execute_batch(
        "INSERT INTO folders(path) VALUES('notes');
        INSERT INTO files(folder,path,name,folded,kind,ext,modified,size,family)
        VALUES(1,'notes/Résumé.txt','Résumé.txt','résumé.txt','document','txt',1,10,'résumé');",
    )?;
    // Keep a connection open, exercising concurrent readers across engines.
    beta(first.path(), "check")?;
    beta(second.path(), "create")?;
    let other = connect(second.path(), false)?;
    let schema = |connection: &shay_store::rusqlite::Connection| -> Result<Vec<(String, String)>> {
        Ok(connection
            .prepare("SELECT type,name FROM sqlite_master ORDER BY type,name")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?)
    };
    assert_eq!(schema(&db)?, schema(&other)?);
    assert_eq!(
        other.query_row("SELECT path FROM files", [], |r| r.get::<_, String>(0))?,
        "sandbox/Green.txt"
    );
    for c in [db, other] {
        assert_eq!(
            c.query_row(
                "SELECT rowid FROM passages WHERE passages MATCH 'juniper'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        assert_eq!(
            c.query_row("SELECT files+passages FROM state", [], |r| r
                .get::<_, i64>(0))?,
            2
        );
    }
    Ok(())
}
