"""Compare warm filename lookups in the published Rust service and the OS index.

Use CPython 3.12.5. Windows requires pywin32 312. On macOS compile spotlight.m
and supply --spotlight. Only the disposable 500-file fixture is searched.
"""
import argparse
from contextlib import contextmanager, ExitStack
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import random
import secrets
import statistics
import subprocess
import sys
import tempfile
import time
import zipfile

MAC = sys.platform == "darwin"
DIGEST = ("c5911853c81c8aa9c1887ebc862ceddff9c8d4e5861d549d572b0a31659973f4" if MAC
          else "f9a745b07cc380ce7743674eb9b6bf0353dd4fa4c884044bd7f627570542d7cd")
SEED, COUNT, WARMUP, SAMPLES, REPEATS = 317, 500, 20, 200, 3


def filename(i):
    return f"quartz{i:04d} minutes.txt"


def extract(archive, work):
    with archive.open("rb") as src:
        if hashlib.file_digest(src, "sha256").hexdigest() != DIGEST:
            raise ValueError("Expected the published v0.2.0-beta archive for this OS")
    if MAC:
        subprocess.run(["/usr/bin/ditto", "-x", "-k", archive, work], check=True)
        return work / "ShayFind.app/Contents/MacOS"
    with zipfile.ZipFile(archive) as z:
        z.extractall(work)
    return work / "ShayFind"


@contextmanager
def worker(command, **kwargs):
    # One process per provider, one request at a time, including transport.
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0), **kwargs) as p:
        try:
            yield p
        finally:
            p.stdin.close()
            try:
                p.wait(timeout=20)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
                raise
        if p.returncode:
            raise RuntimeError(f"Lookup worker exited with {p.returncode}")


@contextmanager
def rust(app, profile, root):
    profile.mkdir(mode=0o700)
    exe = app / ("ShayFindService" if MAC else "ShayFindService.exe")
    env = dict(os.environ, SHAYFIND_TEST_HOME=str(profile), PATH="/nonexistent" if MAC else "")
    env.pop("SHAYFIND_STATIC_FIXTURE", None)
    with worker([exe], cwd=app, env=env) as p:
        if MAC:
            p.stdin.write(secrets.token_bytes(32))
        seq = 0

        def request(op, **args):
            nonlocal seq
            seq += 1
            p.stdin.write(json.dumps(dict(id=seq, op=op, **args)).encode() + b"\n")
            p.stdin.flush()
            line = p.stdout.readline()
            if not line:
                raise RuntimeError(f"ShayFind stopped during {op}")
            response = json.loads(line)
            if response["id"] != seq or not response["ok"] or response.get("warning"):
                raise RuntimeError(f"Service failed during {op}")
            return response

        def lookup(prefix):
            return [Path(row["path"]).name for row in request("names", query=prefix)["results"]]

        if request("status")["files"]:
            raise RuntimeError("Expected an empty test profile")
        info = request("add", path=str(root))
        deadline = time.monotonic() + 300
        while info["busy"] and time.monotonic() < deadline:
            time.sleep(.1)
            info = request("status")
        if info["busy"] or (info["files"], info["passages"]) != (COUNT, COUNT):
            raise RuntimeError("Incomplete Rust index")
        yield lookup
        if request("status")["busy"]:
            raise RuntimeError("Unexpected indexing during the benchmark")


@contextmanager
def windows(root, expected, shayfind):
    import win32com.client
    if "'" in str(root):
        raise ValueError("Use an indexed directory without apostrophes")
    c = win32com.client.Dispatch("ADODB.Connection")
    c.Open("Provider=Search.CollatorDSO;Extended Properties='Application=Windows';")
    try:
        scope = f"FROM SYSTEMINDEX WHERE SCOPE='file:{root.as_posix()}'"

        def read(sql):
            rows = c.Execute(sql)[0]
            try:
                result = []
                while not rows.EOF:
                    result.append(rows.Fields.Item(0).Value)
                    rows.MoveNext()
                return result
            finally:
                rows.Close()

        def indexed(prefix):
            return read(f"""SELECT TOP 5 System.FileName {scope} AND CONTAINS(System.FileName, '"{prefix}*"')""")

        def wildcard(prefix):
            return read(f"SELECT TOP 5 System.FileName {scope} AND System.FileName LIKE '{prefix}%'")

        wait_for_index(lambda: read(f"SELECT System.FileName {scope}"), expected)
        yield {"contains": indexed, "shayfind": shayfind, "like": wildcard}
    finally:
        c.Close()


