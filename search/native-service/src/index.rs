//! Short-lived native index worker. One writer, one graph-compatible schema.
use crate::{names, text, walker};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use sha2::{Digest, Sha256};
use shay_embedding::{BATCH_SIZE, Encoder};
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

fn register(db: &mut Connection, fid: i64, batch: &mut Vec<Record>, fresh: bool) -> Result<()> {
    let tx = db.transaction()?;
    {
        let mut seen = tx.prepare_cached("INSERT INTO scanned(path) VALUES (?)")?;
        let mut insert=tx.prepare_cached("INSERT INTO files(folder,path,size,modified,name,folded,ext,kind,family,ready)
            VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(path) DO UPDATE SET size=excluded.size,
            modified=excluded.modified,ready=excluded.ready,kind=excluded.kind,
            digest=CASE WHEN files.kind=excluded.kind THEN files.digest END
            WHERE files.modified<>excluded.modified OR files.size<>excluded.size OR files.kind<>excluded.kind")?;
        let mut same=tx.prepare_cached("SELECT EXISTS(SELECT 1 FROM files WHERE folder=? AND path=? AND size=? AND modified=? AND ready=1)")?;
        for (p, size, time) in batch.drain(..) {
            let path = p.to_str().context("invalid filename")?;
            if !fresh {
                seen.execute([path])?;
                if same.query_row(params![fid, path, size, time], |r| r.get::<_, bool>(0))? {
                    continue;
                }
            }
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .context("invalid filename")?;
            let ext = p.extension().and_then(|n| n.to_str()).unwrap_or_default();
            // Filename-only formats need no decoder, digest or embedding.
            // Finish these in the scan transaction instead of one WAL commit
            // per file. Keep processing pending rows left by older builds.
            let kind = names::kind(&p);
            let complete = kind == "other" && !names::plain(&p);
            insert.execute(params![
                fid,
                path,
                size,
                time,
                name,
                names::fold(name),
                names::fold(ext),
                kind,
                names::family(name),
                complete
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn scan(db: &mut Connection, fid: i64, root: &Path, subtree: bool) -> Result<()> {
    // Keep the seen set on this private, memory-only connection. Prune only
    // if the entire tree was readable. Preserve IDs and feedback on edits.
    // Separate root scans can clear the set. A targeted batch needs the
    // union of all visited paths when scheduling pending work below.
    if !subtree {
        db.execute_batch("DELETE FROM scanned;")?;
    }
    // A previously empty root has no stale rows to reconcile. The worker
    // owns registration and the full scan processes all pending rows, so
    // there is no reason to copy every new path into the temporary tree.
    // A retry after an interrupted import will see rows and reconcile them.
    let fresh = !subtree
        && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE folder=?)",
            [fid],
            |row| row.get::<_, bool>(0),
        )?;
    // Make the first names available promptly, then amortize encrypted
    // page writes and FTS segment merges. Bound both path bytes and count.
    let mut limit = 200;
    let mut path_bytes = 0;
    let mut rows = Vec::with_capacity(limit);
    walker::visit(root, |path, size, modified| {
        path_bytes += path.as_os_str().len();
        rows.push((
            path,
            size.try_into().map_err(io::Error::other)?,
            modified.try_into().map_err(io::Error::other)?,
        ));
        if rows.len() == limit || path_bytes >= 1024 * 1024 {
            register(db, fid, &mut rows, fresh).map_err(io::Error::other)?;
            path_bytes = 0;
            if fresh {
                limit = 2048;
            }
        }
        Ok(())
    })?;
    if !rows.is_empty() {
        register(db, fid, &mut rows, fresh)?
    }
    if subtree {
        prune_subtree(db, fid, root)?;
    } else if !fresh {
        db.execute("DELETE FROM files WHERE folder=? AND NOT EXISTS(SELECT 1 FROM scanned WHERE scanned.path=files.path)",[fid])?;
    }
    Ok(())
}

fn prune_subtree(db: &Connection, fid: i64, root: &Path) -> Result<()> {
    // Walkers store absolute paths with the native separator. Exact binary
    // bounds avoid LIKE wildcards, case folding and sibling-prefix matches.
    let root = root.to_str().context("invalid folder")?;
    let sep = std::path::MAIN_SEPARATOR;
    let lower = format!("{root}{sep}");
    let upper = format!("{root}{}", char::from(sep as u8 + 1));
    // Keep the folder guard, but let SQLite seek in the unique path index.
    // A plain folder=? can otherwise scan every row in the watched library.
    db.execute(
        "DELETE FROM files WHERE path>=? AND path<? AND +folder=?
         AND NOT EXISTS (SELECT 1 FROM scanned WHERE scanned.path=files.path)",
        params![lower, upper, fid],
    )?;
    Ok(())
}

fn unchanged(path: &Path, size: i64, time: i64) -> bool {
    if !walker::allowed_file(path) {
        return false;
    }
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    meta.is_file() && meta.len() == size as u64 && modified_ns(&meta) == i128::from(time)
}

fn modified_ns(meta: &std::fs::Metadata) -> i128 {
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
    modified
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

#[derive(Clone)]
struct Item {
    id: i64,
    path: PathBuf,
    size: i64,
    time: i64,
    indexed: bool,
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
    helper: Option<Encoder>,
    parallel: bool,
    media: crate::media::Media<'a>,
}

fn bytes(v: Vec<f32>) -> Vec<u8> {
    v.into_iter().flat_map(f32::to_le_bytes).collect()
}

struct Prepared {
    row: Item,
    preserve: bool,
    digest: [u8; 32],
    parts: Vec<crate::media::Part>,
    gap: Option<&'static str>,
    deferred: bool,
    inputs: Vec<String>,
}

type Vectors = Vec<Vec<f32>>;

struct Job<'a> {
    input: &'a [String],
    output: Option<Result<Vectors>>,
}

fn jobs<'a>(files: impl Iterator<Item = &'a [String]>) -> Vec<Job<'a>> {
    // Dynamic quantization sees all tokens in one batch. Never pack together
    // short files or rebalance a partial batch to occupy a second worker.
    files
        .flat_map(|file| file.chunks(BATCH_SIZE))
        .map(|input| Job {
            input,
            output: None,
        })
        .collect()
}

// Paths are immutable for a file ID. A rename gets a new ID, and a
// language switch clears text vectors before starting the next worker.
// Reuse only identical, ordered, whole batches. Recompute the tail even
// if the new shorter tail happens to be a prefix of the old one.
fn reuse(
    db: &Connection,
    id: i64,
    parts: &[crate::media::Part],
    batches: &mut [Job],
) -> Result<()> {
    if parts.iter().any(|p| p.text.trim().is_empty()) {
        return Ok(());
    }
    let mut st = db.prepare_cached(
        "SELECT p.body,v.vec FROM parts p LEFT JOIN vectors v
         ON v.part=p.id AND v.space='text' WHERE p.file=? ORDER BY p.id",
    )?;
    let mut old = st.query([id])?;
    for (chunk, job) in parts.chunks_exact(BATCH_SIZE).zip(batches) {
        let mut found = Vec::with_capacity(BATCH_SIZE);
        for (i, part) in chunk.iter().enumerate() {
            let Some(row) = old.next()? else {
                return Ok(());
            };
            let body = row.get_ref(0)?.as_str()?;
            if body.trim().is_empty() {
                return Ok(());
            }
            if found.len() != i || body != part.text {
                continue;
            }
            let Ok(blob) = row.get_ref(1)?.as_blob() else {
                continue;
            };
            if let Ok(v) = crate::neighbors::decode(blob, shay_embedding::WIDTH) {
                if v.iter().all(|v| v.is_finite()) {
                    found.push(v);
                }
            }
        }
        if found.len() == BATCH_SIZE {
            job.output = Some(Ok(found));
        }
    }
    Ok(())
}

fn process(encoder: &mut Encoder, job: &mut Job) {
    job.output = Some(encoder.embed(job.input).and_then(|v| {
        ensure!(v.len() == job.input.len(), "missing embeddings");
        Ok(v)
    }));
}

// A group shares one WAL commit. Isolate each member so a stale file or
// failed insert cannot leave partial rows or undo another file's changes.
fn isolated(
    group: &mut shay_store::rusqlite::Transaction<'_>,
    write: impl FnOnce(&Connection) -> Result<()>,
) -> Result<Result<()>> {
    // A savepoint failure aborts the group. Only a file error with a
    // successful rollback may be handled while committing its siblings.
    let file = group.savepoint()?;
    let result = write(&file);
    if result.is_ok() {
        file.commit()?;
    } else {
        file.finish()?;
    }
    Ok(result)
}

impl Indexer<'_> {
    fn encode(&mut self, work: &mut [Job]) -> Result<()> {
        let mut pending: Vec<_> = work.iter_mut().filter(|job| job.output.is_none()).collect();
        if pending.is_empty() {
            return Ok(());
        }
        let model = self.model.as_deref().context("missing model")?;
        let runtime = shay_embedding::runtime(self.app);
        let threads = if self.parallel {
            2
        } else {
            std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(5)
        };
        if self.encoder.is_none() {
            self.encoder = Some(Encoder::for_index(model, &runtime, threads)?);
        }
        let primary = self.encoder.as_mut().unwrap();
        if self.parallel && pending.len() > 1 {
            if self.helper.is_none() {
                self.helper = Encoder::for_index(model, &runtime, threads).ok();
                self.parallel = self.helper.is_some();
            }
            if let Some(helper) = &mut self.helper {
                // Pull intact batches, longest first, so a fast worker can
                // take another while the other is busy. Only references move.
                // Outputs remain in their original file and passage order.
                pending.sort_by_key(|job| job.input.len());
                let queue = std::sync::Mutex::new(pending);
                let drain = |encoder: &mut Encoder| loop {
                    let next = queue.lock().unwrap().pop();
                    let Some(job) = next else { break };
                    process(encoder, job);
                };
                let complete = std::thread::scope(|scope| {
                    let spawned = std::thread::Builder::new().spawn_scoped(scope, || drain(helper));
                    drain(primary);
                    spawned.is_ok_and(|handle| handle.join().is_ok())
                });
                drop(queue);
                if !complete || work.iter().any(|j| !matches!(j.output, Some(Ok(_)))) {
                    // A failed second scratch allocation must not discard
                    // otherwise indexable files. Retry just the missing work.
                    self.parallel = false;
                    self.helper = None;
                    for job in work {
                        if !matches!(job.output, Some(Ok(_))) {
                            process(primary, job);
                        }
                    }
                }
                return Ok(());
            }
        }
        for job in pending {
            process(primary, job);
        }
        Ok(())
    }

    fn flush(
        &mut self,
        db: &mut Connection,
        queue: &mut Vec<Prepared>,
        outcome: &mut u8,
    ) -> Result<()> {
        if queue.is_empty() {
            return Ok(());
        }
        let mut batches = jobs(queue.iter().map(|file| file.inputs.as_slice()));
        let mut offset = 0;
        for file in queue.iter() {
            let count = file.inputs.len().div_ceil(BATCH_SIZE);
            if file.row.indexed && file.inputs.len() >= BATCH_SIZE && names::plain(&file.row.path) {
                reuse(
                    db,
                    file.row.id,
                    &file.parts,
                    &mut batches[offset..offset + count],
                )?;
            }
            offset += count;
        }
        // If the runtime cannot load, leave each failed file eligible for retry.
        let init = self.encode(&mut batches);
        let mut outputs = batches.into_iter().map(|b| {
            b.output.unwrap_or_else(|| {
                Err(anyhow::anyhow!(
                    "index encoder unavailable: {:?}",
                    init.as_ref().err()
                ))
            })
        });
        let results: Vec<Result<Vectors>> = queue
            .iter()
            .map(|file| {
                let chunks = outputs
                    .by_ref()
                    .take(file.inputs.len().div_ceil(BATCH_SIZE))
                    .collect::<Vec<_>>();
                let mut vectors = Vec::with_capacity(file.inputs.len());
                for chunk in chunks {
                    vectors.extend(chunk?);
                }
                ensure!(
                    vectors.len() == file.inputs.len(),
                    "incomplete document embeddings"
                );
                Ok(vectors)
            })
            .collect();
        // Inference and extraction finish before taking the writer lock.
        // Only the bounded plain-text queue can contain multiple files.
        let grouped = queue.len() > 1;
        let mut tx = db.transaction()?;
        let mut errors = Vec::new();
        for (file, result) in queue.drain(..).zip(results) {
            let Prepared {
                row,
                preserve,
                parts,
                gap,
                deferred,
                digest,
                ..
            } = file;
            let write =
                |db: &Connection| Self::write(db, &row, parts, gap, deferred, digest, result?);
            let stored = if grouped {
                isolated(&mut tx, write)?
            } else {
                write(&tx)
            };
            if let Err(e) = stored {
                errors.push((row, preserve, e));
            }
        }
        if grouped || errors.is_empty() {
            tx.commit()?;
        } else {
            tx.rollback()?;
        }
        for (row, preserve, err) in errors {
            failed(db, &row, preserve, err)?;
            *outcome |= PARTIAL;
        }
        Ok(())
    }

    fn inputs(&self, path: &Path, bodies: impl Iterator<Item = impl AsRef<str>>) -> Vec<String> {
        if self.model.is_none() {
            return vec![];
        };
        let name = names::expand(path.file_name().unwrap().to_str().unwrap());
        bodies
            .map(|s| format!("{} {}\n{}", hint(path), name, names::expand(s.as_ref())))
            .collect()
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
        let parts: Vec<_> = parts
            .into_iter()
            .filter(|(_, body)| !body.trim().is_empty())
            .collect();
        let texts = self.inputs(&row.path, parts.iter().map(|(_, s)| s));
        let mut batches = jobs(std::iter::once(texts.as_slice()));
        self.encode(&mut batches)?;
        let mut embeddings = Vec::with_capacity(texts.len());
        for batch in batches {
            embeddings.extend(batch.output.context("missing model output")??);
        }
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

    fn prepare(
        &mut self,
        db: &mut Connection,
        row: &Item,
        kind: &str,
        ready: i64,
        preserve: &mut bool,
    ) -> Result<Option<Prepared>> {
        let path = &row.path;
        ensure!(unchanged(path, row.size, row.time), "stale file");
        if ready == 3 {
            *preserve = true;
            return self.reembed(db, row).map(|_| None);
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
                    return self.reembed(db, row).map(|_| None);
                }
                db.execute(
                    "UPDATE files SET ready=1 WHERE id=? AND modified=? AND size=?",
                    params![row.id, row.time, row.size],
                )?;
                return Ok(None);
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
        let inputs = self.inputs(path, bodies);
        Ok(Some(Prepared {
            row: row.clone(),
            preserve: *preserve,
            digest: digest.into(),
            parts,
            gap,
            deferred,
            inputs,
        }))
    }

    fn write(
        tx: &Connection,
        row: &Item,
        parts: Vec<crate::media::Part>,
        gap: Option<&'static str>,
        deferred: bool,
        digest: [u8; 32],
        embeddings: Vectors,
    ) -> Result<()> {
        let path = &row.path;
        let mut embeddings = embeddings.into_iter();
        ensure!(unchanged(path, row.size, row.time), "file changed");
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
        Ok(())
    }
}

fn failed(db: &mut Connection, row: &Item, preserve: bool, err: anyhow::Error) -> Result<()> {
    let id = row.id;
    if std::env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
        eprintln!("index {id}: {err:#}");
    }
    let tx = db.transaction()?;
    let updated = tx.execute(
        "UPDATE files SET ready=-1 WHERE id=? AND modified=? AND size=? AND ready<>1",
        params![id, row.time, row.size],
    )?;
    if updated == 1 && !(preserve && unchanged(&row.path, row.size, row.time)) {
        tx.execute("DELETE FROM parts WHERE file=?", [id])?;
        tx.execute("DELETE FROM pending_packs WHERE file=?", [id])?;
        tx.execute("UPDATE files SET digest=NULL WHERE id=?", [id])?;
    }
    tx.commit()?;
    Ok(())
}

pub const PARTIAL: u8 = 4;

#[derive(Default)]
struct Updates {
    files: Vec<(i64, Record)>,
    folders: Vec<(i64, PathBuf)>,
}

impl Updates {
    fn include_folder(&mut self, fid: i64, path: &Path) {
        if self.folders.iter().any(|(_, dir)| path.starts_with(dir)) {
            return;
        }
        self.folders.retain(|(_, dir)| !dir.starts_with(path));
        self.folders.push((fid, path.to_owned()));
    }
}

// A watcher path is a hint, never a grant of access. Validate the entire set
// before writing any row. Renames, removals, unsafe paths and ambiguous
// batches still take the full scan path.
fn changed_files(roots: &[(i64, PathBuf)], paths: &[PathBuf]) -> Option<Updates> {
    if paths.is_empty() {
        return None;
    }
    let mut updates = Updates::default();
    for path in paths {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return None;
        }
        let (id, _) = roots
            .iter()
            .find(|(_, root)| path.starts_with(root) && path != root)?;
        if walker::safe_file(path).as_ref() != Some(path) {
            // ReadDirectoryChangesW can report a directory's timestamp long
            // after reporting its child. Never rescan unrelated folders for it.
            if walker::safe_root(path).as_ref() != Some(path) {
                return None;
            }
            updates.include_folder(*id, path);
            continue;
        }
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        updates.files.push((
            *id,
            (
                path.clone(),
                meta.len().try_into().ok()?,
                modified_ns(&meta).try_into().ok()?,
            ),
        ));
    }
    // Scan a newly created directory even when the same packet also lists
    // some of its children. Register each file only once.
    updates
        .files
        .retain(|(_, (path, _, _))| !updates.folders.iter().any(|(_, dir)| path.starts_with(dir)));
    Some(updates)
}

