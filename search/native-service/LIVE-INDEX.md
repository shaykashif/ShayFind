# ShayFind 0.2.0-rc.2 • Live indexing and memory

[Installation](../../RELEASE-CANDIDATE.md) · [Checksums](reports/live-index/SHA256SUMS.txt) · [Package audit](reports/live-index/audit.json) · [Build and test run](https://github.com/shaykashif/ShayFind/actions/runs/53032733456) · [Source](https://github.com/shaykashif/ShayFind/tree/024cf75b06dc4dcb035fa32bb5d6b29fc03a4163)

**All eight Windows additions on clean runners were searchable in under 1.5 seconds** with 100,000 existing filenames. In the same-runner comparison the first new note went from 25.64 s to 0.81 s. The five-second test includes a successful content search.

## From saving a file to finding it

All 12 release jobs passed. Each scale test starts with a fresh library of 100,000 empty .dat files. It checks 101 exact filename lookups, writes a small text note into an existing subfolder, then polls every 50 ms until the service is idle and a content query returns that note first. The tests run without a manual rescan. The repeated tests check the snippet and filename too. The first query starts the search process. Later queries reuse it.

| Windows x64 · separate clean runners | First note | Second note | Third note |
| --- | ---: | ---: | ---: |
| [RC1, 100 folders](reports/live-index/latency-baseline.json) | 15.61 s | 15.53 s | 15.48 s |
| [RC2, 100 folders](reports/live-index/latency-windows-x86_64.json) | 0.82 s | 0.63 s | 0.63 s |
| [RC2, one subfolder](reports/live-index/latency-dense.json) | 0.77 s | 0.63 s | 1.49 s |

Each row above ran on its own Windows machine. In the [RC1 trace](https://github.com/shaykashif/ShayFind/actions/runs/53031181155), the passage appeared in 0.46 s. A late notification about the parent folder started another update worker, keeping the service busy until 15.41 s.

RC2 recognizes the timestamp of a verified parent folder when its file just changed. It considers up to 64 recent parents and ignores entries older than three seconds. The service still scans a newly created folder even when it receives an event for one of its children. An independent folder hint now checks just that subtree. Renames, removals, missed notifications and ambiguous updates keep the full scan fallback.

The paired scale test uses 100 folders on each platform and runs RC1 before RC2 on the same machine. Creating and removing the test files is outside the timers. Each arrow shows RC1 → RC2.

| Platform | Index 100,000 filenames (s) | Warm filename p95 (ms) | New note searchable (s) |
| --- | ---: | ---: | ---: |
| Windows | 436.27 → 592.91 | 0.84 → 0.77 | 25.64 → 0.81 |
| macOS | 25.60 → 25.15 | 0.30 → 0.45 | 0.87 → 0.84 |
| Linux | 15.15 → 15.15 | 0.59 → 0.47 | 0.49 → 0.49 |

Scale reports · [Windows](reports/live-index/scale-windows-x86_64.json) · [macOS](reports/live-index/scale-macos-arm64.json) · [Linux](reports/live-index/scale-linux-x86_64.json)

The first Windows catalog build took 36% longer in this pair. The [job log](https://github.com/shaykashif/ShayFind/actions/runs/53032733456/job/164215241358) accounts for 592.53 seconds in the full scan and 1 ms in encoding and writing document text. This workload has no passages to embed. Peak RSS across the Windows scale test, including the later live search, rose from 96.5 MB to 103.6 MB. The text workload below measures memory separately.

A [second paired run](https://github.com/shaykashif/ShayFind/actions/runs/53036479089) tested the packages in the opposite order. RC2 took 409.70 s to build the initial catalog against 321.88 s for RC1, a 27% increase. The [same measurements](reports/live-index/reverse-windows-x86_64.json) show 0.76 s for a new note on RC2 versus 15.76 s on RC1. Both pairs show a slower first import and faster live updates.

In an additional [local Windows run](reports/live-index/mixed-windows.json) using the same packaged service, the library contained 99,900 empty files and 100 generated Markdown documents with 2,000 indexed passages across 100 folders. Once the index was idle, the same three notes took 2.76 s, 0.88 s and 0.90 s to appear first by content and were also found by filename.

These timings describe new small notes in an idle library. A large existing text or photo index, a slow disk, a large document, OCR, a bulk import or a full rescan can take longer. The tests do not establish a five-second limit for every workload.

## Text indexing and memory

The comparison uses 118 documents with 11,280 passages. Each row pairs the two native packages on the same clean runner. Time runs from adding the folder until indexing finishes. Peak RSS is the largest sum of resident memory for the service and its children sampled every 50 ms during the workload, including searches. It can count shared pages twice and miss brief peaks. MB uses decimal units.

| Platform | Index time (s) | Time saved | Peak RSS (MB) | Memory saved |
| --- | ---: | ---: | ---: | ---: |
| Windows | 108.29 → 103.53 | 4.4% | 377.9 → 246.2 | 34.9% |
| macOS | 91.93 → 84.74 | 7.8% | 361.3 → 225.9 | 37.5% |
| Linux | 59.24 → 56.68 | 4.3% | 364.1 → 232.3 | 36.2% |

Text indexing keeps the reusable CPU memory arena and stops caching a separate allocation plan for each input shape. Available workers take whole batches from a shared queue. Each batch still comes from one file with the same boundaries and passage order. Read-ahead for plain text stays within 16 files and 256 KiB combined. Writes retain their original order.

| Platform | Index 512 notes (s) | Edit, rename and delete (s) | Append to a journal (s) | Warm text p95 (ms) |
| --- | ---: | ---: | ---: | ---: |
| Windows | 4.03 → 4.35 | 1.06 → 1.06 | 0.49 → 0.49 | 26.82 → 25.41 |
| macOS | 2.11 → 2.21 | 0.52 → 0.51 | 0.33 → 0.30 | 14.75 → 15.55 |
| Linux | 1.31 → 1.31 | 0.41 → 0.41 | 0.26 → 0.26 | 16.67 → 16.43 |

The edits and append timings include restarting the service and waiting for indexing to finish. Timing varies on hosted hardware. Each workload is a single paired run per platform. Small differences can reflect machine load, disk caches and polling.

The single Windows run took 0.32 s longer on 512 short notes. A separate [20-run Windows comparison](https://github.com/shaykashif/ShayFind/actions/runs/53035482984) alternated RC1, RC2, RC2, RC1 five times on the same files, using a fresh profile each time. [Median indexing times](reports/live-index/short-windows-x86_64.json) were 3.86 s for RC1 and 3.90 s for RC2.

## Search accuracy

The same 120 frozen development queries were used for the published beta, RC1 and RC2. Counts are correct first hits / correct hits in the first five. No holdout data was accessed or used for tuning.

| Platform | 0.1.0 beta | RC1 | RC2 | Same graph replay vs RC1 |
| --- | ---: | ---: | ---: | ---: |
| Windows | 98 / 114 | 98 / 114 | 98 / 114 | 120 of 120 |
| macOS | 98 / 114 | 98 / 114 | 98 / 114 | 120 of 120 |
| Linux | 98 / 114 | 98 / 114 | 98 / 114 | 120 of 120 |

File records, passages and vector bytes matched both controls on each platform. No previously correct top-one or top-five hit was lost. Approximate nearest-neighbor graphs built independently can change ordering. Replaying the same graph in each direction checks the full ranked responses independently of this variability. The short notes and journal also produced identical indexes after edits.

Full comparisons · [Windows](reports/live-index/report-windows-x86_64.json) · [macOS](reports/live-index/report-macos-arm64.json) · [Linux](reports/live-index/report-linux-x86_64.json)

## Reproduce

Use the [workflow](../../.github/workflows/native-release.yml) with the RC1 archives from the [previous build](https://github.com/shaykashif/ShayFind/actions/runs/53025551976) while they remain available. The [live test](posix/latency.py) accepts `--count 100000` and optionally `--dense`. The [paired test](posix/scale.py) also checks edits, renames, removals, protected names, populated folders, prefix siblings and single-writer ownership. The [text comparison](posix/release_compare.py) verifies the development fixture and runs the three services against separate temporary profiles. Python is used by the external test tools only.
