"""Private UTF-8 pipes only. No HTTP listener, remote inference or background startup task."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))


def prevent_network(event, _args):
    # Runtime only. Model setup is a separate, explicitly invoked program.
    if event in {
        "socket.connect",
        "socket.getaddrinfo",
        "socket.gethostbyname",
        "socket.gethostbyaddr",
        "socket.sendto",
        "socket.sendmsg",
        "socket.bind",
    }:
        raise PermissionError("ShayFind runs offline.")


if __name__ == "__main__":
    sys.addaudithook(prevent_network)

import base64
import json
import os
import queue
import subprocess
import threading
import time
from concurrent.futures import ThreadPoolExecutor

from assistant_local import choose, suggest
import packs
from catalog import HOME, add, connect, remove, roots, switch_model, transaction
from engine import Search, identity
from privacy import allow, open_file
from semantic import persist_graphs

HOME = Path(os.environ.get("SHAYFIND_TEST_HOME", HOME))
STATIC = "SHAYFIND_TEST_HOME" in os.environ and os.environ.get("SHAYFIND_STATIC_FIXTURE") == "1"
WRITE = threading.Lock()


def send(data):
    with WRITE:
        sys.stdout.write(json.dumps(data, ensure_ascii=True, allow_nan=False) + "\n")
        sys.stdout.flush()


def pass_key(child):
    if os.name != "nt":
        from unix_local import session_key
        child.stdin.write(session_key(HOME))
        child.stdin.flush()


def worker(mode):
    # Progress goes through a private pipe. Unrecognized library output is ignored.
    from ingest import Indexer, register, walk

    db = connect(HOME)

    # End a worker even if its owning service disappears during a long decode.
    def parent_watch():
        if not os.read(sys.stdin.fileno(), 1):
            os._exit(0)

    threading.Thread(target=parent_watch, daemon=True).start()
    try:
        if mode == "repair":
            send({"activity": "Saving search index"})
            persist_graphs(db)
        elif mode == "scan":
            for folder, path in roots(db).items():
                send({"activity": "Reading filenames"})
                register(
                    db, folder, walk(path), lambda count: send({"activity": f"Found {count:,} files"})
                )
        else:
            indexer = Indexer(db, db.execute("SELECT model FROM state").fetchone()[0])
            category = "kind " + ("IN" if mode == "media" else "NOT IN") + " ('video','audio','image')"
            ids = [
                r[0]
                for r in db.execute(f"""SELECT id FROM files WHERE ready<>1 AND {category}
                        ORDER BY ready DESC, kind IN ('video','audio'),size,id""")
            ]
            for i, fid in enumerate(ids):
                if i % 10 == 0 or mode == "media":
                    send({"activity": f"Reading {mode} · {i + 1:,} of {len(ids):,}"})
                row = db.execute("SELECT * FROM files WHERE id=? AND ready<>1", (fid,)).fetchone()
                if not row:
                    continue
                try:
                    indexer.index(row)
                except Exception:
                    indexer.failed(row)
    finally:
        db.close()


class Background:
    """Independent processes so speech can run while the next text update is indexed."""

    def __init__(self, db):
        self.db = db
        self.changes = queue.SimpleQueue()
        self.pool = ThreadPoolExecutor(max_workers=1)
        self.update = None
        self.observer = None
        self.children = {}
        self.progress = {}
        self.warning = ""
        self.deadline = 0
        self.pending = set()
        self.next_check = time.monotonic() + 600
        self.watch()

    def watch(self):
        if STATIC:
            return
        from watchdog.events import FileSystemEventHandler
        from watchdog.observers import Observer

        if self.observer:
            self.observer.stop()
            self.observer.join(2)
            self.observer = None
        folders = roots(self.db)
        if not folders:
            return
        event = self.changes

        class Handler(FileSystemEventHandler):
            def on_any_event(self, e):
                if e.is_directory:
                    if e.event_type in {"created", "deleted", "moved"}:
                        event.put(None)
                elif e.event_type in {"created", "deleted", "moved", "modified", "closed"}:
                    event.put(Path(e.src_path))
                    if e.dest_path:
                        event.put(Path(e.dest_path))

        observer = Observer()
        for p in folders.values():
            if allow(p) and p.is_dir():
                observer.schedule(Handler(), str(p), recursive=True)
        try:
            observer.start()
            self.observer = observer
        except OSError:
            observer.stop()
            self.warning = "Live updates unavailable for a folder. Use Rescan."
        self.request()

    def request(self):
        self.pending.add("scan")

    @staticmethod
    def incremental(paths):
        from ingest import changed

        db = connect(HOME)
        try:
            changed(db, paths)
        finally:
            db.close()

    def tick(self):
        now = time.monotonic()
        if self.update and self.update.done():
            if self.update.exception():
                self.request()
            else:
                self.pending.update(("documents", "media", "repair"))
            self.update = None
        if not self.changes.empty() and not self.deadline:
            self.deadline = now + 0.25
        if self.deadline and now >= self.deadline and not self.update:
            paths = set()
            while not self.changes.empty():
                paths.add(self.changes.get())
            if None in paths or len(paths) > 250:
                self.request()
            elif paths:
                self.update = self.pool.submit(self.incremental, paths)
            self.deadline = 0
        if now >= self.next_check:
            self.next_check = now + 600
            if not STATIC and roots(self.db):
                self.request()
        for mode, p in list(self.children.items()):
            if p.poll() is None:
                continue
            p.stdin.close()
            del self.children[mode]
            self.progress.pop(mode, None)
            if p.returncode:
                self.warning = "Indexing stopped unexpectedly. Try Rescan."
            elif mode == "scan":
                self.pending.update(("documents", "media", "repair"))
            elif mode in ("documents", "media"):
                self.pending.add("repair")
        for mode in ("scan", "documents", "media", "repair"):
            if mode not in self.pending or mode in self.children:
                continue
            if mode != "scan" and "scan" in self.children:
                continue
            self.pending.remove(mode)
            if mode == "repair":
                # A deletion or an older, already indexed library can require
                # graph maintenance even with no files waiting for extraction.
                if not self.db.execute("SELECT 1 FROM vectors LIMIT 1").fetchone():
                    continue
            elif mode != "scan":
                op = "IN" if mode == "media" else "NOT IN"
                if not self.db.execute(f"""SELECT 1 FROM files WHERE ready<>1 AND kind {op}
                                       ('image','video','audio') LIMIT 1""").fetchone():
                    continue
            p = subprocess.Popen(
                [sys.executable, "-I", "-B", "-u", str(Path(__file__).resolve()), "--worker", mode],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
            pass_key(p)
            self.children[mode] = p
            self.progress[mode] = "Checking for changes"
            threading.Thread(target=self.read, args=(p, mode), daemon=True).start()

    def read(self, p, mode):
        with p.stdout:
            for line in p.stdout:
                if self.children.get(mode) is p:
                    try:
                        self.progress[mode] = json.loads(line)["activity"]
                    except (ValueError, KeyError, UnicodeError):
                        pass

    def stop(self):
        if self.observer:
            self.observer.stop()
            self.observer.join(2)
            self.observer = None
        for child in self.children.values():
            if child.poll() is None:
                child.stdin.close()
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.terminate()
                child.wait()
        self.children.clear()
        self.pending.clear()
        self.progress.clear()
        if self.update:
            self.update.exception()
            self.update = None
        while not self.changes.empty():
            self.changes.get()
        self.deadline = 0

    def status(self):
        state = self.db.execute("SELECT * FROM state").fetchone()
        warning = self.warning
        if self.db.execute("SELECT 1 FROM files WHERE ready=-1 LIMIT 1").fetchone():
            warning = "Some files were only partially indexed. Use Rescan to retry."
        if state["model"] == "multi" and not packs.has_pack("languages"):
            warning = "Install Languages in Models to resume multilingual search, or choose English in Folders."
        return dict(
            folders=list(map(str, roots(self.db).values())),
            files=state["files"],
            model=state["model"],
            assistant=packs.has_pack("assistant"),
            photos=packs.has_pack("photos"),
            recordings=packs.has_pack("recordings"),
            languages=packs.has_pack("languages"),
            passages=state["passages"],
            revision=state["revision"],
            busy=bool(self.children or self.pending or self.deadline or self.update),
            activity=next(iter(self.progress.values()), ""),
            warning=warning,
        )


def action(db, bg, req):
    op = req["op"]
    if op == "add":
        add(db, req["path"])
        bg.watch()
    elif op == "remove":
        bg.stop()
        try:
            remove(db, req["path"])
        finally:
            bg.watch()
    elif op == "reload_packs":
        from catalog import refresh_packs

        bg.stop()
        try:
            packs.reload_installed()
            refresh_packs(db)
            bg.warning = ""
        finally:
            bg.watch()
    elif op == "language":
        model = req["query"]
        if model == "multi" and not packs.has_pack("languages"):
            raise ValueError("Install Languages from Models first.")
        if model not in ("mini", "multi") or not all(
            (packs.model_dir(model) / name).is_file() for name in ("model_quantized.onnx", "tokenizer.json")
        ):
            raise ValueError("This text model is unavailable. Run the local model setup.")
        bg.stop()
        try:
            switch_model(db, model)
        finally:
            bg.watch()
    elif op == "rescan":
        bg.warning = ""
        bg.watch()
    elif op == "clear_learning":
        with transaction(db):
            db.execute("DELETE FROM feedback")
            db.execute("UPDATE state SET revision=revision+1")
    elif op in ("open", "reveal"):
        row = db.execute("SELECT path FROM files WHERE id=?", (req["file"],)).fetchone()
        if not row:
            raise ValueError("This file is no longer in your library.")
        open_file(Path(row[0]), req.get("start"), op == "reveal")
        query = req.get("query")
        if query and op == "open":
            with transaction(db):
                db.execute(
                    """INSERT INTO feedback VALUES(?,?,1)
                    ON CONFLICT(query,file) DO UPDATE SET votes=min(8,votes+1)""",
                    (identity(query), req["file"]),
                )
                db.execute("UPDATE state SET revision=revision+1")
        return {}
    elif op != "status":
        raise ValueError("Unknown command.")
    return bg.status()


def reply(req, fn):
    try:
        send(dict(id=req["id"], ok=True, **fn()))
    except Exception as exc:
        message = (
            str(exc)
            if isinstance(exc, ValueError)
            else "Could not complete this action. Check local files and model setup."
        )
        send(dict(id=req.get("id"), ok=False, error=message))


def previews(db, results):
    """Fetch pixels for visible rows only, with the closest scene to a speech hit."""
    output = []
    for r in results:
        if r["kind"] in ("image", "video"):
            row = db.execute(
                """SELECT jpeg FROM parts p JOIN previews t ON p.id=t.part
                       WHERE p.file=? ORDER BY abs(coalesce(p.start,0)-?) LIMIT 1""",
                (r["file"], r.get("start") or 0),
            ).fetchone()
            if row:
                r = dict(r, thumbnail=base64.b64encode(row[0]).decode("ascii"))
        output.append(r)
    return output


class Lane:
    def __init__(self, names, *, reader_process=False):
        self.queue = queue.Queue()
        self.names = names
        self.latest = None
        target = self.run_reader if reader_process else self.run
        self.thread = threading.Thread(target=target, daemon=True)
        self.thread.start()

    def run_reader(self):
        try:
            self.run()
        except Exception:
            # The main thread is still waiting for the next command on stdin.
            # Close this process's pipes immediately so the host can restart it.
            os._exit(1)

    def submit(self, req):
        self.latest = req["id"] if req else None
        self.queue.put(req)

    def run(self):
        db = None
        engine = None
        try:
            while True:
                try:
                    req = self.queue.get(timeout=90 if engine is not None else None)
                except queue.Empty:
                    req = "reset"
                if req is None:
                    return
                if req == "reset":
                    engine = None
                    if db is not None:
                        db.close()
                        db = None
                    continue
                try:
                    if db is None:
                        db = connect(HOME)
                    model = db.execute("SELECT model FROM state").fetchone()[0]
                    if engine is None or engine.model != model:
                        engine = Search(db, model=model)
                except Exception:
                    if not self.names:
                        raise
                    # The filename lane lives in the host. Retry with a fresh
                    # connection on the next request instead of losing the lane.
                    if db is not None:
                        db.close()
                    db = engine = None
                    send(dict(id=req["id"], ok=False, error="Could not read the search library."))
                    continue

                def execute():
                    if self.latest != req["id"]:
                        return {"results": [], "ms": 0}
                    start = time.perf_counter()
                    suggestion = None
                    fallback = False
                    if req["op"] == "suggest":
                        row = db.execute(
                            """SELECT f.path, p.body FROM files f LEFT JOIN parts p
                             ON f.id=p.file AND p.body<>'' WHERE f.id=? ORDER BY p.id LIMIT 1""",
                            (req["file"],),
                        ).fetchone()
                        if not row:
                            raise ValueError("This file is no longer indexed.")
                        path = Path(row["path"])
                        suggestion = suggest(row["body"] or path.stem, path.suffix)
                        results = []
                    elif req["op"] == "quote":
                        sources = engine.search(req["query"], answer=True)
                        results = choose(req["query"], sources)
                        fallback = bool(results and results == sources)
                    elif req["op"] == "related":
                        results, suggestion = engine.related(req["file"])
                    elif req["op"] == "example":
                        if not packs.has_pack("photos"):
                            raise ValueError("Install Photos from Models first.")
                        results = engine.example(Path(req["path"]))
                    else:
                        results = engine.search(
                            req["query"],
                            names=self.names,
                            answer=req["op"] == "answer",
                            limit=5 if self.names else 20,
                        )
                    if not self.names:
                        results = previews(db, results)
                    if self.latest != req["id"]:
                        return dict(results=[], ms=0)
                    return dict(
                        results=results,
                        suggestion=suggestion,
                        fallback=fallback,
                        ms=(time.perf_counter() - start) * 1000,
                    )

                reply(req, execute)
        finally:
            if db is not None:
                db.close()


class ModelLane:
    """Keep native inference libraries in a process that can be released on hide."""

    REQUEST_TIMEOUT = 35  # Includes cold model startup and the optional 18s assistant.

    def __init__(self):
        self.latest = None
        self.queue = queue.Queue()
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def submit(self, req):
        self.latest = req["id"] if req else None
        self.queue.put(req)

    @staticmethod
    def start_reader():
        child = subprocess.Popen(
            [sys.executable, "-I", "-B", "-u", str(Path(__file__).resolve()), "--reader"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )

        pass_key(child)
        return child

    @staticmethod
    def close_reader(child):
        if child is None:
            return

        def close_pipes():
            # A blocked buffered write owns stdin's lock. Keep the controller
            # free to terminate the child even if closing the stream stalls.
            for pipe in (child.stdin, child.stdout):
                try:
                    pipe.close()
                except OSError:
                    pass

        closer = threading.Thread(target=close_pipes, daemon=True)
        closer.start()
        try:
            child.wait(timeout=2)
        except subprocess.TimeoutExpired:
            try:
                child.kill()
                child.wait(timeout=2)
            except (OSError, subprocess.TimeoutExpired):
                pass
        closer.join(timeout=0.2)

    def request(self, child, req):
        # Neither a blocked native call nor a half-closed pipe may keep the
        # controller from processing a reset or shutdown. Never reuse a timed
        # out child's pipes, even if its answer arrives just after the deadline.
        done = queue.SimpleQueue()

        def exchange():
            try:
                child.stdin.write(json.dumps(req).encode("ascii") + b"\n")
                child.stdin.flush()
                done.put(child.stdout.readline())
            except (OSError, ValueError):
                done.put(b"")

        threading.Thread(target=exchange, daemon=True).start()
        deadline = time.monotonic() + self.REQUEST_TIMEOUT
        while self.latest is not None:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            try:
                response = json.loads(done.get(timeout=min(0.1, remaining)))
            except queue.Empty:
                continue
            if not isinstance(response, dict) or response.get("id") != req["id"]:
                raise ValueError("Unexpected reader response")
            return response
        raise TimeoutError("Search worker unavailable")

    def run(self):
        child = None
        while True:
            try:
                req = self.queue.get(timeout=90 if child else None)
            except queue.Empty:
                req = "reset"
            if req in (None, "reset") or isinstance(req, threading.Event):
                self.close_reader(child)
                child = None
                if req is None:
                    return
                if isinstance(req, threading.Event):
                    req.set()
                continue
            if req["id"] != self.latest:
                send(dict(id=req["id"], ok=True, results=[], ms=0))
                continue
            try:
                if child is None or child.poll() is not None:
                    self.close_reader(child)
                    child = self.start_reader()
                response = self.request(child, req)
            except (OSError, ValueError):
                self.close_reader(child)
                child = None
                response = dict(
                    id=req["id"], ok=False, error="Search worker unavailable. Try the search again."
                )
            if self.latest != req["id"]:
                response = dict(id=req["id"], ok=True, results=[], ms=0)
            send(response)


def serve():
    db = connect(HOME, initialize=True)
    bg = Background(db)
    fast, full, helper = Lane(True), ModelLane(), ModelLane()
    inbox = queue.Queue()

    def listen():
        try:
            for line in sys.stdin.buffer:
                try:
                    inbox.put(json.loads(line))
                except ValueError:
                    continue
        finally:
            inbox.put(None)

    threading.Thread(target=listen, daemon=True).start()
    try:
        while True:
            bg.tick()
            try:
                req = inbox.get(timeout=0.12)
            except queue.Empty:
                continue
            if req is None:
                return
            if req["op"] == "idle":
                fast.latest = None
                fast.queue.put("reset")
                signals = []
                for lane in (full, helper):
                    lane.latest = None
                    ready = threading.Event()
                    signals.append(ready)
                    lane.queue.put(ready)

                def finish_idle(rid, signals):
                    for ready in signals:
                        ready.wait(timeout=20)
                    send(dict(id=rid, ok=True))

                threading.Thread(target=finish_idle, args=(req["id"], signals), daemon=True).start()
            elif req["op"] == "names":
                fast.submit(req)
            elif req["op"] in ("quote", "suggest"):
                helper.submit(req)
            elif req["op"] in ("search", "related", "example", "answer"):
                full.submit(req)
            else:
                if req["op"] in ("remove", "language", "reload_packs"):
                    for lane in (fast, full, helper):
                        lane.latest = None
                        lane.queue.put("reset")
                reply(req, lambda: action(db, bg, req))
    finally:
        bg.stop()
        bg.pool.shutdown()
        for lane in (fast, full, helper):
            lane.submit(None)
            lane.thread.join(1)
        db.close()


if __name__ == "__main__":
    if os.name != "nt":
        from unix_local import set_session_key
        set_session_key(HOME, sys.stdin.buffer.read(32))
    if sys.argv[1:2] == ["--worker"]:
        worker(sys.argv[2])
    elif sys.argv[1:2] == ["--reader"]:
        lane = Lane(False, reader_process=True)
        for line in sys.stdin.buffer:
            lane.submit(json.loads(line))
        lane.submit(None)
        lane.thread.join(1)
    else:
        serve()
