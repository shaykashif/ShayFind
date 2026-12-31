"""Paired, development-only benchmark. Python drives both published protocols."""
from collections import Counter
from contextlib import closing, contextmanager
from pathlib import Path
from statistics import median, quantiles
from tempfile import TemporaryDirectory
from time import perf_counter, sleep
import csv
import hashlib
import json
import os
import secrets
import queue
import select
import subprocess
import sys
import sysconfig
import threading
import zipfile

import psutil
from stage import ARCHIVE, BETA, MAC, PLATFORM, SOURCE, verified_beta

HERE = Path(__file__).resolve().parent
DIGEST = "7091e2f4653a63d3f39d7c64ecaf33e5b91d6a3f06fe509fef6c6fbf19604bf3"


def fixture(folder):
    if sys.version_info[:3] != (3, 12, 5) and "SHAY_DEV_STDLIB" not in os.environ:
        raise ValueError("Use CPython 3.12.5")
    lib = Path(os.environ.get("SHAY_DEV_STDLIB", sysconfig.get_path("stdlib")))
    modules = (HERE / "corpus.tsv").read_text().splitlines()
    alias = {"token": "CPythonToken", "venv/__init__": "CPythonVenv/__init__"}
    paths, manifest, queries = {}, {}, []
    for key in modules:
        rel = alias.get(key, key) + ".py"
        data = (lib / (key + ".py")).read_text(encoding="utf8").encode()
        f = folder / rel
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_bytes(data)
        paths[key] = str(f)
        manifest[rel] = hashlib.sha256(data).hexdigest()
    if hashlib.sha256(json.dumps(manifest, sort_keys=True).encode()).hexdigest() != DIGEST:
        raise ValueError("The frozen development corpus differs")
    for name, sha in {
        "modules-dev-a.tsv": "a5a3352bb619a74c44871bc910b479546fed9eb410df96db120017e5d1cd5481",
        "modules-dev-b.tsv": "eaa51e19ec75e64594fc57cff79c4e723596dd906e5ed093760908baffc1de70",
    }.items():
        path = SOURCE / "eval" / name
        if hashlib.sha256(path.read_bytes()).hexdigest() != sha:
            raise ValueError("Frozen development labels differ")
        with path.open(encoding="utf-8-sig") as stream:
            queries.extend((r["query"], paths[r["module"]]) for r in csv.DictReader(stream, delimiter="\t"))
    assert len(set(q.strip().casefold() for q, _ in queries)) == 120
    assert Counter(t for _, t in queries) == Counter({paths[k]: 2 for k in modules[:60]})
    return set(paths.values()), queries


def elapsed(start):
    return round((perf_counter() - start) * 1000, 3)


def sample(pid, stop, stats, native):
    root = psutil.Process(pid)
    while not stop.is_set():
        try:
            tree = [root, *root.children(recursive=True)]
            if native and any(p.name().casefold().startswith("python") for p in tree):
                stats["python_process_observed"] = True
            rss = sum(p.memory_info().rss for p in tree)
            stats["peak_rss_bytes"] = max(stats.get("peak_rss_bytes", 0), rss)
        except psutil.Error:
            pass
        stop.wait(.05)


