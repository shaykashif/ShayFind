# ShayFind 0.2.0-rc.3 • Live indexing and memory

[Installation](../../RELEASE-CANDIDATE.md) · [Checksums](reports/rc3/SHA256SUMS.txt) · [Package audit](reports/rc3/audit.json) · [Build and test run](https://github.com/shaykashif/ShayFind/actions/runs/53038871302) · [Source](https://github.com/shaykashif/ShayFind/tree/56145435263680c3d3ee414f8c9a388ec23527e0)

**All eight hosted Windows additions were searchable in 0.62–0.81 seconds** with 100,000 existing filenames. In the same-runner comparison the first new note went from 27.52 s to 0.79 s. The five-second test includes a successful content search.

## From saving a file to finding it

All 13 release checks passed. Each scale test starts with a fresh library of 100,000 empty .dat files. It checks 101 exact filename lookups, writes a small text note into an existing subfolder, then polls every 50 ms until the service is idle and a content query returns that note first. The tests run without a manual rescan. The repeated tests check the snippet and filename too. The first query starts the search process. Later queries reuse it.

| Windows x64 · separate clean runners | First note | Second note | Third note |
| --- | ---: | ---: | ---: |
| [RC1, 100 folders](reports/rc3/latency-baseline.json) | 15.61 s | 15.53 s | 15.48 s |
| [RC3, 100 folders](reports/rc3/latency-windows-x86_64.json) | 0.78 s | 0.62 s | 0.62 s |
| [RC3, one subfolder](reports/rc3/latency-dense.json) | 0.76 s | 0.62 s | 0.62 s |

Each row above ran on its own Windows machine. In the [RC1 trace](https://github.com/shaykashif/ShayFind/actions/runs/53031181155), the passage appeared in 0.46 s. A late notification about the parent folder started another update worker, keeping the service busy until 15.41 s.

RC3 recognizes the timestamp of a verified parent folder when its file just changed. It considers up to 64 recent parents and ignores entries older than three seconds. A new folder is still scanned, even if a notification also names one of its children. An independent folder hint now checks just that subtree. Renames, removals, missed notifications and ambiguous updates keep the full scan fallback.

The paired scale test uses 100 folders on each platform and runs RC1 before RC3 on the same machine. Creating and removing the test files is outside the timers. Each arrow shows RC1 → RC3.

| Platform | Index 100,000 filenames (s) | Warm filename p95 (ms) | New note searchable (s) |
| --- | ---: | ---: | ---: |
| Windows | 299.94 → 148.68 | 0.74 → 0.73 | 27.52 → 0.79 |
| macOS | 21.59 → 11.33 | 0.43 → 0.28 | 1.01 → 0.98 |
| Linux | 30.90 → 15.40 | 0.52 → 0.41 | 0.50 → 0.50 |

Scale reports · [Windows](reports/rc3/scale-windows-x86_64.json) · [macOS](reports/rc3/scale-macos-arm64.json) · [Linux](reports/rc3/scale-linux-x86_64.json)

## First-time indexing on Windows

The [earlier RC2 tests](https://github.com/shaykashif/ShayFind/blob/9b3b869bcf8f98349f893a1f56821ecf495fd5e7/search/native-service/LIVE-INDEX.md) found slower first imports in both run orders. On a new, empty root RC3 can skip storing a second set of every path and checking each name against a folder with no existing entries. It writes the first 200 entries promptly, then groups up to 2,048 at a time with a 1 MiB path budget. After an interrupted import, any existing rows trigger the full comparison. Live folder updates still keep a record of every path they visit.

Two separate Windows runners built fresh libraries from the same 100,000 filenames within each pair. These are the two orders, including the Windows measurement from the table above.

| Run order | RC1 build | RC3 build | RC1 new note | RC3 new note |
| --- | ---: | ---: | ---: | ---: |
| [RC1 first](reports/rc3/scale-windows-x86_64.json) | 299.94 s | 148.68 s | 27.52 s | 0.79 s |
| [RC3 first](reports/rc3/reverse-windows-x86_64.json) | 384.09 s | 201.78 s | 24.95 s | 0.81 s |

RC3 reduced the Windows filename import time by 50.4% in the first pair and 47.5% in the second. Peak RSS for these filename tests, including the live query, stayed close to 103 MB for both packages. The text indexing results below use a separate workload.

## Mixed Windows library

The [local Windows run](reports/rc3/mixed-windows.json) used the same package with 99,900 empty files and 100 generated Markdown documents with 2,000 indexed passages across 100 folders. Once the index was idle, the same three notes took 1.04 s, 0.68 s and 0.63 s to appear first by content and were also found by filename.

These timings describe new small notes in an idle library. A large existing text or photo index, a slow disk, a large document, OCR, a bulk import or a full rescan can take longer. The tests do not establish a five-second limit for every workload.

## Text indexing and memory

The comparison uses 118 documents with 11,280 passages. Each row pairs the two native packages on the same clean runner. Time runs from adding the folder until indexing finishes. Peak RSS is the largest sum of resident memory for the service and its children sampled every 50 ms during the workload, including searches. It can count shared pages twice and miss brief peaks. MB uses decimal units.

| Platform | Index time (s) | Index time change | Peak RSS (MB) | Memory saved |
| --- | ---: | ---: | ---: | ---: |
| Windows | 118.15 → 135.40 | 14.6% longer | 377.5 → 245.4 | 35.0% |
| macOS | 88.95 → 83.32 | 6.3% shorter | 358.5 → 235.3 | 34.4% |
| Linux | 87.24 → 85.87 | 1.6% shorter | 363.9 → 232.5 | 36.1% |

Text indexing keeps the reusable CPU memory arena and stops caching a separate allocation plan for each input shape. Available workers take whole batches from a shared queue. Each batch still comes from one file with the same boundaries and passage order. Read-ahead for plain text stays within 16 files and 256 KiB combined. Writes retain their original order.

| Platform | Index 512 notes (s) | Edit, rename and delete (s) | Append to a journal (s) | Warm text p95 (ms) |
| --- | ---: | ---: | ---: | ---: |
| Windows | 4.23 → 4.66 | 1.06 → 1.06 | 0.50 → 0.50 | 26.95 → 30.91 |
| macOS | 1.95 → 2.05 | 0.50 → 0.66 | 0.36 → 0.36 | 14.11 → 15.28 |
| Linux | 2.28 → 2.08 | 0.61 → 0.51 | 0.26 → 0.26 | 18.57 → 18.10 |

In this Windows run, the 118-document import was 17.26 s slower and peak memory fell by 132 MB. The edits and append timings include restarting the service and waiting for indexing to finish. Timing varies on hosted hardware. Each text workload is a single paired run per platform. Small differences can reflect machine load, disk caches and polling.

### Repeated Windows text imports

The [repeat tests](https://github.com/shaykashif/ShayFind/actions/runs/53041498116) used two more Windows machines. [One](reports/rc3/pairs-rc1.json) ran RC1, RC3, RC3, RC1. [The other](reports/rc3/pairs-rc3.json) ran the reverse. Each trial used a fresh profile. The table gives the median of five runs per package, including the original comparison above. These are descriptive medians across shared runners.

| Windows workload | RC1 | RC3 | Change |
| --- | ---: | ---: | ---: |
| 11,280 passages | 95.46 s | 100.57 s | 5.4% higher |
| Peak RSS for that workload | 377.8 MB | 245.5 MB | 35.0% lower |
| 512 individual notes | 3.80 s | 5.10 s | 34.1% higher |

## Search accuracy

The same 120 frozen development queries were used for the published beta, RC1 and RC3. Counts are correct first hits / correct hits in the first five. No holdout data was accessed or used for tuning.

| Platform | 0.1.0 beta | RC1 | RC3 | Same graph replay vs RC1 |
| --- | ---: | ---: | ---: | ---: |
| Windows | 98 / 114 | 98 / 114 | 98 / 114 | 120 of 120 |
| macOS | 98 / 114 | 98 / 114 | 98 / 114 | 120 of 120 |
| Linux | 98 / 114 | 98 / 114 | 98 / 114 | 120 of 120 |

File records, passages and vector bytes matched both controls on each platform. No previously correct top-one or top-five hit was lost. Approximate nearest-neighbor graphs built independently can change ordering. Replaying the same graph in each direction checks the full ranked responses independently of this variability. The short notes and journal also produced identical indexes after edits.

Full comparisons · [Windows](reports/rc3/report-windows-x86_64.json) · [macOS](reports/rc3/report-macos-arm64.json) · [Linux](reports/rc3/report-linux-x86_64.json)

## Reproduce

Use the [workflow](../../.github/workflows/native-release.yml) with the RC1 archives from the [previous build](https://github.com/shaykashif/ShayFind/actions/runs/53025551976) while they remain available. The [live test](posix/latency.py) accepts `--count 100000` and optionally `--dense`. The [paired test](posix/scale.py) also checks edits, renames, removals, protected names, populated folders, prefix siblings and single-writer ownership. The [text comparison](posix/release_compare.py) verifies the development fixture and runs the three services against separate temporary profiles. Python is used by the external test tools only.
