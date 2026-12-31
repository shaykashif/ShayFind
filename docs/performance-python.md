# Historical Windows benchmark for the Python engine

> This test measured the earlier Python engine. See the [v0.2.0 Beta filename benchmarks](performance.md) for the Rust service.

We searched for 200 different filename prefixes in the same folder of 500 synthetic text files on one Windows 11 Home machine (build 26300, Intel Core i9-13900HX). All three paths returned the expected file for all 200 queries.

| Warm filename lookup | Median | 95th percentile |
| --- | ---: | ---: |
| ShayFind filename preview engine | 0.76 ms | 1.35 ms |
| Windows Search via OLE DB, indexed CONTAINS prefix | 11.22 ms | 17.23 ms |
| Windows Search via OLE DB, LIKE prefix | 33.45 ms | 70.08 ms |

A second run with the published script returned medians of 0.77 ms for ShayFind, 11.21 ms for CONTAINS and 31.09 ms for LIKE. The p95 values were 1.05 ms, 15.66 ms and 41.42 ms respectively.

The faster Windows Search query took about **15 times as long** at the median on this fixture. The absolute difference was about 10.5 ms. This comparison includes the Windows Search service and Python COM round trip, while ShayFind ran in the Python process. The Windows index also serves other locations on the computer. Both queries were limited to the test folder.

These are warm API timings. File Explorer and Finder windows were never timed. There is no comparison here for full-text relevance, AI search, initial indexing or a typical personal library. A user typing into ShayFind also pays for the desktop round trip and rendering.

## Try it yourself

1. On Windows, use Python 3.12 with the [Windows dependencies](../search/requirements.txt) and `pywin32==312`. Run from the repository root. Windows Search must be enabled.
2. Make an empty local folder named `ShayFindBench` in a location indexed by Windows Search. Use a path without apostrophes. Avoid cloud sync folders.
3. Run `python -I -B tools/compare_windows.py "path-to-your-folder"`. The script writes 500 tiny files on first run. Wait for Windows to index them and run the same command again. If a query misses the expected file, the test stops. Keep the machine idle during measurement.
4. Remove the synthetic folder after testing. The temporary ShayFind database is cleaned up by the script.

Each query uses a distinct token such as `quartz0317`, matching one filename like `quartz0317 minutes.txt`. The fixed seed selects 20 warmups and 200 measured queries without replacement. The order of the three paths rotates for every query. Each requests up to five results and reads all returned filenames. The timer excludes setup and result validation. The p95 is the 190th sorted observation out of 200. The table values came from one run, rounded to hundredths of a millisecond.

[Windows Search CONTAINS reference](https://learn.microsoft.com/en-us/windows/win32/search/-search-sql-contains)
