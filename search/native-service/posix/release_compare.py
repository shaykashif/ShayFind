"""Drive actual beta and candidate apps over private pipes on disposable data.

Run with CPython 3.12.5 and psutil on a clean target host. POSIX observers
also need the hash-pinned beta requirements for the target OS. This driver
and all Python dependencies are external to the packaged Rust application.
"""
import argparse
import hashlib
import multiprocessing
import os
from pathlib import Path, PurePosixPath
import sys
import tarfile
from tempfile import TemporaryDirectory
from time import perf_counter
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compare import benchmark, elapsed, idle, service, snapshot


def archive(value):
    path = Path(value).resolve(strict=True)
    if path.is_dir():
        (path,) = [p for p in path.iterdir() if p.name.endswith((".tar.gz", ".zip"))]
    return path


def verify_app(app, package):
    """Bind archive sizes and checksums to the service actually timed."""
    exe = "ShayFindService.exe" if os.name == "nt" else "ShayFindService"
    actual = hashlib.sha256((app / exe).read_bytes()).digest()
    if package is None:
        return
    if package.suffix == ".zip":
        with zipfile.ZipFile(package) as z:
            (file,) = [p for p in z.namelist() if PurePosixPath(p).name == exe]
            expected = hashlib.sha256(z.read(file)).digest()
    else:
        with tarfile.open(package) as tar:
            (file,) = [p for p in tar if PurePosixPath(p.name).name == exe and p.isfile()]
            with tar.extractfile(file) as src:
                expected = hashlib.file_digest(src, "sha256").digest()
    if actual != expected:
        raise ValueError("The extracted service and supplied archive differ")


def notes(folder):
    """Generate small, distinct reports of varying lengths. One passage per file."""
    stations = ["orchard", "harbor", "observatory", "garden", "meadow", "woodland"]
    tasks = ["inspect the roof", "replace the lamp", "order supplies", "collect samples"]
    files = []
    for i in range(512):
        path = folder / f"Station {i % 16:02}" / f"Log {i:04}.md"
        path.parent.mkdir(exist_ok=True)
        text = (f"Field visit {i} to the {stations[i % len(stations)]}. "
                f"On day {i % 31 + 1}, the team will {tasks[i % len(tasks)]}. "
                f"Estimated cost is {10 + i} dollars.\n")
        path.write_text(text + ("Meet by the blue gate.\n" * (i % 9)), encoding="utf8", newline="\n")
        files.append(path)
    return files


def short_workload(versions, key, root, report):
    from privacy import safe_root

    folder = root / "Field reports"
    folder.mkdir()
    folder = safe_root(folder)
    files = notes(folder)
    results = report["short_files"] = {}
    for phase in ("fresh", "edits"):
        if phase == "edits":
            # Change the same data once while all services are stopped.
            for path in files[::8]:
                with path.open("a", encoding="utf8", newline="\n") as stream:
                    stream.write("Inspection postponed due to rain.\n")
            files[1] = files[1].rename(files[1].with_name("Revised route.md"))
            files.pop().unlink()
        expected = {str(p) for p in files}
        reference = None
        trial = results[phase] = {}
        for name in (reversed(versions) if phase == "fresh" else versions):
            home = root / (name + "-notes")
            home.mkdir(mode=0o700, exist_ok=phase == "edits")
            stats = trial[name] = {}
            start = perf_counter()
            with service(versions[name], name != "beta", home, key, stats) as (call, state):
                if phase == "fresh":
                    start = perf_counter()
                    state = call("add", path=str(folder))
                # The edit timing includes process startup and the automatic rescan.
                state = idle(call, state)
                stats["index_ms" if phase == "fresh" else "restart_through_idle_ms"] = elapsed(start)
                stats.update(files=state["files"], passages=state["passages"])
                if (state["files"], state["passages"]) != (len(files), len(files)):
                    raise ValueError(f"Incomplete small-file index, {phase} {name}")
                if phase == "edits":
                    rows = call("names", query="revised route")["results"]
                    if not rows or rows[0]["path"] != str(files[1]):
                        raise ValueError("Renamed file not found")
                hits = call("search", query="blue gate")["results"]
                if not hits or hits[0]["path"] not in expected:
                    raise ValueError("Missing search results for small files")
            digest, _ = snapshot(home, key, expected, stats)
            if reference is None:
                reference = digest
            if digest != reference:
                raise ValueError(f"Short-file records, passages or embeddings differ, {phase} {name}")
            print("Small files", phase, name, stats, flush=True)
        trial["identical_index"] = True


def run(args, root):
    verify_app(args.app, args.package)
    if args.prior:
        verify_app(args.prior, args.prior_package)
    benchmark(args.app, args.package, args.output, root, prior=args.prior,
              prior_package=args.prior_package, extra=short_workload)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path, help="Directory containing the release candidate service")
    parser.add_argument("package", type=archive, help="Candidate ZIP or tar.gz")
    parser.add_argument("output", type=Path, help="Aggregate JSON report, outside the application")
    parser.add_argument("--prior", type=Path, help="Previous native service directory")
    parser.add_argument("--prior-package", type=archive, help="Previous native ZIP or tar.gz")
    parser.add_argument("--work", type=Path, help="Parent for an isolated temporary directory")
    args = parser.parse_args()
    if args.prior_package and not args.prior:
        parser.error("--prior-package requires --prior")
    args.app = args.app.resolve(strict=True)
    if args.prior:
        args.prior = args.prior.resolve(strict=True)
    args.output = args.output.resolve()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=(args.work or Path.home()).resolve(), prefix="ShayFind tests ") as work:
        if os.name == "nt":
            # SQLCipher's CPython extension stays mapped until process exit.
            # The parent can safely delete the test tree after joining.
            observer = multiprocessing.get_context("spawn").Process(target=run, args=(args, Path(work)))
            observer.start()
            observer.join()
            if observer.exitcode:
                raise SystemExit("Windows comparison failed")
        else:
            run(args, Path(work))


if __name__ == "__main__":
    main()