@contextmanager
def service(app, native, home, key, stats):
    env = dict(os.environ, SHAYFIND_TEST_HOME=str(home), PYTHONDONTWRITEBYTECODE="1")
    env.pop("SHAYFIND_STATIC_FIXTURE", None)
    windows = os.name == "nt"
    if native:
        stats["python_process_observed"] = False
        env["PATH"] = "" if windows else "/nonexistent"
        cmd = [app / ("ShayFindService.exe" if windows else "ShayFindService")]
    else:
        interpreter = app.parent / "MacOS/ShayFindWorker" if MAC else sys.executable
        if windows:
            interpreter = app / "python/pythonw.exe"
        cmd = [interpreter, "-I", "-B", "-u", app / "search/server.py"]
    start = perf_counter()
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, cwd=app,
                          creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)) as p:
        stop = threading.Event()
        sampler = threading.Thread(target=sample, args=(p.pid, stop, stats, native), daemon=True)
        seq = 0
        if windows:
            # Windows select() only accepts sockets. Use the same bounded
            # wait on an anonymous pipe, as in the Windows preview harness.
            answers = queue.Queue()

            def read():
                for line in p.stdout:
                    answers.put(line)
                answers.put(None)

            reader = threading.Thread(target=read, daemon=True)
            reader.start()

        def call(op, **fields):
            nonlocal seq
            seq += 1
            p.stdin.write(json.dumps(dict(id=seq, op=op, **fields)).encode() + b"\n")
            p.stdin.flush()
            if windows:
                line = answers.get(timeout=90)
            else:
                if not select.select([p.stdout], [], [], 90)[0]:
                    raise TimeoutError(op)
                line = p.stdout.readline()
            if not line:
                raise RuntimeError(f"Service stopped during {op}")
            r = json.loads(line)
            if r["id"] != seq or not r["ok"] or r.get("warning"):
                raise RuntimeError((op, r.get("warning") or r.get("error")))
            return r
        try:
            if not windows:
                p.stdin.write(key)
            initial = call("status")
            stats["service_ready_ms"] = elapsed(start)
            sampler.start()
            yield call, initial
        finally:
            stop.set()
            if sampler.ident:
                sampler.join()
            p.stdin.close()
            try:
                p.wait(timeout=25)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
                raise
            finally:
                if windows:
                    reader.join(timeout=5)
                    if reader.is_alive():
                        raise RuntimeError("Child retained process pipe")
        if stats.get("python_process_observed"):
            raise RuntimeError("Python interpreter detected under native service")
        if p.returncode:
            raise RuntimeError(f"Exit {p.returncode}")


def idle(call, state):
    start = perf_counter()
    while state["busy"]:
        if perf_counter() - start > 600:
            raise TimeoutError("index")
        sleep(.05)
        state = call("status")
    return state


def activate(home, key):
    if os.name != "nt":
        from unix_local import set_session_key
        set_session_key(home, key)


def snapshot(home, key, expected, stats=None):
    import catalog
    activate(home, key)
    with closing(catalog.connect(home)) as db:
        assert {r[0] for r in db.execute("SELECT path FROM files WHERE ready=1")} == expected
        if stats is not None:
            stats["vectors"] = db.execute(
                "SELECT COUNT(*) FROM vectors WHERE space='text' AND length(vec)>0"
            ).fetchone()[0]
            if stats["vectors"] != stats["passages"]:
                raise ValueError("Incomplete text embeddings")
        digests = {}
        for name, sql in {
            "files": "SELECT id,path,name,folded,kind,ext,modified,size,digest,family,ready FROM files ORDER BY id",
            "passages": "SELECT id,file,body,start,finish,page,words FROM parts ORDER BY id",
            "vectors": "SELECT part,space,vec FROM vectors ORDER BY part,space",
        }.items():
            h = hashlib.sha256()
            for row in db.execute(sql):
                for value in row:
                    data = value if isinstance(value, bytes) else repr(value).encode()
                    h.update(len(data).to_bytes(8, "little"))
                    h.update(data)
            digests[name] = h.digest()
        graphs = [tuple(row) for row in db.execute("SELECT space,bucket,high,graph FROM graphs ORDER BY space,bucket")]
        assert graphs and not db.execute("SELECT COUNT(*) FROM cells").fetchone()[0]
    return digests, graphs


def prepare_beta(root):
    beta = root / "ShayFind"
    if os.name == "nt":
        path = ARCHIVE.with_name("ShayFind-Core-Windows-x64.zip")
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        if digest != "cd142e90aac628a6bdf8273a75c341442654282e73a16d5d0c5f6b22b1bff831":
            raise ValueError("Unexpected Windows beta")
        with zipfile.ZipFile(path) as archive:
            if archive.read("ShayFind/search/file_rank.json") != (SOURCE / "file_rank.json").read_bytes():
                raise ValueError("Frozen weights differ")
            archive.extractall(root)
        # Load the released CPython 3.12 SQLCipher extension for snapshots.
        # The outer driver owns the directory until this process exits.
        sys.path.insert(0, str(beta / "python/Lib/site-packages"))
        return beta, path.stat().st_size, digest

    with verified_beta() as archive:
        archive.extractall(root, filter="data")
    beta_size = ARCHIVE.stat().st_size
    beta_digest = BETA
    if MAC:
        # Use the published bundle's exact embedded runtime and worker.
        mac = root / "beta-mac.zip"
        subprocess.run(["curl", "-fsSL", "--retry", "3", "--proto", "=https",
                        "https://github.com/shaykashif/ShayFind/releases/download/v0.1.0-beta/ShayFind-macOS-arm64.zip",
                        "-o", str(mac)], check=True)
        beta_digest = hashlib.sha256(mac.read_bytes()).hexdigest()
        if beta_digest != "f59111f9c7b20065247c62d7483c3930fe1ba2102fce35c5183b78291c6886dd":
            raise ValueError("Unexpected macOS beta")
        beta_size = mac.stat().st_size
        subprocess.run(["ditto", "-x", "-k", mac, root], check=True)
        released = root / "ShayFind.app/Contents/Resources"
        for f in ["search/file_rank.json", "search/server.py", "models/search/mini/model_quantized.onnx",
                  "models/search/mini/tokenizer.json"]:
            if (released / f).read_bytes() != (beta / f).read_bytes():
                raise ValueError(f"Different beta asset {f}")
        beta = released
    return beta, beta_size, beta_digest


