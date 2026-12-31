# Warm filename lookups in ShayFind v0.2.0 Beta

How long does it take to get a matching filename back once the index is ready? We timed the [published Rust beta](https://github.com/shaykashif/ShayFind/releases/tag/v0.2.0-beta) and the built-in search service on each computer. A typical query was `quartz0317` for `quartz0317 minutes.txt`.

| Platform | Search path | Median | 95th percentile |
| --- | --- | ---: | ---: |
| Windows 11 | **ShayFind** | **1.16 ms** | **1.61 ms** |
| Windows 11 | Windows Search via `CONTAINS` | 14.82 ms | 33.63 ms |
| Windows 11 | Windows Search via `LIKE` | 37.35 ms | 72.04 ms |
| macOS | **ShayFind** | **0.37 ms** | **1.01 ms** |
| macOS | Spotlight via `MDQuery` | 2.28 ms | 4.24 ms |

The median speedups were **12.7× on Windows** and **6.1× on Mac**. In absolute terms, the differences were **13.66 ms** and **1.90 ms**. We used the faster Windows Search query for the headline. Each search path returned exactly the expected file on **1,200 of 1,200 timed requests**.

[Finder uses Spotlight for indexed search](https://developer.apple.com/library/archive/documentation/Carbon/Conceptual/MetadataIntro/Concepts/HowDoesItWork.html). These measurements cover the client request through receipt of the filenames. They exclude app launch, indexing, typing delays and display time in ShayFind, Finder and File Explorer. A small, fully indexed folder with one match per query tells us little about large libraries, ambiguous searches or AI relevance. See the [indexing and ranking benchmarks](v0.2.0-benchmarks.md) for separate tests.

## How we measured

1. Create a fresh folder with 500 synthetic text files named `quartz0001 minutes.txt` through `quartz0500 minutes.txt`. Each contains `Meeting notes`. Give ShayFind a fresh profile and wait until both indexes cover all 500 files.
2. Use the [original Windows test](../tools/compare_windows.py) sequence. With seed 317, sample 220 distinct tokens without replacement. Warm up with 20 and time the remaining 200. Rotate which provider goes first after every query. Request up to five results and fail the test if the returned list differs from the one expected filename.
3. Repeat the sequence three times in a session. Run a second session with new files and a fresh ShayFind profile. These are **200 distinct measured queries** repeated six times. No relevance datasets enter the test.
4. Pool all 1,200 elapsed times for each search path on each platform. Compute the median and the 1,140th sorted time (p95). Divide the system median by the corresponding ShayFind median before rounding. We kept all samples, including slow requests.

The [benchmark client](../tools/compare_native.py) uses CPython 3.12.5 and `perf_counter_ns`. Each provider stays running across requests. The timer includes transport, response decoding and collecting filenames. It stops before checking correctness.

- **ShayFind** sends the `names` request over the Rust service's JSON pipe and reads the returned paths.
- **Windows Search** uses a persistent OLE DB connection through pywin32 312. Both [`CONTAINS`](https://learn.microsoft.com/en-us/windows/win32/search/-search-sql-contains) and `LIKE` query `System.FileName` with the folder as the search scope. Timings include the Python COM calls.
- **Spotlight** uses a [persistent Objective-C helper](../tools/spotlight.m) over a pipe. It runs a synchronous, folder-scoped `MDQuery` for a pattern like `kMDItemFSName == "quartz0317*"cd` and verifies the returned paths. The client uses `mdimport` and `mdfind` only during setup.

The OS indexes can also serve other folders. ShayFind's test library contains only the fixture. The clients use different protocols, and the machines differ in hardware and background activity. Compare search paths within a platform.

## Individual sessions and raw data

Each report includes the release archive SHA-256, software versions, per-pass summaries and every measured duration in nanoseconds. The table shows medians for each session. The Mac runners varied enough that the individual results are worth checking.

| Environment | Session | ShayFind | System search | Raw samples |
| --- | --- | ---: | ---: | --- |
| Windows 11 Home, build 26300, Core i9-13900HX | 1 | 1.24 ms | 15.12 ms | [Windows 1](../search/native-service/reports/v0.2.0-beta/lookup-windows.json) |
| Same Windows machine | 2 | 1.06 ms | 14.67 ms | [Windows 2](../search/native-service/reports/v0.2.0-beta/lookup-windows-repeat.json) |
| macOS 15.8.3, Apple Silicon | [Actions 1](https://github.com/shaykashif/ShayFind/actions/runs/53049554830/attempts/1) | 0.47 ms | 2.87 ms | [Mac 1](../search/native-service/reports/v0.2.0-beta/lookup-macos.json) |
| macOS 15.8.3, Apple Silicon | [Actions 2](https://github.com/shaykashif/ShayFind/actions/runs/53049554830/attempts/2) | 0.34 ms | 1.78 ms | [Mac 2](../search/native-service/reports/v0.2.0-beta/lookup-macos-repeat.json) |

### What happened to the 15× figure?

The [earlier Windows test](performance-python.md) timed the Python search engine inside the benchmark process. Its medians were 0.76 ms for ShayFind and 11.22 ms for Windows Search. The Rust beta test keeps the same filenames and queries and includes a round trip to the separate ShayFind service. Windows Search timings also changed between tests. The two ratios cannot isolate the effect of rewriting the engine in Rust.

## Run it yourself

Download the matching [v0.2.0 Beta ZIP](https://github.com/shaykashif/ShayFind/releases/tag/v0.2.0-beta) to the repository root. The script checks its SHA-256 before extraction. Use CPython 3.12.5 for the benchmark client. The app itself runs without Python.

Use a local indexed folder outside cloud sync. The default parent is Documents on Windows and the home directory on Mac. Pass `--parent` with another indexed directory if needed. On Windows, use a path without apostrophes. The script removes its temporary files and profile when it exits.

### Windows x64

With Windows Search enabled, run these commands in PowerShell from the repository root. We used `uv` to keep the benchmark dependencies isolated.

```powershell
uv run --isolated --no-project --python 3.12.5 --with pywin32==312 python -I -B tools/compare_native.py ShayFind-native-windows-x86_64.zip windows.json
uv run --isolated --no-project --python 3.12.5 --with pywin32==312 python -I -B tools/compare_native.py ShayFind-native-windows-x86_64.zip windows-repeat.json
```

### Apple Silicon Mac

With Spotlight indexing enabled and Xcode Command Line Tools available, run these commands from the repository root. The [macOS workflow](../.github/workflows/spotlight.yml) can also run a single session on a hosted Mac.

```sh
xcrun clang -fobjc-arc -O2 -framework Foundation -framework CoreServices tools/spotlight.m -o "$TMPDIR/spotlight"
python3.12 -I -B tools/compare_native.py ShayFind-native-macos-arm64.zip macos.json --spotlight "$TMPDIR/spotlight"
python3.12 -I -B tools/compare_native.py ShayFind-native-macos-arm64.zip macos-repeat.json --spotlight "$TMPDIR/spotlight"
```

### Verify the headline figures

Run this Python snippet from the repository root to recompute the medians and ratios from the four published reports.

```python
import json
from pathlib import Path
from statistics import median

folder = Path("search/native-service/reports/v0.2.0-beta")
for platform, system in [("windows", "contains"), ("macos", "spotlight")]:
    reports = [json.loads((folder / f"lookup-{platform}{suffix}.json").read_text())
               for suffix in ("", "-repeat")]
    times = {}
    for provider in ("shayfind", system):
        ns = [n for report in reports for trial in report["passes"] for n in trial["ns"][provider]]
        assert len(ns) == 1200
        times[provider] = median(ns) / 1_000_000
    print(platform, f"{times['shayfind']:.2f} ms vs {times[system]:.2f} ms",
          f"{times[system] / times['shayfind']:.1f}x")
```
