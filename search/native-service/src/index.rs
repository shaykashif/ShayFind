//! Short-lived native index worker. One writer, one graph-compatible schema.
use crate::{names, text, walker};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use sha2::{Digest, Sha256};
use shay_embedding::Encoder;
use shay_store::rusqlite::{Connection, params};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub fn roots(db: &Connection) -> Result<Vec<(i64, PathBuf)>> {
    let mut st = db.prepare("SELECT id,path FROM folders ORDER BY id")?;
    Ok(st
        .query_map([], |row| {
            Ok((row.get(0)?, PathBuf::from(row.get::<_, String>(1)?)))
        })?
        .collect::<Result<_, _>>()?)
}

type Record = (PathBuf, i64, i64);

fn register(db: &mut Connection, fid: i64, batch: &mut Vec<Record>) -> Result<()> {
    let tx = db.transaction()?;
    {
        let mut seen = tx.prepare_cached("INSERT INTO scanned(path) VALUES (?)")?;
        let mut insert=tx.prepare_cached("INSERT INTO files(folder,path,size,modified,name,folded,ext,kind,family)
            VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(path) DO UPDATE SET size=excluded.size,
            modified=excluded.modified,ready=0,kind=excluded.kind,
            digest=CASE WHEN files.kind=excluded.kind THEN files.digest END
            WHERE files.modified<>excluded.modified OR files.size<>excluded.size OR files.kind<>excluded.kind")?;
        let mut same=tx.prepare_cached("SELECT EXISTS(SELECT 1 FROM files WHERE folder=? AND path=? AND size=? AND modified=? AND ready=1)")?;
        for (p, size, time) in batch.drain(..) {
            let path = p.to_str().context("invalid filename")?;
            seen.execute([path])?;
            if same.query_row(params![fid, path, size, time], |r| r.get::<_, bool>(0))? {
                continue;
            }
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .context("invalid filename")?;
            let ext = p.extension().and_then(|n| n.to_str()).unwrap_or_default();
            insert.execute(params![
                fid,
                path,
                size,
                time,
                name,
                names::fold(name),
                names::fold(ext),
                names::kind(&p),
                names::family(name)
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn scan(db: &mut Connection, fid: i64, root: &Path) -> Result<()> {
    // Keep the seen set on this private, memory-only connection. Prune only
    // if the entire tree was readable. Preserve IDs and feedback on edits.
    db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS scanned(path TEXT PRIMARY KEY) WITHOUT ROWID; DELETE FROM scanned;")?;
    let mut rows = Vec::with_capacity(200);
    walker::visit(root, |path, size, modified| {
        rows.push((
            path,
            size.try_into().map_err(io::Error::other)?,
            modified.try_into().map_err(io::Error::other)?,
        ));
        if rows.len() == 200 {
            register(db, fid, &mut rows).map_err(io::Error::other)?
        }
        Ok(())
    })?;
    if !rows.is_empty() {
        register(db, fid, &mut rows)?
    }
    db.execute("DELETE FROM files WHERE folder=? AND NOT EXISTS(SELECT 1 FROM scanned WHERE scanned.path=files.path)",[fid])?;
    Ok(())
}

fn unchanged(path: &Path, size: i64, time: i64) -> bool {
    if !walker::allowed_file(path) {
        return false;
    }
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    let modified = {
        use std::os::windows::fs::MetadataExt;
        (i128::from(meta.last_write_time()) - 116_444_736_000_000_000) * 100
    };
    #[cfg(unix)]
    let modified = {
        use std::os::unix::fs::MetadataExt;
        i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec())
    };
    meta.is_file() && meta.len() == size as u64 && modified == i128::from(time)
}

fn hint(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("py") => "Python",
        Some("cs") => "C#",
        Some("rs") => "Rust",
        Some("cpp") => "C++",
        Some("js") => "JavaScript",
        Some("md") => "Markdown",
        _ => "",
    }
}

static CAMEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^\pL\pN_])([A-Za-z]*[a-z][A-Z][\pL\pN_]*)").unwrap());

struct Item {
    id: i64,
    path: PathBuf,
    size: i64,
    time: i64,
}

pub fn text_model(db: &Connection, home: &Path, app: &Path) -> Result<Option<PathBuf>> {
    let model: String = db.query_row("SELECT model FROM state", [], |r| r.get(0))?;
    Ok(match model.as_str() {
        "mini" => Some(shay_embedding::mini(app)),
        "multi" => crate::packs::location(home, app, "languages").map(|p| p.join("multi")),
        _ => anyhow::bail!("unsupported text model"),
    })
}

struct Indexer<'a> {
    app: &'a Path,
    model: Option<PathBuf>,
    encoder: Option<Encoder>,
    media: crate::media::Media<'a>,
}

fn bytes(v: Vec<f32>) -> Vec<u8> {
    v.into_iter().flat_map(f32::to_le_bytes).collect()
}

impl Indexer<'_> {
    fn embed(
        &mut self,
        path: &Path,
        bodies: impl Iterator<Item = impl AsRef<str>>,
    ) -> Result<Vec<Vec<f32>>> {
        let Some(model) = &self.model else {
            return Ok(vec![]);
        };
        let name = names::expand(path.file_name().unwrap().to_str().unwrap());
        let inputs: Vec<_> = bodies
            .map(|s| format!("{} {}\n{}", hint(path), name, names::expand(s.as_ref())))
            .collect();
        if inputs.is_empty() {
            return Ok(vec![]);
        }
        if self.encoder.is_none() {
            self.encoder = Some(Encoder::new(model, &shay_embedding::runtime(&self.app))?);
        }
        let embeddings = self.encoder.as_mut().unwrap().embed(&inputs)?;
        ensure!(embeddings.len() == inputs.len(), "missing embeddings");
        Ok(embeddings)
    }

    fn reembed(&mut self, db: &mut Connection, row: &Item) -> Result<()> {
        // Preserve document page numbers, thumbnails, speech timing, feedback and visual vectors.
        let parts = db
            .prepare_cached(
                "SELECT id,body FROM parts p WHERE p.file=? AND p.body<>''
            AND NOT EXISTS (SELECT 1 FROM vectors WHERE part=p.id AND space='text') ORDER BY id",
            )?
            .query_map([row.id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let embeddings = self.embed(&row.path, parts.iter().map(|(_, s)| s))?;
        ensure!(unchanged(&row.path, row.size, row.time), "file changed");
        let tx = db.transaction()?;
        let updated = tx.execute(
            "UPDATE files SET ready=1 WHERE id=? AND modified=? AND size=? AND ready<>1",
            params![row.id, row.time, row.size],
        )?;
        ensure!(updated == 1, "stale file during re-embedding");
        if self.model.is_none() && !parts.is_empty() {
            tx.execute(
                "INSERT OR IGNORE INTO pending_packs VALUES(?,'languages')",
                [row.id],
            )?;
        } else {
            tx.execute(
                "DELETE FROM pending_packs WHERE file=? AND pack='languages'",
                [row.id],
            )?;
            for ((pid, _), v) in parts.into_iter().zip(embeddings) {
                tx.prepare_cached("INSERT INTO vectors VALUES(?,'text',?)")?
                    .execute(params![pid, bytes(v)])?;
            }
        }
        tx.execute("UPDATE state SET revision=revision+1", [])?;
        tx.commit()?;
        Ok(())
    }

    fn index_one(
        &mut self,
        db: &mut Connection,
        row: &Item,
        kind: &str,
        ready: i64,
        preserve: &mut bool,
    ) -> Result<()> {
        let path = &row.path;
        ensure!(unchanged(path, row.size, row.time), "stale file");
        if ready == 3 {
            *preserve = true;
            return self.reembed(db, row);
        }
        let plain = names::plain(path);
        let mut file = File::open(path)?;
        let mut data = Vec::new();
        if plain {
            data.reserve((row.size as usize).min(8 << 20));
            file.by_ref().take(8 << 20).read_to_end(&mut data)?;
        }
        let mut hash = Sha256::new();
        hash.update(&data);
        let mut buf = [0u8; 65536];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
        drop(file);
        let digest = hash.finalize();
        ensure!(unchanged(path, row.size, row.time), "file changed");
        let gap = self.media.gap(kind);
        if db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM files WHERE id=? AND digest=?)")?
            .query_row(params![row.id, &digest[..]], |r| r.get::<_, bool>(0))?
        {
            *preserve = true;
            let upgrade = db.prepare_cached("SELECT EXISTS(SELECT 1 FROM pending_packs WHERE file=? AND pack<>'languages' AND pack<>coalesce(?,''))")?
                .query_row(params![row.id,gap],|r|r.get::<_,bool>(0))?;
            if !upgrade && ready != 4 {
                if db.prepare_cached("SELECT EXISTS(SELECT 1 FROM parts p WHERE file=? AND body<>'' AND NOT EXISTS
                    (SELECT 1 FROM vectors WHERE part=p.id AND space='text'))")?
                    .query_row([row.id],|r|r.get::<_,bool>(0))? {
                    return self.reembed(db,row);
                }
                db.execute(
                    "UPDATE files SET ready=1 WHERE id=? AND modified=? AND size=?",
                    params![row.id, row.time, row.size],
                )?;
                return Ok(());
            }
        }
        let parts = if plain {
            text::decode(&data)
                .into_iter()
                .map(crate::media::Part::text)
                .collect()
        } else {
            self.media.extract(path, kind)?
        };
        drop(data);
        let bodies = parts
            .iter()
            .map(|p| &p.text)
            .filter(|s| !s.trim().is_empty());
        let deferred = self.model.is_none() && bodies.clone().next().is_some();
        let mut embeddings = self.embed(path, bodies)?.into_iter();
        ensure!(unchanged(path, row.size, row.time), "file changed");
        let tx = db.transaction()?;
        let changed = tx.execute(
            "UPDATE files SET digest=?,ready=1 WHERE id=? AND modified=? AND size=? AND ready<>1",
            params![&digest[..], row.id, row.time, row.size],
        )?;
        ensure!(changed == 1, "stale row");
        tx.execute("DELETE FROM parts WHERE file=?", [row.id])?;
        tx.execute("DELETE FROM pending_packs WHERE file=?", [row.id])?;
        for pack in [gap, deferred.then_some("languages")].into_iter().flatten() {
            tx.execute(
                "INSERT INTO pending_packs VALUES(?,?)",
                params![row.id, pack],
            )?;
        }
        for p in parts {
            let body = p.text;
            tx.prepare_cached(
                "INSERT INTO parts(file,body,start,finish,page,words) VALUES(?,?,?,?,?,?)",
            )?
            .execute(params![row.id, body, p.start, p.end, p.page, p.words])?;
            let pid = tx.last_insert_rowid();
            let extra = CAMEL
                .captures_iter(&body)
                .map(|m| m.get(1).unwrap().as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let expanded = format!("{body} {}", names::expand(&extra));
            tx.prepare_cached("INSERT INTO passages(rowid,body) VALUES(?,?)")?
                .execute(params![pid, expanded])?;
            if let Some(jpeg) = p.preview {
                tx.prepare_cached("INSERT INTO previews VALUES(?,?)")?
                    .execute(params![pid, jpeg])?;
            }
            let text_vector = if !deferred && !body.trim().is_empty() {
                Some(embeddings.next().context("missing text vector")?)
            } else {
                None
            };
            for (space, v) in [("text", text_vector), ("visual", p.visual)] {
                if let Some(v) = v {
                    tx.prepare_cached("INSERT INTO vectors(part,space,vec) VALUES(?,?,?)")?
                        .execute(params![pid, space, bytes(v)])?;
                }
            }
        }
        tx.execute("UPDATE state SET revision=revision+1", [])?;
        tx.commit()?;
        Ok(())
    }
}

pub const PARTIAL: u8 = 4;

pub fn run(home: &Path, app: &Path) -> Result<u8> {
    let mut db = shay_store::connect(home, false)?;
    let mut outcome = 0;
    // The catalog's insert/delete triggers do not cover timestamp-only
    // changes. Even when a digest stays the same a date filter can change.
    db.execute_batch(
        "CREATE TEMP TABLE offline(id INTEGER PRIMARY KEY);
        CREATE TEMP TRIGGER changed_time AFTER UPDATE OF modified ON main.files
        WHEN new.modified<>old.modified BEGIN UPDATE state SET revision=revision+1; END;",
    )?;
    for (id, root) in roots(&db)? {
        if let Err(err) = scan(&mut db, id, &root) {
            if std::env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
                eprintln!("scan {id}: {err:#}");
            }
            db.execute("INSERT INTO offline VALUES(?)", [id])?;
            outcome |= PARTIAL;
        }
    }
    let mut indexer = Indexer {
        app,
        model: text_model(&db, home, app)?,
        encoder: None,
        media: crate::media::Media::new(home, app),
    };
    let text_only = app.join("TEXT-ONLY.txt").is_file();
    // Page pending work rather than retaining every file path while the model runs.
    let (mut size, mut id) = (-1i64, 0i64);
    loop {
        let batch = {
            let mut st = db.prepare_cached(
                "SELECT id,path,size,modified,kind,ready FROM files
                WHERE ready<>1 AND folder NOT IN (SELECT id FROM offline)
                AND (size,id)>(?,?) ORDER BY size,id LIMIT 256",
            )?;
            st.query_map(params![size, id], |r| {
                Ok((
                    Item {
                        id: r.get(0)?,
                        path: PathBuf::from(r.get::<_, String>(1)?),
                        size: r.get(2)?,
                        time: r.get(3)?,
                    },
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        if batch.is_empty() {
            break;
        }
        for (row, kind, ready) in batch {
            (size, id) = (row.size, row.id);
            let mut preserve = false;
            if !names::plain(&row.path) && (kind == "other" || text_only) {
                db.execute("UPDATE files SET ready=1 WHERE id=?", [id])?;
            } else if let Err(err) = indexer.index_one(&mut db, &row, &kind, ready, &mut preserve) {
                if std::env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
                    eprintln!("index {id}: {err:#}");
                }
                let tx = db.transaction()?;
                if preserve && unchanged(&row.path, row.size, row.time) {
                    tx.execute("UPDATE files SET ready=-1 WHERE id=?", [id])?;
                } else {
                    tx.execute("DELETE FROM parts WHERE file=?", [id])?;
                    tx.execute("DELETE FROM pending_packs WHERE file=?", [id])?;
                    tx.execute("UPDATE files SET digest=NULL,ready=-1 WHERE id=?", [id])?;
                }
                tx.commit()?;
                outcome |= PARTIAL;
            }
        }
    }
    drop(indexer);
    crate::neighbors::persist(&db)?;
    Ok(outcome)
}