def benchmark(app, package, output, root, *, prior=None, prior_package=None, extra=None):
    if not __debug__:
        raise RuntimeError("Assertions must be enabled for benchmark checks")
    os.environ["SHAYFIND_TEST_HOME"] = str(root / "observer")
    beta, beta_size, beta_digest = prepare_beta(root)
    sys.path.insert(0, str(beta / "search"))
    import catalog
    from privacy import safe_root
    folder = root / "Examples"
    folder.mkdir()
    expected, questions = fixture(safe_root(folder))
    key = secrets.token_bytes(32)
    report = {"platform": "windows-x86_64" if os.name == "nt" else PLATFORM, "beta_sha256": beta_digest, "fixture_sha256": DIGEST,
              "queries": len(questions), "beta_archive_bytes": beta_size,
              "native_archive_bytes": package.stat().st_size, "native_sha256": hashlib.sha256(package.read_bytes()).hexdigest()}
    versions = {"beta": beta}
    if prior is not None:
        versions["prior"] = prior
        if prior_package:
            report["prior_archive_bytes"] = prior_package.stat().st_size
            report["prior_sha256"] = hashlib.sha256(prior_package.read_bytes()).hexdigest()
    versions["native"] = app
    for path in versions.values():
        resources = path.parent / "Resources" if MAC and path.name == "MacOS" else path
        for f in ("model_quantized.onnx", "tokenizer.json"):
            asset = "models/search/mini/" + f
            if (resources / asset).read_bytes() != (beta / asset).read_bytes():
                raise ValueError(f"Different text model asset {f}")
    # Alternate short startup trials to reduce first-run and order effects.
    trials = {name: [] for name in versions}
    for run in range(6):
        for name in (versions if run % 2 == 0 else reversed(versions)):
            stats = {}
            empty = root / f"empty-{run}-{name}"
            empty.mkdir(mode=0o700)
            with service(versions[name], name != "beta", empty, key, stats) as (_, state):
                assert state["files"] == 0
            trials[name].append(stats["service_ready_ms"])
    report["ready_trials_ms"] = trials
    hashes, graphs, responses, ranks = {}, {}, {}, {}
    for name, program in versions.items():
        home = root / name
        home.mkdir(mode=0o700)
        stats = report[name] = {"median_ready_ms": round(median(trials[name]), 3)}
        results, times, positions = [], [], []
        with service(program, name != "beta", home, key, stats) as (call, _):
            start = perf_counter()
            state = idle(call, call("add", path=str(folder)))
            stats.update(index_ms=elapsed(start), files=state["files"], passages=state["passages"])
            print(name, stats, flush=True)
            if (state["files"], state["passages"]) != (118, 11280):
                raise ValueError("Incomplete development index")
            for query, target in questions:
                start = perf_counter()
                rows = call("search", query=query)["results"]
                times.append(elapsed(start))
                paths = [row["path"] for row in rows]
                positions.append(paths.index(target) + 1 if target in paths else 999)
                results.append(rows)
            stats.update(first_query_ms=times[0], warm_median_ms=median(times[1:]),
                         warm_p95_ms=round(quantiles(times[1:], n=100, method="inclusive")[94], 3),
                         top1=positions.count(1), top5=sum(p <= 5 for p in positions))
        hashes[name], graphs[name] = snapshot(home, key, expected, stats)
        responses[name], ranks[name] = results, positions
        print(name, stats, flush=True)
    for control in ("beta", "prior") if prior is not None else ("beta",):
        group = report if control == "beta" else report.setdefault("vs_prior", {})
        group["identical_index"] = {k: hashes[control][k] == hashes["native"][k] for k in hashes[control]}
        old, new = responses[control], responses["native"]
        group["identical_responses"] = sum(a == b for a, b in zip(old, new, strict=True))
        ranks_before, ranks_after = ranks[control], ranks["native"]
        for n in (1, 5):
            group[f"same_ordered_top{n}"] = sum(
                [r["path"] for r in a[:n]] == [r["path"] for r in b[:n]] for a, b in zip(old, new, strict=True))
            group[f"top{n}_changes"] = dict(
                lost=sum(a <= n < b for a, b in zip(ranks_before, ranks_after, strict=True)),
                gained=sum(b <= n < a for a, b in zip(ranks_before, ranks_after, strict=True)))
    report["same_graph_replay"] = {}
    output.write_text(json.dumps(report, indent=2))
    for comparison in [report] + ([report["vs_prior"]] if prior is not None else []):
        if not all(comparison["identical_index"].values()):
            raise AssertionError(comparison["identical_index"])
    # Independent approximate-neighbor graphs may differ. Exchange only these
    # graphs between disposable databases, after both measured passes.
    donors = [("beta", "native"), ("native", "beta")]
    if prior is not None:
        donors += [("prior", "native"), ("native", "prior")]
    for name, donor in donors:
        home = root / name
        activate(home, key)
        with closing(catalog.connect(home)) as db, catalog.transaction(db):
            db.execute("DELETE FROM graphs")
            db.executemany("INSERT INTO graphs(space,bucket,high,graph) VALUES(?,?,?,?)", graphs[donor])
        with service(versions[name], name != "beta", home, key, {}) as (call, state):
            idle(call, state)
            group = report["vs_prior"] if "prior" in (name, donor) else report
            group.setdefault("same_graph_replay", {})[name] = sum(
                call("search", query=q)["results"] == original
                for (q, _), original in zip(questions, responses[donor], strict=True))
    # Two additional graph builds per engine, with the original embeddings
    # and queries held fixed. Keep every run, including the first pair.
    repeat = report["rebuilds"] = {}
    for name, other in (("beta", "native"), ("native", "beta")):
        repeat[name] = []
        for _ in range(2):
            home = root / name
            activate(home, key)
            with closing(catalog.connect(home)) as db:
                db.execute("DELETE FROM graphs")
            with service(versions[name], name != "beta", home, key, {}) as (call, state):
                idle(call, call("rescan"))
                rebuilt = [call("search", query=q)["results"] for q, _ in questions]
            with closing(catalog.connect(home)) as db:
                rows = [tuple(r) for r in db.execute("SELECT space,bucket,high,graph FROM graphs")]
                assert rows
            target = root / other
            activate(target, key)
            with closing(catalog.connect(target)) as db, catalog.transaction(db):
                db.execute("DELETE FROM graphs")
                db.executemany("INSERT INTO graphs(space,bucket,high,graph) VALUES(?,?,?,?)", rows)
            with service(versions[other], other == "native", target, key, {}) as (call, state):
                idle(call, state)
                matched = sum(call("search", query=q)["results"] == original
                              for (q, _), original in zip(questions, rebuilt, strict=True))
            hits = [[row["path"] for row in result] for result in rebuilt]
            counts = {f"top{n}": sum(t in paths[:n] for (_, t), paths in zip(questions, hits, strict=True))
                      for n in (1, 5)}
            repeat[name].append(dict(**counts, same_graph_replay=matched))
    output.write_text(json.dumps(report, indent=2) + "\n")
    if extra is not None:
        extra(versions, key, root, report)
    print(json.dumps(report, indent=2))
    output.write_text(json.dumps(report, indent=2) + "\n")
    if prior is not None:
        assert min(report["vs_prior"]["same_graph_replay"].values()) == len(questions)
        assert not any(report["vs_prior"][f"top{n}_changes"]["lost"] for n in (1, 5))
    assert min(report["same_graph_replay"].values()) == len(questions)
    assert all(r["same_graph_replay"] == len(questions) for trials in repeat.values() for r in trials)
    assert not any(report[f"top{n}_changes"]["lost"] for n in (1, 5))


if __name__ == "__main__":
    app, packages, output = (Path(p).resolve() for p in sys.argv[1:])
    (package,) = [p for p in packages.glob("ShayFind-native-*") if p.suffix in (".gz", ".zip")]
    with TemporaryDirectory(dir=Path.home(), prefix="Dev search ") as tmp:
        benchmark(app, package, output, Path(tmp).resolve())