pub fn run(home: &Path, app: &Path, changes: &[PathBuf]) -> Result<u8> {
    let metrics = std::env::var_os("SHAYFIND_METRICS").is_some();
    let start = std::time::Instant::now();
    let mut db = shay_store::connect(home, false)?;
    let mut outcome = 0;
    // The catalog's insert/delete triggers do not cover timestamp-only
    // changes. Even when a digest stays the same a date filter can change.
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS pending_by_size ON files(size,id) WHERE ready<>1;
        CREATE TEMP TABLE offline(id INTEGER PRIMARY KEY);
        CREATE TEMP TABLE scanned(path TEXT PRIMARY KEY) WITHOUT ROWID;
        CREATE TEMP TRIGGER changed_time AFTER UPDATE OF modified ON main.files
        WHEN new.modified<>old.modified BEGIN UPDATE state SET revision=revision+1; END;",
    )?;
    let roots = roots(&db)?;
    let updates = changed_files(&roots, changes);
    let partial = updates.is_some();
    if let Some(updates) = updates {
        if metrics {
            eprintln!(
                "Update scope: {} files, {} subtrees",
                updates.files.len(),
                updates.folders.len()
            );
        }
        for (id, root) in updates.folders {
            // A folder may disappear or become inaccessible while walking.
            // Leave its missing rows intact and still apply unrelated changes.
            if let Err(err) = scan(&mut db, id, &root, true) {
                if std::env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
                    eprintln!("subtree {id}: {err:#}");
                }
                outcome |= PARTIAL;
            }
        }
        for (id, record) in updates.files {
            register(&mut db, id, &mut vec![record], false)?;
        }
    } else {
        for (id, root) in roots {
            if let Err(err) = scan(&mut db, id, &root, false) {
                if std::env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
                    eprintln!("scan {id}: {err:#}");
                }
                db.execute("INSERT INTO offline VALUES(?)", [id])?;
                outcome |= PARTIAL;
            }
        }
    }
    let scan_time = start.elapsed();
    let model = text_model(&db, home, app)?;
    let parallel = model.as_ref().is_some_and(|m| m.ends_with("mini"))
        && std::thread::available_parallelism().is_ok_and(|n| n.get() >= 3);
    let mut indexer = Indexer {
        app,
        model,
        helper: None,
        parallel,
        encoder: None,
        media: crate::media::Media::new(home, app),
    };
    let text_only = app.join("TEXT-ONLY.txt").is_file();
    // Page pending work rather than retaining every file path while the model runs.
    let (mut size, mut id) = (-1i64, 0i64);
    loop {
        let batch = {
            let mut st = db.prepare_cached(
                "SELECT id,path,size,modified,kind,ready,digest IS NOT NULL FROM files
                WHERE ready<>1 AND folder NOT IN (SELECT id FROM offline)
                AND (size,id)>(?,?) AND (NOT ? OR path IN (SELECT path FROM scanned)) ORDER BY size,id LIMIT 256",
            )?;
            st.query_map(params![size, id, partial], |r| {
                Ok((
                    Item {
                        id: r.get(0)?,
                        path: PathBuf::from(r.get::<_, String>(1)?),
                        size: r.get(2)?,
                        time: r.get(3)?,
                        indexed: r.get(6)?,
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
        const MAX_FILES: usize = 64;
        let mut queue = Vec::with_capacity(MAX_FILES);
        let mut queued_bytes = 0;
        for (row, kind, ready) in batch {
            // Limit read-ahead to 256 KiB of ordinary text. Never queue
            // multiple large documents, decoded photos or recordings.
            const READ_AHEAD: i64 = 256 * 1024;
            let small = row.size <= READ_AHEAD && names::plain(&row.path) && ready != 3;
            if !small || queue.len() == MAX_FILES || queued_bytes + row.size > READ_AHEAD {
                indexer.flush(&mut db, &mut queue, &mut outcome)?;
                queued_bytes = 0;
            }
            (size, id) = (row.size, row.id);
            let mut preserve = false;
            if !names::plain(&row.path) && (kind == "other" || text_only) {
                db.execute("UPDATE files SET ready=1 WHERE id=?", [id])?;
            } else {
                match indexer.prepare(&mut db, &row, &kind, ready, &mut preserve) {
                    Ok(Some(file)) => {
                        if small {
                            queued_bytes += row.size;
                        }
                        queue.push(file);
                    }
                    Ok(None) => (),
                    Err(err) => {
                        failed(&mut db, &row, preserve, err)?;
                        outcome |= PARTIAL;
                    }
                }
            }
            if !small {
                indexer.flush(&mut db, &mut queue, &mut outcome)?;
            }
        }
        indexer.flush(&mut db, &mut queue, &mut outcome)?;
    }
    drop(indexer);
    let indexed = start.elapsed();
    crate::neighbors::persist(&db)?;
    if metrics {
        eprintln!(
            "Index timings (ms): targeted={partial} scan={} encode_write={} graph={}",
            scan_time.as_millis(),
            (indexed - scan_time).as_millis(),
            (start.elapsed() - indexed).as_millis()
        );
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_group_member_rolls_back_only_its_changes() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE docs(id INTEGER PRIMARY KEY);")?;
        let mut group = db.transaction()?;
        for n in 1..=3 {
            let result = isolated(&mut group, |file| {
                file.execute("INSERT INTO docs VALUES(?)", [n])?;
                if n == 2 {
                    file.execute("INSERT INTO docs VALUES(?)", [n])?;
                }
                Ok(())
            })?;
            assert_eq!(result.is_err(), n == 2);
        }
        group.commit()?;
        let kept = db
            .prepare("SELECT id FROM docs ORDER BY id")?
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(kept, [1, 3]);
        Ok(())
    }
    #[test]
    fn only_an_empty_root_skips_reconciliation() -> Result<()> {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .context("test home")?;
        let temp = tempfile::Builder::new()
            .prefix("ShayFind scan ")
            .tempdir_in(home)?;
        let folder = walker::safe_root(temp.path()).context("test folder")?;
        let first = folder.join("first.dat");
        let second = folder.join("second.dat");
        std::fs::write(&first, b"one")?;
        std::fs::write(&second, b"two")?;
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE files(id INTEGER PRIMARY KEY, folder INTEGER, path TEXT UNIQUE,
                size INTEGER, modified INTEGER, name TEXT, folded TEXT, ext TEXT,
                kind TEXT, family TEXT, ready INTEGER, digest BLOB);
             CREATE TEMP TABLE scanned(path TEXT PRIMARY KEY) WITHOUT ROWID;",
        )?;
        let counts = |db: &Connection| {
            db.query_row(
                "SELECT (SELECT COUNT(*) FROM files), COUNT(*) FROM scanned",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
        };
        scan(&mut db, 1, &folder, false)?;
        assert_eq!(counts(&db)?, (2, 0));
        std::fs::remove_file(first)?;
        scan(&mut db, 1, &folder, false)?;
        assert_eq!(counts(&db)?, (1, 1));
        db.execute_batch("DELETE FROM files; DELETE FROM scanned;")?;
        scan(&mut db, 1, &folder, true)?;
        assert_eq!(counts(&db)?, (1, 1));
        Ok(())
    }

    #[test]
    fn nested_changes_are_visited_once() {
        let mut plan = Updates::default();
        let root = Path::new("ab");
        plan.include_folder(1, &root.join("nested"));
        plan.include_folder(1, Path::new("abc"));
        plan.include_folder(1, root);
        plan.include_folder(1, &root.join("another"));
        assert_eq!(
            plan.folders,
            [(1, PathBuf::from("abc")), (1, PathBuf::from("ab"))]
        );
    }

    #[test]
    fn folder_pruning_is_limited_to_missing_descendants() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE files(id INTEGER PRIMARY KEY, folder INTEGER, path TEXT UNIQUE);
                          CREATE TEMP TABLE scanned(path TEXT PRIMARY KEY) WITHOUT ROWID;",
        )?;
        let parent = Path::new("notes_%");
        let rows = [
            (1, parent.join("kept")),
            (1, parent.join("d").join("gone")),
            (1, Path::new("notes_%more").join("sibling")),
            (1, Path::new("notesXX").join("other")),
            (2, parent.join("other root")),
            (1, Path::new("NOTES_%").join("case")),
        ];
        for (i, (folder, path)) in rows.iter().enumerate() {
            db.execute(
                "INSERT INTO files VALUES(?,?,?)",
                params![i as i64, folder, path.to_str().unwrap()],
            )?;
        }
        db.execute("INSERT INTO scanned SELECT path FROM files WHERE id=0", [])?;
        prune_subtree(&db, 1, parent)?;
        let kept = db
            .prepare("SELECT id FROM files ORDER BY id")?
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(kept, [0, 2, 3, 4, 5]);
        Ok(())
    }

    #[test]
    fn stale_error_cannot_invalidate_a_finished_or_newer_file() -> Result<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE files(id INTEGER PRIMARY KEY, ready INTEGER, modified INTEGER, size INTEGER);
            INSERT INTO files VALUES (1,1,42,500),(2,0,45,500);")?;
        for id in 1..=2 {
            let row = Item {
                id,
                path: PathBuf::new(),
                size: 500,
                time: 42,
                indexed: true,
            };
            failed(&mut db, &row, false, anyhow::anyhow!("late failure"))?;
        }
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM files WHERE ready<0", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        Ok(())
    }

    #[test]
    fn parallel_schedule_preserves_quantization_groups() {
        let files =
            [0, 1, 12, 13, 24, 25].map(|n| (0..n).map(|x| x.to_string()).collect::<Vec<_>>());
        let work = jobs(files.iter().map(Vec::as_slice));
        assert_eq!(
            work.iter().map(|j| j.input.len()).collect::<Vec<_>>(),
            [1, 12, 12, 1, 12, 12, 12, 12, 1]
        );
        assert_eq!(
            work.iter().map(|j| j.input[0].as_str()).collect::<Vec<_>>(),
            ["0", "0", "0", "12", "0", "12", "0", "12", "24"]
        );
    }

    #[test]
    fn reuse_requires_identical_full_batches_and_complete_vectors() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE parts(id INTEGER PRIMARY KEY, file INTEGER, body TEXT);
           CREATE TABLE vectors(part INTEGER, space TEXT, vec BLOB);",
        )?;
        let mut parts = Vec::new();
        for id in 1..=49 {
            let body = format!("passage {id}");
            db.execute("INSERT INTO parts VALUES(?,1,?)", params![id, body])?;
            db.execute(
                "INSERT INTO vectors VALUES(?,'text',?)",
                params![id, bytes(vec![id as f32; shay_embedding::WIDTH])],
            )?;
            parts.push(crate::media::Part::text(body));
        }
        parts[5].text = "new passage".into();
        db.execute("DELETE FROM vectors WHERE part=27", [])?;
        db.execute("UPDATE vectors SET vec=x'00' WHERE part=45", [])?;
        let inputs = vec![String::new(); parts.len()];
        let mut batch = jobs(std::iter::once(inputs.as_slice()));
        reuse(&db, 1, &parts, &mut batch)?;
        assert_eq!(
            batch.iter().map(|j| j.output.is_some()).collect::<Vec<_>>(),
            [false, true, false, false, false]
        );
        let vectors = batch[1].output.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(vectors[11][0], 24.0);
        let mut shortened = jobs(std::iter::once(&inputs[..23]));
        reuse(&db, 1, &parts[..23], &mut shortened)?;
        assert!(shortened.iter().all(|j| j.output.is_none()));
        Ok(())
    }
}
