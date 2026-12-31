use crate::{broker, index, names, walker};
use anyhow::{Context, Result, bail, ensure};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Value, json};
use shay_store::rusqlite::Connection;
use std::{
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

pub fn send(value: Value) {
    let mut out = io::stdout().lock();
    if writeln!(out, "{value}").and_then(|_| out.flush()).is_err() {
        std::process::exit(0)
    }
}

/// Coalesce precise events without retaining unbounded lists of names.
/// Missed events and removals always require a complete reconciliation.
#[derive(Default)]
struct Changes {
    full: bool,
    paths: Vec<PathBuf>,
    #[cfg(windows)]
    created: Vec<PathBuf>,
}

impl Changes {
    fn dirty(&self) -> bool {
        self.full || !self.paths.is_empty()
    }
    fn all(&mut self) {
        self.paths.clear();
        #[cfg(windows)]
        self.created.clear();
        self.full = true;
    }
    fn record(&mut self, event: notify::Result<notify::Event>) {
        if self.full {
            return;
        }
        let Ok(event) = event else { return self.all() };
        if event.need_rescan() {
            return self.all();
        }
        use notify::event::ModifyKind;
        match event.kind {
            EventKind::Access(_) => return,
            EventKind::Create(notify::event::CreateKind::Folder) => return self.all(),
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Any)
                if !event.paths.is_empty() =>
            {
                ()
            }
            _ => return self.all(),
        }
        for path in event.paths {
            #[cfg(windows)]
            if matches!(event.kind, EventKind::Create(_)) && !self.created.contains(&path) {
                self.created.push(path.clone());
            }
            if !self.paths.contains(&path) {
                if self.paths.len() >= 64 || path.to_str().is_none() {
                    return self.all();
                }
                self.paths.push(path);
            }
        }
    }
    // Windows can send a separate FILE_ACTION_MODIFIED for a parent directory
    // well after the exact child event. Only fold it into a checked file
    // update. A new directory must still be walked even if children arrived.
    #[cfg(windows)]
    fn fold_parents(&mut self, recent: &mut Vec<(PathBuf, Instant)>, now: Instant) {
        if self.full {
            recent.clear();
            return;
        }
        recent.retain(|(_, at)| now.duration_since(*at) < Duration::from_secs(3));
        for path in &self.paths {
            if let Some(parent) = path.parent()
                && walker::safe_file(path).as_ref() == Some(path)
            {
                recent.retain(|(dir, _)| dir != parent);
                if recent.len() == 64 {
                    recent.remove(0);
                }
                recent.push((parent.to_owned(), now));
            }
        }
        self.paths.retain(|path| {
            self.created.contains(path)
                || !recent.iter().any(|(dir, _)| dir == path)
                || walker::safe_root(path).as_ref() != Some(path)
        });
    }
    fn packet(&self) -> Option<Vec<u8>> {
        if self.full || self.paths.is_empty() {
            return None;
        }
        let mut json = serde_json::to_vec(&self.paths).ok()?;
        json.push(b'\n');
        (json.len() <= 4096).then_some(json)
    }
}

struct Service {
    home: PathBuf,
    app: PathBuf,
    db: Connection,
    lane: broker::Lane,
    worker: Option<Child>,
    pending: Option<Instant>,
    next_scan: Instant,
    watcher: Option<RecommendedWatcher>,
    changes: Arc<Mutex<Changes>>,
    #[cfg(windows)]
    recent: Vec<(PathBuf, Instant)>,
    warning: &'static str,
    packs: Value,
}
impl Drop for Service {
    fn drop(&mut self) {
        self.stop()
    }
}
const PERIOD: Duration = Duration::from_secs(600);

fn discover_packs(db: &Connection, home: &Path, app: &Path) -> Result<Value> {
    let flags = crate::packs::flags(home, app);
    let photos = flags["photos"] == true;
    let recordings = flags["recordings"] == true;
    if photos || recordings {
        // Match catalog.refresh_packs: an unchanged media digest still needs
        // a decoder upgrade when the user installs an optional model.
        db.execute(
            "UPDATE files SET ready=4 WHERE ready IN (1,3)
                    AND (kind<>'video' OR ?)
                    AND id IN (SELECT file FROM pending_packs WHERE
                    (pack='photos' AND ?) OR (pack='recordings' AND ?))",
            [recordings, photos, recordings],
        )?;
    }
    if flags["languages"] == true {
        db.execute("UPDATE files SET ready=3 WHERE ready=1 AND id IN (SELECT file FROM pending_packs WHERE pack='languages')", [])?;
    }
    Ok(flags)
}

