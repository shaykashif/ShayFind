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


def note_stages(folder):
    files = notes(folder)
    yield "fresh", files, len(files), "blue gate"
    # Change the same data once while all services are stopped.
    for path in files[::8]:
        with path.open("a", encoding="utf8", newline="\n") as stream:
            stream.write("Inspection postponed due to rain.\n")
    files[1] = files[1].rename(files[1].with_name("Revised route.md"))
    files.pop().unlink()
    yield "edits", files, len(files), "inspection postponed due to rain"


def journal_stages(folder):
    """Check reuse of full batches and invalidation of partial batches."""
    file = folder / "Journal.md"

    def entry(i):
        return (f"# Visit {i}\nThe team walked the east trail to check the water level at marker {i}. "
                f"Readings varied between {17 + i} and {27 + i} centimeters during the week. "
                "Several timber steps need repairs after last month's storm. "
                "We will return next Tuesday to photograph the trail and collect samples.\n")

    def save(entries):
        file.write_text("".join(entries), encoding="utf8", newline="\n")
        return [file], len(entries), "water level at the east trail"

    entries = [entry(i) for i in range(113)]
    yield "fresh", *save(entries)
    # The last five passages now share a 12-passage batch with new text.
    entries.extend(entry(i) for i in range(113, 122))
    yield "append", *save(entries)
    entries[2] = entries[2].replace(
        "Several timber steps need repairs after last month's storm.",
        "A beekeeper has reported a swarm near the shelter. Avoid the slope below the shelter "
        "and use the marked diversion until a ranger reopens the path.")
    yield "early_edit", *save(entries)
    # The retained final passage no longer has its eleven batch neighbors.
    yield "shorten", *save(entries[:85])


def measure_stage(name, app, home, key, folder, phase, files, passages, query):
    expected = {str(p) for p in files}
    home.mkdir(mode=0o700, exist_ok=phase != "fresh")
    stats = {}
    start = perf_counter()
    with service(app, name != "beta", home, key, stats) as (call, state):
        if phase == "fresh":
            start = perf_counter()
            state = call("add", path=str(folder))
        # Edit timings include process startup and the automatic rescan.
        state = idle(call, state)
        stats["index_ms" if phase == "fresh" else "restart_through_idle_ms"] = elapsed(start)
        stats.update(files=state["files"], passages=state["passages"])
        if (state["files"], state["passages"]) != (len(files), passages):
            raise ValueError(f"Incomplete generated index, {phase} {name}")
        if phase == "edits":
            rows = call("names", query="revised route")["results"]
            if not rows or rows[0]["path"] != str(files[1]):
                raise ValueError("Renamed file not found")
        hits = call("search", query=query)["results"]
        if not hits or hits[0]["path"] not in expected:
            raise ValueError("Missing search results for generated files")
    digest, _ = snapshot(home, key, expected, stats)
    return stats, digest


def generated_workloads(versions, key, root, report):
    from privacy import safe_root

    for label, stages in (("short_files", note_stages), ("journal", journal_stages)):
        folder = root / label
        folder.mkdir()
        folder = safe_root(folder)
        results = report[label] = {}
        for i, (phase, files, passages, query) in enumerate(stages(folder)):
            reference = None
            trial = results[phase] = {}
            for name in (reversed(versions) if i % 2 == 0 else versions):
                home = root / f"{name}-{label}"
                stats, digest = measure_stage(name, versions[name], home, key, folder,
                                              phase, files, passages, query)
                trial[name] = stats
                if reference is None:
                    reference = digest
                if digest != reference:
                    different = [k for k in digest if digest[k] != reference[k]]
                    raise ValueError(f"{label} differs, {phase} {name}: {different}")
                print(label, phase, name, stats, flush=True)
            trial["identical_index"] = True


def run(args, root):
    verify_app(args.app, args.package)
    if args.prior:
        verify_app(args.prior, args.prior_package)
    benchmark(args.app, args.package, args.output, root, prior=args.prior,
              prior_package=args.prior_package, extra=generated_workloads)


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
