"""Measure packaged native services on a generated, filename-only library.

    python -B scale.py CANDIDATE_DIR PRIOR_DIR REPORT_JSON [--count N] [--work PARENT]

Use CPython 3.12.5 with psutil and the directories containing ShayFindService.
Runs 100,000 empty .dat files on GitHub Actions or a 400-file local smoke test
by default. Creation and removal of the test data are outside the timings.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import secrets
from statistics import median, quantiles
import sys
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter, sleep

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compare import elapsed, idle, service


def record(folder, i):
    return folder / f"Archive {i % 100:02}" / f"Survey {i:06}.dat"


def check_lease(exe, home, key):
    env = dict(os.environ, SHAYFIND_TEST_HOME=str(home), PATH="")
    packet = (b"" if os.name == "nt" else key) + b'{"id":1,"op":"status"}\n'
    other = subprocess.run([exe], input=packet, stdout=subprocess.PIPE,
                           cwd=exe.parent, env=env, timeout=15)
    if other.returncode != 1 or other.stdout:
        raise AssertionError("Another service acquired the same profile")


def measure(app, home, folder, count, key, *, candidate):
    exe = app / ("ShayFindService.exe" if os.name == "nt" else "ShayFindService")
    stats = {"service_sha256": hashlib.sha256(exe.read_bytes()).hexdigest()}
    home.mkdir(mode=0o700)
    with service(app, True, home, key, stats) as (call, state):
        if state["files"] or state["folders"]:
            raise RuntimeError("Expected a fresh profile")
        start = perf_counter()
        state = idle(call, call("add", path=str(folder)))
        stats.update(index_ms=elapsed(start), files=state["files"], passages=state["passages"])
        if (state["files"], state["passages"]) != (count, 0):
            raise RuntimeError(f"Expected {count} name-only entries, found {stats}")

        # Probe all 100 subfolders at increasing depths, then the last file.
        # A constant stride would concentrate the 100,000-file run in one folder.
        last_full_row = count // 100 - 1
        probes = [i + 100 * (i * last_full_row // 100) for i in range(100)]
        probes.append(count - 1)
        times = []
        for i in probes:
            item = record(folder, i)
            start = perf_counter()
            rows = call("names", query=item.name)["results"]
            times.append(elapsed(start))
            if not rows or rows[0]["path"] != str(item):
                raise RuntimeError(f"Wrong first filename match at sample {i}")
        stats.update(filename_queries=len(times), first_name_ms=times[0],
                     warm_name_median_ms=round(median(times[1:]), 3),
                     warm_name_p95_ms=round(quantiles(times[1:], n=100, method="inclusive")[94], 3))

        # Poll for the new content without requesting a rescan. This includes
        # the watcher's delay, incremental work and the first semantic query.
        note = record(folder, 0).with_name("Arrival.txt")
        phrase = "violet lanterns beside the lake"
        start = perf_counter()
        note.write_bytes(f"We saw {phrase} at dusk.\n".encode())
        while perf_counter() - start < 600:
            state = call("status")
            if not state["busy"] and state["files"] == count + 1 and state["passages"] == 1:
                hits = call("search", query=phrase)["results"]
                if hits and hits[0]["path"] == str(note):
                    stats.update(write_to_search_ms=elapsed(start), files_after_watch=state["files"],
                                 passages_after_watch=state["passages"])
                    break
            sleep(.05)
        else:
            raise TimeoutError("New text was not searchable via the file watcher")
        if candidate:
            check_lease(exe, home, key)
            if call("status")["files"] != count + 1:
                raise AssertionError("Second service interrupted the active service")
            stats["exclusive_profile"] = True
    note.unlink()
    return stats


def check_updates(app, root, key):
    """Require creates, edits and reconciliations without a manual rescan."""
    folder = root / "Live changes"
    folder.mkdir()
    home = root / "live"
    home.mkdir(mode=0o700)
    with service(app, True, home, key, {}) as (call, _):
        idle(call, call("add", path=str(folder)))

        def wait_for(count, name=None, body=None):
            deadline = perf_counter() + 45
            while perf_counter() < deadline:
                state = call("status")
                if not state["busy"] and (state["files"], state["passages"]) == (count, count):
                    if name is None:
                        return
                    hits = call("search", query=body)["results"]
                    if hits and hits[0]["path"] == str(name) and body in hits[0]["snippet"]:
                        return
                sleep(.1)
            raise AssertionError("Watcher did not reconcile the generated library")

        note = folder / "Résumé.txt"
        note.write_text("sapphire lake", encoding="utf-8")
        wait_for(1, note, "sapphire lake")
        note.write_text("orchard beside the town", encoding="utf-8")
        wait_for(1, note, "orchard beside the town")
        (folder / "api_key.txt").write_text("synthetic excluded material", encoding="utf-8")
        other = folder / "Timetable.txt"
        other.write_text("early ferry", encoding="utf-8")
        wait_for(2, other, "early ferry")
        if call("names", query="api_key")["results"]:
            raise AssertionError("Excluded name was indexed")
        new = note.rename(folder / "Revised.txt")
        wait_for(2, new, "orchard beside the town")
        new.unlink()
        other.unlink()
        wait_for(0)

        # Moving in a populated directory need not generate events for
        # every child. The similar sibling must survive each reconciliation.
        sibling = folder / "Trailhead"
        sibling.mkdir()
        guide = sibling / "Guide.txt"
        guide.write_text("mountain shelter", encoding="utf-8")
        wait_for(1, guide, "mountain shelter")
        staged = root / "Incoming"
        (staged / "North").mkdir(parents=True)
        (staged / "Map.txt").write_text("granite ridge", encoding="utf-8")
        (staged / "North" / "Camp.txt").write_text("pine forest", encoding="utf-8")
        (staged / "North" / "api_key.txt").write_text("excluded entry", encoding="utf-8")
        trail = staged.rename(folder / "Trail")
        survivors = {guide: "mountain shelter", trail / "Map.txt": "granite ridge",
                     trail / "North" / "Camp.txt": "pine forest"}

        def verify_survivors():
            for path, phrase in survivors.items():
                wait_for(len(survivors), path, phrase)
                hits = call("names", query=path.name)["results"]
                if [hit["path"] for hit in hits] != [str(path)]:
                    raise AssertionError("Missing or stale filename after a folder update")
            if call("names", query="api_key")["results"]:
                raise AssertionError("Nested excluded file was indexed")

        verify_survivors()
        extra = trail / "North" / "Crossing.txt"
        survivors[extra] = "suspension bridge"
        extra.write_text(survivors[extra], encoding="utf-8")
        verify_survivors()
        moved = trail.rename(folder / "Path")
        survivors = {moved / path.relative_to(trail) if path.is_relative_to(trail) else path: body
                     for path, body in survivors.items()}
        verify_survivors()
        for path in [moved / "North" / "Camp.txt", moved / "North" / "Crossing.txt"]:
            path.unlink()
            del survivors[path]
        (moved / "North" / "api_key.txt").unlink()
        (moved / "North").rmdir()
        verify_survivors()


def benchmark(candidate, prior, root, count, *, candidate_first=False):
    """Compare previous and current services on identical throwaway files."""
    if count < 101:
        raise ValueError("Use at least 101 files for distinct probes")
    folder = root / "Surveys"
    folder.mkdir()
    for i in range(count):
        path = record(folder, i)
        if i < 100:
            path.parent.mkdir()
        path.touch(exist_ok=False)
    report = {"platform": platform.system(), "arch": platform.machine(),
              "name_only_files": count, "folders": 100, "poll_ms": 50}
    key = secrets.token_bytes(32)
    versions = [("prior", prior), ("native", candidate)]
    if candidate_first:
        versions.reverse()
    report["order"] = [label for label, _ in versions]
    for label, app in versions:
        report[label] = measure(app, root / label, folder, count, key, candidate=label == "native")
        print(label, report[label], flush=True)
    if report["prior"]["service_sha256"] == report["native"]["service_sha256"]:
        raise AssertionError("The two service executables are identical")
    check_updates(candidate, root, key)
    report["live_create_edit_rename_delete_exclusion"] = True
    report["populated_subtree_and_prefix_sibling"] = True
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("prior", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--count", type=int,
                        default=100_000 if os.environ.get("GITHUB_ACTIONS") == "true" else 400)
    parser.add_argument("--work", type=Path, default=Path.home())
    parser.add_argument("--candidate-first", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory(dir=args.work.resolve(), prefix="Filename test ") as work:
        report = benchmark(args.candidate.resolve(strict=True), args.prior.resolve(strict=True),
                           Path(work), args.count, candidate_first=args.candidate_first)
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(report, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    main()
