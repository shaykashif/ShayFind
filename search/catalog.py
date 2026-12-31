"""Encrypted library. Each thread owns a connection. Index writes are short WAL transactions."""

import os
import secrets
from contextlib import contextmanager
from pathlib import Path

import sqlcipher3 as sqlite
import packs
from privacy import protect, safe_root, unprotect

HOME = packs.PROFILE
SCHEMA = """
CREATE TABLE IF NOT EXISTS state(
 id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER DEFAULT 0, files INTEGER DEFAULT 0,
 passages INTEGER DEFAULT 0, model TEXT NOT NULL, generation INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS folders(
 id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT UNIQUE NOT NULL);
CREATE TABLE IF NOT EXISTS files(
 id INTEGER PRIMARY KEY AUTOINCREMENT, folder INTEGER NOT NULL REFERENCES folders ON DELETE CASCADE,
 path TEXT UNIQUE NOT NULL, name TEXT NOT NULL, folded TEXT NOT NULL, kind TEXT NOT NULL, ext TEXT NOT NULL,
 modified INTEGER NOT NULL, size INTEGER NOT NULL, digest BLOB, family TEXT NOT NULL,
 ready INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS file_folder ON files(folder);
CREATE INDEX IF NOT EXISTS file_date ON files(modified);
CREATE INDEX IF NOT EXISTS file_family ON files(family);
CREATE INDEX IF NOT EXISTS file_hash ON files(digest);
CREATE INDEX IF NOT EXISTS file_prefix ON files(folded);
CREATE INDEX IF NOT EXISTS file_kind ON files(kind,modified);
CREATE INDEX IF NOT EXISTS file_ext ON files(ext,modified);
CREATE INDEX IF NOT EXISTS pending_files ON files(ready,kind) WHERE ready<>1;
CREATE INDEX IF NOT EXISTS failed_files ON files(id) WHERE ready=-1;
CREATE TABLE IF NOT EXISTS parts(
 id INTEGER PRIMARY KEY AUTOINCREMENT, file INTEGER NOT NULL REFERENCES files ON DELETE CASCADE,
 body TEXT NOT NULL, start REAL, finish REAL, page INTEGER, words TEXT);
CREATE INDEX IF NOT EXISTS part_file ON parts(file);
CREATE TABLE IF NOT EXISTS previews(
 part INTEGER PRIMARY KEY REFERENCES parts(id) ON DELETE CASCADE, jpeg BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS vectors(
 part INTEGER NOT NULL REFERENCES parts ON DELETE CASCADE,
 space TEXT NOT NULL, vec BLOB NOT NULL, PRIMARY KEY(space,part));
CREATE INDEX IF NOT EXISTS by_part ON vectors(part);
CREATE TABLE IF NOT EXISTS graphs(
 space TEXT NOT NULL, bucket INTEGER NOT NULL, high INTEGER NOT NULL,
 graph BLOB NOT NULL, PRIMARY KEY(space,bucket));
CREATE TABLE IF NOT EXISTS cells(
 id INTEGER PRIMARY KEY, space TEXT NOT NULL, bucket INTEGER NOT NULL, high INTEGER NOT NULL,
 center BLOB NOT NULL, members BLOB NOT NULL, codes BLOB NOT NULL);
CREATE INDEX IF NOT EXISTS cell_lookup ON cells(space,bucket,high);
CREATE TABLE IF NOT EXISTS routers(
 space TEXT PRIMARY KEY, graph BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS feedback(
 query BLOB NOT NULL, file INTEGER NOT NULL REFERENCES files ON DELETE CASCADE,
 votes INTEGER NOT NULL, PRIMARY KEY(query,file));
CREATE INDEX IF NOT EXISTS feedback_file ON feedback(file);
CREATE VIRTUAL TABLE IF NOT EXISTS names USING fts5(
 name, path, content='', contentless_delete=1, prefix='2 3', tokenize='unicode61 remove_diacritics 2');
CREATE VIRTUAL TABLE IF NOT EXISTS substrings USING fts5(
 name, content='', contentless_delete=1, tokenize='trigram');
CREATE VIRTUAL TABLE IF NOT EXISTS passages USING fts5(
 body, content='', contentless_delete=1, tokenize='porter unicode61 remove_diacritics 2');
CREATE TRIGGER IF NOT EXISTS added AFTER INSERT ON files BEGIN
 INSERT INTO names(rowid,name,path) VALUES(new.id,new.name,new.path);
 INSERT INTO substrings(rowid,name) VALUES(new.id,new.folded);
 UPDATE state SET files=files+1,revision=revision+1;
END;
CREATE TRIGGER IF NOT EXISTS removed AFTER DELETE ON files BEGIN
 DELETE FROM names WHERE rowid=old.id;
 DELETE FROM substrings WHERE rowid=old.id;
 UPDATE state SET files=files-1,revision=revision+1;
END;
CREATE TRIGGER IF NOT EXISTS part_added AFTER INSERT ON parts BEGIN
 UPDATE state SET passages=passages+1, revision=revision+1;
END;
CREATE TRIGGER IF NOT EXISTS part_removed AFTER DELETE ON parts BEGIN
 DELETE FROM passages WHERE rowid=old.id;
 UPDATE state SET passages=passages-1, revision=revision+1;
END;
CREATE TRIGGER IF NOT EXISTS vector_removed AFTER DELETE ON vectors BEGIN
 DELETE FROM graphs WHERE space=old.space AND bucket=old.part/32768;
 UPDATE state SET generation=generation+1,revision=revision+1;
END;
CREATE TRIGGER IF NOT EXISTS vector_backfill AFTER INSERT ON vectors
WHEN new.part < (SELECT max(part) FROM vectors WHERE space=new.space) BEGIN
 DELETE FROM graphs WHERE space=new.space AND bucket=new.part/32768 AND high>=new.part;
 UPDATE state SET generation=generation+1,revision=revision+1;
END;
CREATE TRIGGER IF NOT EXISTS cell_removed AFTER DELETE ON vectors BEGIN
 DELETE FROM cells WHERE space=old.space AND bucket=old.part/32768;
 DELETE FROM routers WHERE space=old.space;
END;
CREATE TRIGGER IF NOT EXISTS cell_backfill AFTER INSERT ON vectors
WHEN EXISTS(SELECT 1 FROM cells WHERE space=new.space AND bucket=new.part/32768 AND high>=new.part)
BEGIN
 DELETE FROM cells WHERE space=new.space AND bucket=new.part/32768;
 DELETE FROM routers WHERE space=new.space;
END;
"""


