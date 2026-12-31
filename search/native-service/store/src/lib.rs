//! SQLCipher store for isolated English and multilingual profiles.
pub use rusqlite;

#[cfg(windows)]
mod dpapi;
#[cfg(unix)]
mod unix;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, ffi};
use std::{path::Path, time::Duration};
#[cfg(unix)]
pub use unix::{accept_key, send_key, unlock};
use zeroize::Zeroizing;

const SCHEMA: &str = include_str!(concat!(env!("OUT_DIR"), "/schema.sql"));
// Match the state of a fresh catalog after _init_pack_queue and _visual_upgrade.
// No in-place conversion of a released profile is performed here.
const FRESH: &str = "
INSERT OR IGNORE INTO state(id,model) VALUES(1,'mini');
CREATE TABLE IF NOT EXISTS pending_packs(
    file INTEGER NOT NULL REFERENCES files ON DELETE CASCADE,
    pack TEXT NOT NULL, PRIMARY KEY(file,pack));
CREATE INDEX IF NOT EXISTS pending_by_pack ON pending_packs(pack,file);
CREATE TABLE IF NOT EXISTS encoders(space TEXT PRIMARY KEY, name TEXT NOT NULL);
INSERT OR IGNORE INTO encoders VALUES ('visual','clip-vit-b32');";

fn apply_key(db: &Connection, key: &[u8]) -> Result<()> {
    // Same SQLCipher raw-key representation used by catalog.py, passed to
    // sqlite3_key directly so the key cannot end up in a SQL error message.
    let mut spec = Zeroizing::new(String::with_capacity(67));
    spec.push_str("x'");
    for byte in key {
        use std::fmt::Write;
        write!(spec, "{byte:02x}")?;
    }
    spec.push('\'');
    // SAFETY: key data remains readable until sqlite3_key returns, the
    // connection is live, and no statements have been executed on it.
    let rc = unsafe { ffi::sqlite3_key(db.handle(), spec.as_ptr().cast(), spec.len().try_into()?) };
    ensure!(rc == ffi::SQLITE_OK, "SQLCipher initialization failed");
    let version: String = db.query_row("PRAGMA cipher_version", [], |r| r.get(0))?;
    ensure!(!version.is_empty(), "SQLCipher is required");
    Ok(())
}

/// Keep an exclusive lease for the lifetime of the service. Two hosts
/// switching models or clearing stale rows in one catalog would race.
pub fn claim_profile(home: &Path) -> Result<std::fs::File> {
    #[cfg(unix)]
    let lease = unix::private_dir(home, true)?;
    #[cfg(windows)]
    let lease = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::create_dir_all(home)?;
        std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(0x0020_0000) // FILE_FLAG_OPEN_REPARSE_POINT
            .open(home.join("service.lock"))?
    };
    lease.try_lock().map_err(|_| {
        anyhow::anyhow!("Cannot lock this library. Close any other ShayFind session.")
    })?;
    Ok(lease)
}

/// Open one connection per thread. The caller owns the private profile directory
/// and initializes it once before bringing up readers or index workers.
pub fn connect(home: &Path, initialize: bool) -> Result<Connection> {
    #[cfg(windows)]
    if initialize {
        std::fs::create_dir_all(home)?;
    }
    #[cfg(windows)]
    let key = dpapi::key_for(home, initialize)?;
    #[cfg(unix)]
    let key = unix::key_for(home, initialize)?;
    open_catalog(home, initialize, key.as_slice())
}

fn open_catalog(home: &Path, initialize: bool, key: &[u8]) -> Result<Connection> {
    let path = home.join("catalog.db");
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    if initialize {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let mut db = Connection::open_with_flags(path, flags)?;
    apply_key(&db, key)?;
    db.busy_timeout(Duration::from_secs(20))?;
    db.execute_batch(
        "PRAGMA temp_store=MEMORY; PRAGMA foreign_keys=ON;
                     PRAGMA secure_delete=ON; PRAGMA cache_size=-8192;",
    )?;
    // Force authentication of an existing database before handing it out.
    let has_state: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='state')",
        [],
        |row| row.get(0),
    )?;
    if has_state {
        let model: String = db.query_row("SELECT model FROM state WHERE id=1", [], |r| r.get(0))?;
        ensure!(
            matches!(model.as_str(), "mini" | "multi"),
            "Unknown text model"
        );
    } else {
        ensure!(initialize, "Catalog has not been initialized");
        let mode: String = db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        ensure!(mode.eq_ignore_ascii_case("wal"), "WAL mode unavailable");
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(FRESH)?;
        tx.commit()?;
    }
    db.execute_batch("PRAGMA synchronous=NORMAL")?;
    Ok(db)
}
