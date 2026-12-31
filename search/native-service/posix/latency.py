"""Profile live additions to an isolated native library without any manual rescan.

    python -B latency.py APP_DIR REPORT_JSON [--count N] [--work PARENT] [--dense]

Use Python 3.12 and psutil for the external driver. The first write, query and
50 ms status polls mirror scale.py. Set SHAYFIND_METRICS=1 to include the
service's aggregate timings on stderr when supported. No filenames, query
strings, command lines or profile contents are recorded in the report.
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
from tempfile import TemporaryDirectory
import threading
from time import perf_counter, sleep

import psutil

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compare import elapsed, idle, service
from scale import record


def observe(parent, start, stop, stats):
    """Record only worker roles and timings, never whole command lines."""
    seen = {}
    while not stop.is_set():
        try:
            rss = parent.memory_info().rss
            for child in parent.children(recursive=True):
                try:
                    rss += child.memory_info().rss
                    if child.pid not in seen:
                        args = child.cmdline()[1:]
                        role = next((r for r in ("--index", "--updates", "--reader") if r in args), None)
                        if role is not None:
                            seen[child.pid] = {"role": role, "first_seen_ms": elapsed(start)}
                            stats["workers"].append(seen[child.pid])
                    if child.pid in seen:
                        seen[child.pid]["last_seen_ms"] = elapsed(start)
                except psutil.Error:
                    continue
            stats["peak_rss_bytes"] = max(stats["peak_rss_bytes"], rss)
        except psutil.Error:
            break
        stop.wait(.025)


def addition(call, parent, note, phrase, count, number):
    stats = {"ordinal": number, "workers": [], "peak_rss_bytes": 0}
    stop = threading.Event()
    start = perf_counter()
    observer = threading.Thread(target=observe, args=(parent, start, stop, stats), daemon=True)
    observer.start()
    try:
        note.write_bytes(f"We saw {phrase} at dusk.\n".encode())
        stats["write_ms"] = elapsed(start)
        while perf_counter() - start < 600:
            state = call("status")
            now = elapsed(start)
            if state["busy"]:
                stats.setdefault("first_busy_ms", now)
            if state["files"] == count + number:
                stats.setdefault("file_visible_ms", now)
            if state["passages"] == number:
                stats.setdefault("passage_visible_ms", now)
            if not state["busy"] and state["files"] == count + number and state["passages"] == number:
                stats.setdefault("idle_ms", now)
                query_start = perf_counter()
                reply = call("search", query=phrase)
                hits = reply["results"]
                if hits and hits[0]["path"] == str(note) and phrase in hits[0]["snippet"]:
                    stats.update(write_to_search_ms=elapsed(start), query_ms=elapsed(query_start),
                                 reader_ms=round(reply["ms"], 3))
                    break
            sleep(.05)
        else:
            raise TimeoutError(f"Note {number} was not found by content")
    finally:
        stop.set()
        observer.join()
    if not stats["peak_rss_bytes"]:
        raise RuntimeError("Worker memory sampling failed")
    if not any(w["role"] == "--reader" for w in stats["workers"]):
        stats["reader_observed"] = False
    rows = call("names", query=note.name)["results"]
    if not rows or rows[0]["path"] != str(note):
        raise AssertionError(f"Note {number} did not match by filename")
    return stats


def benchmark(app, root, count, *, dense=False):
    if count < 101:
        raise ValueError("Use at least 101 files for distinct probes")
    folder = root / "Surveys"
    home = root / "native"
    folders = 1 if dense else 100

    def path_for(i):
        if dense:
            return folder / "Archive 00" / f"Survey {i:06}.dat"
        return record(folder, i)

    folder.mkdir()
    home.mkdir(mode=0o700)
    for i in range(count):
        path = path_for(i)
        if i < folders:
            path.parent.mkdir()
        path.touch(exist_ok=False)

    exe = app / ("ShayFindService.exe" if os.name == "nt" else "ShayFindService")
    report = {"platform": platform.system(), "arch": platform.machine(),
              "service_sha256": hashlib.sha256(exe.read_bytes()).hexdigest(),
              "name_only_files": count, "folders": folders, "poll_ms": 50, "notes": []}
    with service(app, True, home, secrets.token_bytes(32), report) as (call, initial):
        if initial["files"] or initial["folders"]:
            raise AssertionError("Expected an empty initial profile")
        parent, = [p for p in psutil.Process().children() if p.name() == exe.name]
        start = perf_counter()
        state = idle(call, call("add", path=str(folder)))
        report.update(index_ms=elapsed(start), index_peak_rss_bytes=report["peak_rss_bytes"])
        if (state["files"], state["passages"]) != (count, 0):
            raise AssertionError("Unexpected number of indexed filenames or passages")

        last_full_row = count // 100 - 1
        probes = [i + 100 * (i * last_full_row // 100) for i in range(100)]
        probes.append(count - 1)
        times = []
        for i in probes:
            item = path_for(i)
            start = perf_counter()
            rows = call("names", query=item.name)["results"]
            times.append(elapsed(start))
            if not rows or rows[0]["path"] != str(item):
                raise AssertionError(f"Wrong first filename match at sample {i}")
        report.update(filename_queries=len(times), first_name_ms=times[0],
                      warm_name_median_ms=round(median(times[1:]), 3),
                      warm_name_p95_ms=round(quantiles(times[1:], n=100, method="inclusive")[94], 3))
        print("Initial scan", report["index_ms"], "ms", flush=True)
        for number, (i, name, phrase) in enumerate((
            (0, "Arrival.txt", "violet lanterns beside the lake"),
            (49, "Schedule.txt", "wooden boats crossing the river"),
            (99, "Itinerary.txt", "snowy peaks above the orchard"),
        ), start=1):
            note = path_for(i).with_name(name)
            stats = addition(call, parent, note, phrase, count, number)
            report["notes"].append(stats)
            print("Live note", stats, flush=True)
    times = [n["write_to_search_ms"] for n in report["notes"]]
    report.update(cold_write_to_search_ms=times[0], max_write_to_search_ms=max(times),
                  warm_write_to_search_ms=times[1:], all_under_5s=max(times) < 5000)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("report", type=Path)
    parser.add_argument("--count", type=int,
                        default=100_000 if os.environ.get("GITHUB_ACTIONS") == "true" else 400)
    parser.add_argument("--work", type=Path, default=Path.home())
    parser.add_argument("--dense", action="store_true",
                        help="Put all files and live notes in one watched child directory")
    args = parser.parse_args()
    with TemporaryDirectory(prefix="Filename test ", dir=args.work.resolve()) as work:
        data = benchmark(args.app.resolve(strict=True), Path(work), args.count, dense=args.dense)
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(data, indent=2) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main()