def key_for(home):
    if os.name != "nt":
        from unix_local import session_key
        return session_key(home)
    home.mkdir(exist_ok=True, parents=True)
    key = home / "key.dpapi"
    if not key.exists():
        if (home / "catalog.db").exists():
            raise RuntimeError("The Windows encryption key for this library is missing.")
        with key.open("xb") as f:
            f.write(protect(secrets.token_bytes(32)))
    raw = unprotect(key.read_bytes())
    if len(raw) != 32:
        raise RuntimeError("Cannot unlock this library.")
    return raw


def connect(home=HOME, *, initialize=False, model=None):
    key = key_for(home)
    db = sqlite.connect(str(home / "catalog.db"), timeout=20, isolation_level=None)
    db.row_factory = sqlite.Row
    db.execute(f"""PRAGMA key="x'{key.hex()}'" """)
    if not db.execute("PRAGMA cipher_version").fetchone():
        raise RuntimeError("SQLCipher is required.")
    db.execute("PRAGMA temp_store=MEMORY")
    db.execute("PRAGMA foreign_keys=ON")
    db.execute("PRAGMA secure_delete=ON")
    db.execute("PRAGMA cache_size=-8192")
    if initialize:
        db.execute("PRAGMA journal_mode=WAL")
        db.executescript(SCHEMA)
        db.execute("INSERT OR IGNORE INTO state(id,model) VALUES(1,?)", (model or "mini",))
        _init_pack_queue(db)
        _visual_upgrade(db)
        if model:
            switch_model(db, model)
        refresh_packs(db)
    db.execute("PRAGMA synchronous=NORMAL")
    return db


def switch_model(db, model):
    if model == db.execute("SELECT model FROM state").fetchone()[0]:
        return
    # Keep FTS, OCR, speech and scene vectors available throughout the change.
    with transaction(db):
        db.execute("DELETE FROM pending_packs WHERE pack='languages'")
        db.execute("DELETE FROM vectors WHERE space='text'")
        db.execute(
            "UPDATE files SET ready=3 WHERE ready=1 AND EXISTS "
            "(SELECT 1 FROM parts WHERE file=files.id AND body<>'')"
        )
        db.execute("UPDATE state SET model=?,revision=revision+1", (model,))