fn overlaps(a: &Path, b: &Path) -> bool {
    #[cfg(not(target_os = "linux"))]
    let a = PathBuf::from(a.to_string_lossy().to_lowercase());
    #[cfg(not(target_os = "linux"))]
    let b = PathBuf::from(b.to_string_lossy().to_lowercase());
    a.starts_with(&b) || b.starts_with(&a)
}

impl Service {
    fn stop(&mut self) {
        if let Some(mut child) = self.worker.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.pending = None;
    }
    fn watch(&mut self) -> Result<()> {
        self.watcher = None;
        #[cfg(windows)]
        self.recent.clear();
        self.changes = Arc::default();
        self.warning = "";
        let roots = index::roots(&self.db)?;
        if roots.is_empty() {
            return Ok(());
        }
        self.pending = Some(Instant::now());
        let changes = self.changes.clone();
        changes.lock().unwrap().all();
        let mut watcher = RecommendedWatcher::new(
            move |event| changes.lock().unwrap().record(event),
            notify::Config::default().with_follow_symlinks(false),
        )?;
        for (_, root) in roots {
            if walker::safe_root(&root).is_none()
                || watcher.watch(&root, RecursiveMode::Recursive).is_err()
            {
                self.warning = "Live updates unavailable for a folder. Use Rescan.";
            }
        }
        self.watcher = Some(watcher);
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        let changes = std::mem::take(&mut *self.changes.lock().unwrap());
        #[cfg(windows)]
        let changes = {
            let mut batch = changes;
            batch.fold_parents(&mut self.recent, Instant::now());
            if !batch.dirty() {
                return Ok(());
            }
            batch
        };
        let packet = changes.packet();
        self.worker = Some(
            crate::background(std::env::current_exe()?)
                .arg(if packet.is_some() {
                    "--updates"
                } else {
                    "--index"
                })
                .env("SHAYFIND_TEST_HOME", &self.home)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?,
        );
        #[cfg(unix)]
        shay_store::send_key(
            &self.home,
            self.worker
                .as_mut()
                .unwrap()
                .stdin
                .as_mut()
                .context("index pipe")?,
        )?;
        if let Some(bytes) = packet {
            // File names stay off the command line and out of the environment.
            self.worker
                .as_mut()
                .unwrap()
                .stdin
                .as_mut()
                .context("index pipe")?
                .write_all(&bytes)?;
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<()> {
        let now = Instant::now();
        if self.changes.lock().unwrap().dirty() && self.pending.is_none() {
            self.pending = Some(now + Duration::from_millis(250));
        }
        if now >= self.next_scan {
            self.next_scan = now + PERIOD;
            if !index::roots(&self.db)?.is_empty() {
                self.changes.lock().unwrap().all();
                self.pending = Some(now)
            }
        }
        if let Some(proc) = &mut self.worker {
            let Some(status) = proc.try_wait()? else {
                return Ok(());
            };
            self.worker = None;
            if !status.success() {
                if std::env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
                    eprintln!("index worker exited with {status}");
                }
                self.warning = if status.code() == Some(i32::from(index::PARTIAL)) {
                    "Some files or folders were unavailable. Check access and rescan."
                } else {
                    "Some files were not indexed. Check the models and folders, then rescan."
                };
            }
        }
        if self.worker.is_none() && self.pending.is_some_and(|due| now >= due) {
            self.pending = None;
            if let Err(e) = self.start() {
                self.stop();
                self.changes.lock().unwrap().all();
                self.pending = Some(now + Duration::from_secs(5));
                return Err(e);
            }
        }
        Ok(())
    }

    fn status(&self) -> Result<Value> {
        let folders: Vec<_> = index::roots(&self.db)?
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        let (files, passages, revision): (i64, i64, i64) =
            self.db
                .query_row("SELECT files,passages,revision FROM state", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
        let busy =
            self.worker.is_some() || self.pending.is_some() || self.changes.lock().unwrap().dirty();
        let model: String = self
            .db
            .query_row("SELECT model FROM state", [], |r| r.get(0))?;
        let warning = if model == "multi" && self.packs["languages"] != true {
            "Install Languages to resume multilingual search, or select English."
        } else {
            self.warning
        };
        let mut state = json!({"model":model,"files":files,"passages":passages,"revision":revision,
            "folders":folders,"busy":busy,"warning":warning,
            "activity": if busy {"Indexing…"} else {""}});
        if let Some(flags) = self.packs.as_object() {
            state.as_object_mut().unwrap().extend(flags.clone())
        }
        Ok(state)
    }

    fn act(&mut self, req: &Value) -> Result<Value> {
        let op = req["op"].as_str().context("missing command")?;
        match op {
            "status" => {}
            "names" => {
                let start = Instant::now();
                let results = names::search(&self.db, req["query"].as_str().unwrap_or(""), 5)?;
                return Ok(json!({"results":results,"ms":start.elapsed().as_secs_f64()*1000.}));
            }
            "add" | "remove" => {
                let p = Path::new(req["path"].as_str().context("missing folder")?);
                if op == "add" {
                    let folder = walker::safe_root(p).context("unsafe folder")?;
                    ensure!(!overlaps(&folder, &self.home), "overlapping profile");
                    for (_, other) in index::roots(&self.db)? {
                        ensure!(!overlaps(&folder, &other), "overlapping folder");
                    }
                    self.db.execute(
                        "INSERT INTO folders(path) VALUES(?)",
                        [folder.to_str().context("invalid path")?],
                    )?;
                } else {
                    self.stop();
                    self.lane.send(json!({"op":"idle"}))?;
                    self.db.execute(
                        "DELETE FROM folders WHERE path=?",
                        [p.to_str().context("invalid path")?],
                    )?;
                }
                self.db
                    .execute("UPDATE state SET revision=revision+1", [])?;
                self.watch()?;
            }
            "rescan" => self.watch()?,
            "clear_learning" => {
                let tx = self.db.transaction()?;
                tx.execute_batch("DELETE FROM feedback; UPDATE state SET revision=revision+1;")?;
                tx.commit()?;
            }
            "language" => {
                let model = req["query"].as_str().context("expected model")?;
                ensure!(
                    model == "mini"
                        || (model == "multi"
                            && crate::packs::location(&self.home, &self.app, "languages")
                                .is_some()),
                    "missing model"
                );
                let old: String = self
                    .db
                    .query_row("SELECT model FROM state", [], |r| r.get(0))?;
                if old != model {
                    self.stop();
                    self.lane.send(json!({"op":"idle"}))?;
                    let tx = self.db.transaction()?;
                    tx.execute_batch(
                        "DELETE FROM pending_packs WHERE pack='languages';
                        DELETE FROM vectors WHERE space='text';
                        UPDATE files SET ready=3 WHERE ready=1 AND EXISTS
                         (SELECT 1 FROM parts WHERE file=files.id AND body<>'');",
                    )?;
                    tx.execute("UPDATE state SET model=?,revision=revision+1", [model])?;
                    tx.commit()?;
                    self.watch()?;
                }
            }
            "reload_packs" => {
                self.stop();
                self.lane.send(json!({"op":"idle"}))?;
                self.packs = discover_packs(&self.db, &self.home, &self.app)?;
                self.watch()?;
            }
            "open" | "reveal" => {
                crate::files::action(&mut self.db, req)?;
                return Ok(json!({}));
            }
            _ => bail!("unsupported command"),
        }
        self.status()
    }
}

pub fn serve(home: PathBuf, app: PathBuf) -> Result<()> {
    let _lease = shay_store::claim_profile(&home)?;
    let db = shay_store::connect(&home, true)?;
    let lane = broker::reader(app.clone(), home.clone());
    let packs = discover_packs(&db, &home, &app)?;
    let mut service = Service {
        db,
        lane,
        home,
        app,
        worker: None,
        pending: None,
        watcher: None,
        next_scan: Instant::now() + PERIOD,
        changes: Arc::default(),
        #[cfg(windows)]
        recent: Vec::new(),
        warning: "",
        packs,
    };
    service.watch()?;
    let (tx, rx) = mpsc::sync_channel(128);
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let Ok(req) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if tx.send(req).is_err() {
                break;
            }
        }
    });
    loop {
        if let Err(err) = service.tick() {
            service.warning = "Could not start or finish indexing. Check the runtime and rescan.";
            if std::env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
                eprintln!("{err:#}");
            }
        }
        let delay = if service.worker.is_some() { 20 } else { 100 };
        let req = match rx.recv_timeout(Duration::from_millis(delay)) {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => return Ok(()),
            Ok(request) => request,
        };
        let op = req["op"].as_str().unwrap_or_default();
        if matches!(
            op,
            "idle" | "search" | "answer" | "quote" | "suggest" | "related" | "example"
        ) {
            service.lane.send(req)?;
            continue;
        }
        let mut response = match service.act(&req) {
            Ok(mut v) => {
                v["ok"] = json!(true);
                v
            }
            Err(err) => {
                if std::env::var_os("SHAYFIND_NATIVE_DEBUG").is_some() {
                    eprintln!("{err:#}");
                }
                let msg = match op {
                    "language" => {
                        "Install Languages in Models before switching to multilingual search."
                    }
                    "add" => {
                        "Choose a separate, local folder outside protected locations and the app profile."
                    }
                    _ => "Could not complete this action. Check the local files and models.",
                };
                json!({"ok":false,"error":msg})
            }
        };
        response["id"] = req["id"].clone();
        send(response);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn parent_timestamps_are_folded_but_never_directory_creates() -> Result<()> {
        use notify::event::{CreateKind, ModifyKind};
        let temp = tempfile::Builder::new()
            .prefix("ShayFind watcher ")
            .tempdir_in(std::env::var_os("USERPROFILE").unwrap())?;
        let folder = walker::safe_root(temp.path()).context("test folder")?;
        let file = folder.join("draft.txt");
        std::fs::write(&file, b"notes")?;
        let modify = |p: &Path| {
            Ok(notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(p.to_owned()))
        };
        let mut recent = Vec::new();
        let now = Instant::now();
        let mut batch = Changes::default();
        batch.record(modify(&folder));
        batch.record(modify(&file));
        batch.fold_parents(&mut recent, now);
        assert_eq!(batch.paths, [file]);

        let mut delayed = Changes::default();
        delayed.record(modify(&folder));
        delayed.fold_parents(&mut recent, now + Duration::from_millis(400));
        assert!(!delayed.dirty());
        delayed.record(modify(&folder));
        delayed.record(Ok(
            notify::Event::new(EventKind::Create(CreateKind::Any)).add_path(folder.clone())
        ));
        delayed.fold_parents(&mut recent, now + Duration::from_secs(1));
        assert_eq!(delayed.paths, [folder.clone()]);

        let mut later = Changes::default();
        later.record(modify(&folder));
        later.fold_parents(&mut recent, now + Duration::from_secs(4));
        assert_eq!(later.paths, [folder]);
        assert!(recent.is_empty());
        Ok(())
    }
    #[test]
    fn watcher_coalesces_names_and_escalates_uncertain_events() {
        let mut updates = Changes::default();
        let event = notify::Event::new(EventKind::Create(notify::event::CreateKind::File))
            .add_path(PathBuf::from("notes.md"));
        updates.record(Ok(event.clone()));
        updates.record(Ok(event));
        assert_eq!(updates.paths.len(), 1);
        assert!(updates.packet().is_some());
        updates.record(Ok(notify::Event::new(EventKind::Remove(
            notify::event::RemoveKind::Any,
        ))));
        assert!(updates.full && updates.packet().is_none());
        let mut many = Changes::default();
        for i in 0..65 {
            many.record(Ok(notify::Event::new(EventKind::Create(
                notify::event::CreateKind::Any,
            ))
            .add_path(PathBuf::from(format!("notes{i}")))));
        }
        assert!(many.full && many.paths.is_empty());
    }
}
