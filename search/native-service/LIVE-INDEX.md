# ShayFind 0.2.0-rc.4 • Live indexing and memory

[Installation](../../RELEASE-CANDIDATE.md) · [Checksums](reports/rc4/SHA256SUMS.txt) · [Package audit](reports/rc4/audit.json) · [Build and test run](https://github.com/shaykashif/ShayFind/actions/runs/53043097229) · [Source](https://github.com/shaykashif/ShayFind/tree/f416a8ea0fbfb279a08b746b510f529988dbce35)

**All 11 new Windows notes were searchable in under five seconds** with 100,000 files already indexed. Eight additions on clean GitHub runners took 0.62–0.82 s. Three more on a local library with 2,000 existing text passages took 1.17–1.75 s. Each timer includes a successful content search.

## From saving a file to finding it

All 15 jobs passed. Each hosted scale test starts with a fresh library of 100,000 empty .dat files. It checks 101 exact filename lookups, writes a small text note into an existing subfolder, then polls every 50 ms until the service is idle and a content query returns that note first. The tests run without a manual rescan. The repeated tests check the snippet and filename too. The first content query starts the search process. Later queries reuse it.

| Windows x64 · separate clean runners | First note | Second note | Third note |
| --- | ---: | ---: | ---: |
| [RC1, 100 folders](reports/rc4/latency-baseline.json) | 15.61 s | 15.53 s | 15.48 s |
| [RC4, 100 folders](reports/rc4/latency-windows-x86_64.json) | 0.78 s | 0.62 s | 0.62 s |
| [RC4, one subfolder](reports/rc4/latency-dense.json) | 0.82 s | 0.62 s | 0.63 s |

Each row above ran on its own Windows machine. In the [RC1 trace](https://github.com/shaykashif/ShayFind/actions/runs/53031181155), the passage appeared in 0.46 s. A late notification about the parent folder started another update worker, keeping the service busy until 15.41 s.

RC4 recognizes the timestamp of a verified parent folder when its file just changed. It considers up to 64 recent parents and ignores entries older than three seconds. A new folder is still scanned, even if a notification also names one of its children. An independent folder hint now checks just that subtree. Renames, removals, missed notifications and ambiguous updates keep the full scan fallback.

The paired scale test uses 100 folders on each platform and runs RC1 before RC4 on the same machine. Creating and removing the test files is outside the timers. Each arrow shows RC1 → RC4.

| Platform | Index 100,000 filenames (s) | Warm filename p95 (ms) | New note searchable (s) |
| --- | ---: | ---: | ---: |
| Windows | 353.76 → 209.61 | 0.78 → 0.76 | 15.15 → 0.80 |
| macOS | 20.27 → 10.69 | 0.29 → 0.30 | 0.93 → 0.91 |
| Linux | 26.27 → 17.23 | 0.72 → 0.53 | 0.57 → 0.53 |

Scale reports · [Windows](reports/rc4/scale-windows-x86_64.json) · [macOS](reports/rc4/scale-macos-arm64.json) · [Linux](reports/rc4/scale-linux-x86_64.json)

## First-time indexing on Windows

The [earlier RC2 tests](https://github.com/shaykashif/ShayFind/blob/9b3b869bcf8f98349f893a1f56821ecf495fd5e7/search/native-service/LIVE-INDEX.md) found slower first imports in both run orders. On a new, empty root RC4 can skip storing a second set of every path and checking each name against a folder with no existing entries. It writes the first 200 entries promptly, then groups up to 2,048 at a time with a 1 MiB path budget. After an interrupted import, any existing rows trigger the full comparison. Live folder updates still keep a record of every path they visit.

Two separate Windows runners built fresh libraries from the same 100,000 filenames within each pair. These are the two orders, including the Windows measurement from the table above.

| Run order | RC1 build | RC4 build | RC1 new note | RC4 new note |
| --- | ---: | ---: | ---: | ---: |
| [RC1 first](reports/rc4/scale-windows-x86_64.json) | 353.76 s | 209.61 s | 15.15 s | 0.80 s |
| [RC4 first](reports/rc4/reverse-windows-x86_64.json) | 415.14 s | 204.85 s | 25.03 s | 0.80 s |

In the two comparisons, RC4 cut first-import time by 40.7% and 50.7%. Peak RSS for the Windows filename tests, including the live query, stayed close to 103 MB for both packages. The text indexing results below use a separate workload.

## Mixed Windows library

The [local Windows test](reports/rc4/mixed-windows.json) used the same packaged service with 99,900 empty files and 100 generated Markdown documents with 2,000 indexed passages across 100 folders. Once the index was idle, the same three notes took 1.75 s, 1.22 s and 1.17 s to appear first by content and were also found by filename.

These timings describe new small notes in an idle library. A large existing text or photo index, a slow disk, a large document, OCR, a bulk import or a full rescan can take longer. The tests do not establish a five-second limit for every workload.

## Text indexing and memory

The comparison uses 118 documents with 11,280 passages. Each row pairs the two native packages on the same clean runner. Time runs from adding the folder until indexing finishes. Peak RSS is the largest sum of resident memory for the service and its children sampled every 50 ms during the workload, including searches. It can count shared pages twice and miss brief peaks. MB uses decimal units.

| Platform | Index time (s) | Index time change | Peak RSS (MB) | Memory saved |
| --- | ---: | ---: | ---: | ---: |
| Windows | 93.98 → 94.81 | 0.9% longer | 377.9 → 247.2 | 34.6% |
| macOS | 88.71 → 85.43 | 3.7% shorter | 357.9 → 242.2 | 32.3% |
| Linux | 151.38 → 150.26 | 0.7% shorter | 363.7 → 232.9 | 36.0% |

Text indexing keeps the reusable CPU memory arena and stops caching a separate allocation plan for each input shape. Available workers take whole batches from a shared queue. Each batch still comes from one file with the same boundaries and passage order. Read-ahead for plain text stays within 64 files and 256 KiB combined. Writes retain their original order. Small text files share a database commit, with a savepoint per file so a failed write can be rolled back separately.

| Platform | Index 512 notes (s) | Edit, rename and delete (s) | Append to a journal (s) | Warm text p95 (ms) |
| --- | ---: | ---: | ---: | ---: |
| Windows | 10.64 → 2.70 | 1.05 → 0.74 | 0.49 → 0.49 | 28.62 → 21.03 |
| macOS | 2.81 → 2.43 | 0.52 → 0.69 | 0.44 → 0.27 | 17.03 → 21.73 |
| Linux | 3.34 → 3.09 | 0.71 → 0.72 | 0.36 → 0.36 | 21.64 → 21.48 |

The edits and append timings include restarting the service and waiting for indexing to finish. Timing varies on hosted hardware. Each text workload is a single paired run per platform. Small differences can reflect machine load, disk caches and polling.

### Repeated Windows text imports

The [repeat tests](https://github.com/shaykashif/ShayFind/actions/runs/53043097229) used two more Windows machines. [One](reports/rc4/pairs-rc1.json) ran RC1, RC4, RC4, RC1. [The other](reports/rc4/pairs-rc4.json) ran the reverse. Each trial used a fresh profile. The table gives the median of five runs per package, including the original comparison above. These are descriptive medians across shared runners.

| Windows workload | RC1 | RC4 | Change |
| --- | ---: | ---: | ---: |
| 11,280 passages | 104.17 s | 96.84 s | 7.0% lower |
| Peak RSS for that workload | 377.7 MB | 247.3 MB | 34.5% lower |
| 512 individual notes | 5.17 s | 3.35 s | 35.3% lower |

For 11,280 passages, mean Windows indexing time was nearly flat at 124.31 s for RC1 and 123.80 s for RC4. Some individual imports ran slower, including the first Windows comparison. Mean time for the 512 short notes fell from 6.09 s to 4.05 s. The clearest repeatable change in the larger text workload was the reduction in peak memory.

## Search accuracy

The same 120 frozen development queries were used for the published beta, RC1 and RC4. Counts are correct first hits / correct hits in the first five. No holdout data was accessed or used for tuning.

| Platform | 0.1.0 beta | RC1 | RC4 | Same graph replay vs RC1 |
| --- | ---: | ---: | ---: | ---: |
| Windows | 98 / 114 | 98 / 114 | 98 / 114 | 120 of 120 |
| macOS | 98 / 114 | 97 / 114 | 98 / 114 | 120 of 120 |
| Linux | 98 / 114 | 98 / 114 | 98 / 114 | 120 of 120 |

File records, passages and vector bytes matched both controls on each platform. No previously correct top-one or top-five hit was lost. Approximate nearest-neighbor graphs built independently can change ordering. RC1 returned 97 correct first hits on the Mac run and 98 elsewhere. This difference does not establish an accuracy improvement. Replaying the same graph in each direction checks the full ranked responses independently of this variability. All eight additional Windows trials returned 98 correct first hits and 114 top-five hits. The short notes and journal also produced identical indexes after edits.

Full comparisons · [Windows](reports/rc4/report-windows-x86_64.json) · [macOS](reports/rc4/report-macos-arm64.json) · [Linux](reports/rc4/report-linux-x86_64.json)

## Reproduce

Use the [workflow](../../.github/workflows/native-release.yml) with the RC1 archives from the [previous build](https://github.com/shaykashif/ShayFind/actions/runs/53025551976) while they remain available. The [live test](posix/latency.py) accepts `--count 100000` and optionally `--dense`. The [paired test](posix/scale.py) also checks edits, renames, removals, protected names, populated folders, prefix siblings and single-writer ownership. The [text comparison](posix/release_compare.py) verifies the development fixture and runs the three services against separate temporary profiles. Python is used by the external test tools only.