def _init_pack_queue(db):
    """Track skipped work per file. Old installations may already have complete media."""
    with transaction(db):
        if db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='pending_packs'").fetchone():
            return
        db.execute("""CREATE TABLE pending_packs(
            file INTEGER NOT NULL REFERENCES files ON DELETE CASCADE,
            pack TEXT NOT NULL, PRIMARY KEY(file,pack))""")
        db.execute("CREATE INDEX pending_by_pack ON pending_packs(pack,file)")
        # Upgrade old name-only or OCR-only rows once. A completed visual
        # vector or transcript must survive opening the profile in core.
        db.execute("""INSERT INTO pending_packs
            SELECT f.id, CASE WHEN f.kind='image' OR
                (f.kind='video' AND EXISTS (SELECT 1 FROM parts p WHERE p.file=f.id))
                THEN 'photos' ELSE 'recordings' END
            FROM files f WHERE f.digest IS NOT NULL AND f.kind IN ('audio','image','video')
            AND NOT EXISTS (SELECT 1 FROM parts p WHERE p.file=f.id AND
                (f.kind='audio' OR EXISTS (SELECT 1 FROM vectors v WHERE v.part=p.id AND v.space='visual')))""")


def _visual_upgrade(db):
    # Two different encoders can have the same dimensions. Preserve OCR,
    # transcripts and thumbnails until each affected file is reprocessed.
    with transaction(db):
        db.execute("CREATE TABLE IF NOT EXISTS encoders(space TEXT PRIMARY KEY, name TEXT NOT NULL)")
        if db.execute("SELECT 1 FROM encoders WHERE space='visual' AND name='clip-vit-b32'").fetchone():
            return
        db.execute("""INSERT OR IGNORE INTO pending_packs
            SELECT DISTINCT p.file, 'photos' FROM parts p
            JOIN vectors v ON p.id=v.part WHERE v.space='visual'""")
        db.execute("DELETE FROM vectors WHERE space='visual'")
        for table in ("graphs", "cells", "routers"):
            db.execute(f"DELETE FROM {table} WHERE space='visual'")
        db.execute("INSERT OR REPLACE INTO encoders VALUES ('visual', 'clip-vit-b32')")


def refresh_packs(db):
    """Schedule work enabled by installed packs. The caller starts normal index workers."""
    photos, recordings = packs.has_pack("photos"), packs.has_pack("recordings")
    languages = packs.has_pack("languages")
    with transaction(db):
        count = 0
        # Extraction also rebuilds missing text embeddings. An unchanged
        # digest must not short-circuit a newly available decoder (ready=4).
        if photos or recordings:
            count += db.execute("""UPDATE files SET ready=4 WHERE ready IN (1,3)
                AND (kind<>'video' OR ?)
                AND id IN (SELECT file FROM pending_packs WHERE
                  (pack='photos' AND ?) OR (pack='recordings' AND ?))""",
                (recordings, photos, recordings)).rowcount
        if languages:
            count += db.execute("""UPDATE files SET ready=3 WHERE ready=1
                AND id IN (SELECT file FROM pending_packs WHERE pack='languages')""").rowcount
        return count


@contextmanager
def transaction(db, write=True):
    db.execute("BEGIN IMMEDIATE" if write else "BEGIN")
    try:
        yield
        db.execute("COMMIT")
    except BaseException:
        if db.in_transaction:
            db.execute("ROLLBACK")
        raise


def roots(db):
    return {r["id"]: Path(r["path"]) for r in db.execute("SELECT * FROM folders ORDER BY path")}


def add(db, path):
    root = safe_root(Path(path))
    with transaction(db):
        for old in roots(db).values():
            if old.is_relative_to(root) or root.is_relative_to(old):
                raise ValueError("This folder overlaps a folder already in the library.")
        db.execute("INSERT INTO folders(path) VALUES (?)", (str(root),))
        db.execute("UPDATE state SET revision=revision+1")


def remove(db, path):
    # A disconnected drive must still be removable. Do not stat the supplied path here.
    with transaction(db):
        if not db.execute("DELETE FROM folders WHERE path=?", (str(path),)).rowcount:
            raise ValueError("This folder is no longer in the library.")
        db.execute("UPDATE state SET revision=revision+1")
    db.execute("PRAGMA wal_checkpoint(PASSIVE)")