@contextmanager
def spotlight(helper, root, expected, shayfind):
    # Never launch mdfind in the timed loop. Use it only to verify coverage.
    def indexed_names():
        raw = subprocess.check_output(["/usr/bin/mdfind", "-0", "-onlyin", root,
                                       'kMDItemFSName == "quartz*"cd'], timeout=30)
        return [Path(os.fsdecode(x)).name for x in raw.split(b"\0") if x]

    subprocess.run(["/usr/bin/mdimport", "-i", root], timeout=60, check=False)
    wait_for_index(indexed_names, expected)
    with worker([helper, root]) as p:
        def lookup(prefix):
            p.stdin.write(prefix.encode("ascii") + b"\n")
            p.stdin.flush()
            return json.loads(p.stdout.readline())
        yield {"spotlight": lookup, "shayfind": shayfind}


def wait_for_index(read, expected):
    deadline = time.monotonic() + 240
    last = None
    while True:
        names = read()
        if len(names) == COUNT and set(names) == expected:
            return
        if len(names) != last:
            last = len(names)
            print(f"Waiting for OS index ({last}/{COUNT})", flush=True)
        if time.monotonic() >= deadline:
            raise TimeoutError("OS index incomplete. Choose a local indexed parent directory.")
        time.sleep(2)


def summary(ns):
    return {"median_ms": round(statistics.median(ns) / 1e6, 6),
            "p95_ms": round(sorted(ns)[math.ceil(.95 * len(ns)) - 1] / 1e6, 6)}


def measure(providers):
    ids = random.Random(SEED).sample(range(1, COUNT + 1), WARMUP + SAMPLES)
    labels = list(providers)
    runs = []
    for trial in range(REPEATS):
        samples = {key: [] for key in labels}
        for k, i in enumerate(ids):
            target = filename(i)
            prefix = target.split()[0]
            for j in range(len(labels)):
                key = labels[(k + j) % len(labels)]
                lookup = providers[key]
                start = time.perf_counter_ns()
                matches = lookup(prefix)
                elapsed = time.perf_counter_ns() - start
                if matches != [target]:
                    raise RuntimeError(f"Wrong {key} result in pass {trial+1}, sample {k+1}")
                if k >= WARMUP:
                    samples[key].append(elapsed)
        stats = {key: summary(ns) for key, ns in samples.items()}
        print(f"Pass {trial+1}", stats, flush=True)
        runs.append({"stats": stats, "ns": samples})
    pooled = {k: summary([t for row in runs for t in row["ns"][k]]) for k in labels}
    return dict(version="v0.2.0-beta", archive_sha256=DIGEST, os=platform.system(),
                os_version=platform.mac_ver()[0] if MAC else platform.version(),
                architecture=platform.machine(), python=platform.python_version(),
                files=COUNT, seed=SEED, warmups_per_pass=WARMUP, measured_per_pass=SAMPLES,
                correct_per_provider=REPEATS*SAMPLES, pooled=pooled, passes=runs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--parent", type=Path, default=Path.home() if MAC else Path.home() / "Documents")
    parser.add_argument("--spotlight", type=Path, required=MAC)
    args = parser.parse_args()
    if os.name != "nt" and not MAC:
        parser.error("Use Windows or macOS")
    parent = args.parent.resolve(strict=True)
    with ExitStack() as stack:
        # Keep the Mac test profile off the /var symlink. SQLCipher opens
        # catalogs without following symlinks, including ancestor components.
        work = Path(stack.enter_context(tempfile.TemporaryDirectory(
            dir=Path.home() if MAC else None, prefix="ShayFindWorker-"))).resolve(strict=True)
        app = extract(args.archive, work)
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="ShayFindBench-", dir=parent)))
        expected = {filename(i) for i in range(1, COUNT+1)}
        for name in sorted(expected):
            (root / name).write_bytes(b"Meeting notes")
        shayfind = stack.enter_context(rust(app, work / "profile", root))
        providers = stack.enter_context(spotlight(args.spotlight.resolve(), root, expected, shayfind)
                                        if MAC else windows(root, expected, shayfind))
        report = measure(providers)
    if not MAC:
        from importlib.metadata import version
        report["pywin32"] = version("pywin32")
    print("Pooled", report["pooled"], flush=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main()
