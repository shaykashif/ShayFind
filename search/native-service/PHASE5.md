# Phase 5 • ShayFind 0.2.0-rc.1

[Install and verify](../../RELEASE-CANDIDATE.md) · [SHA-256](reports/phase5/SHA256SUMS.txt) · [Package audit](reports/phase5/audit.json) · [Build logs](https://github.com/shaykashif/ShayFind/actions/runs/53025551976)

All nine [GitHub Actions jobs](https://github.com/shaykashif/ShayFind/actions/runs/53025551976) passed. The release candidate runs local text search without installing Python or downloading the model. Windows keeps the WPF desktop. Mac and Linux use the Rust desktop. All three use the same Rust indexing and search service.

## Results at a glance

These numbers refer to the exact [candidate packages](reports/phase5/SHA256SUMS.txt) from [8e4bd61](https://github.com/shaykashif/ShayFind/actions/runs/53025551976). Each percentage compares elapsed time with the previous Rust build on the same machine. All three fresh libraries matched both controls byte for byte for file records, passages and vectors.

| Platform | Less time for 11,280 passages | Less time for 100,000 filenames | New note searchable | Top 1 / top 5 of 120 |
| --- | ---: | ---: | ---: | ---: |
| Windows | 23.9% | 19.0% | 24.32 s | 98 / 114 |
| Mac | 20.1% | 33.8% | 1.13 s | 98 / 114 |
| Linux | 17.6% | 29.7% | 0.50 s | 98 / 114 |

The indexing speedup costs additional memory. The table below includes both peak resident memory and warm search times. On Windows, peak RSS rose from 165 MB to 376 MB. Linux rose from 217 MB to 364 MB and Mac from 354 MB to 365 MB. The development set measures text search only.

## Indexing

The first workload contains 118 files, 11,280 passages and 11,280 text embeddings. The second contains 512 short notes with one passage each. Each row compares the three programs on one fresh runner. Time starts when the service receives the folder and ends when it reports that indexing has finished. Lower is better.

| Fresh indexing in seconds | Beta | Prior Rust | Candidate | Time saved vs prior |
| --- | ---: | ---: | ---: | ---: |
| Windows · 118 files | 234.34 | 209.59 | 159.53 | 23.9% |
| Windows · 512 notes | 11.95 | 8.79 | 7.55 | 14.2% |
| Mac · 118 files | 172.93 | 165.45 | 132.24 | 20.1% |
| Mac · 512 notes | 7.71 | 4.86 | 3.14 | 35.5% |
| Linux · 118 files | 107.58 | 103.44 | 85.27 | 17.6% |
| Linux · 512 notes | 3.69 | 2.83 | 2.13 | 24.7% |

**What changed.** During a scan the service can use two MiniLM sessions, each with two inference threads, on hosts with at least three available CPUs. A single writer commits results in order. Short text files can be prepared in groups of up to 16. Each file keeps its original groups of up to 12 passages because changing a group's composition can change dynamic quantization. The optional multilingual encoder runs in a single session. The service releases indexing memory when the worker exits.

For plain-text edits the worker reuses vectors only for complete groups of 12 with identical text in the same positions. It recomputes partial tails. Changing language clears the text vectors. A rename gets a new file identity. The library permits one active service to avoid conflicting writes.

## Edits

These times include service startup and a rescan. All three services see the same files. The short-note test changes 64 files, renames one and deletes one. The journal starts with 113 passages, grows to 122, receives a change near the beginning and is shortened to 85. The test compares all records, passages and vector bytes after each step.

| Restart through idle in seconds | Beta | Prior Rust | Candidate | Time saved vs prior |
| --- | ---: | ---: | ---: | ---: |
| Windows · Notes | 4.953 | 1.811 | 1.605 | 11.4% |
| Windows · Append | 4.335 | 1.270 | 0.494 | 61.1% |
| Windows · Early edit | 4.397 | 1.324 | 0.545 | 58.9% |
| Windows · Shorten | 5.283 | 1.073 | 0.340 | 68.3% |
| Mac · Notes | 3.982 | 1.142 | 0.887 | 22.3% |
| Mac · Append | 3.305 | 1.359 | 0.373 | 72.5% |
| Mac · Early edit | 2.940 | 0.906 | 0.413 | 54.4% |
| Mac · Shorten | 3.119 | 0.843 | 0.286 | 66.0% |
| Linux · Notes | 1.250 | 0.562 | 0.513 | 8.8% |
| Linux · Append | 1.197 | 0.561 | 0.259 | 53.8% |
| Linux · Early edit | 1.200 | 0.562 | 0.308 | 45.1% |
| Linux · Shorten | 1.046 | 0.461 | 0.157 | 65.9% |

## Filename scale and new files

The previous Rust service runs first in the scale test. The test generates 100,000 empty files in 100 folders on each runner. Filename-only entries finish in the scan transaction. A partial database index keeps pending rows in processing order. The test checks the exact first hit for 101 filenames, then writes a text note while the service is running and waits until a content search returns it first. No manual rescan is requested. The last timing includes watcher delay, indexing and one query, with 50 ms polling. Creation and deletion of the 100,000 files are outside the timers.

| Platform | Index, prior → RC (s) | Name median, prior → RC (ms) | Name p95, prior → RC (ms) | New note, prior → RC (s) |
| --- | ---: | ---: | ---: | ---: |
| [Windows](reports/phase5/scale-windows-x86_64.json) | 300.99 → 243.80 | 0.64 → 0.62 | 0.73 → 0.73 | 47.92 → 24.32 |
| [Mac](reports/phase5/scale-macos-arm64.json) | 48.93 → 32.37 | 0.30 → 0.23 | 0.94 → 0.81 | 3.49 → 1.13 |
| [Linux](reports/phase5/scale-linux-x86_64.json) | 56.60 → 39.78 | 0.35 → 0.32 | 0.42 → 0.36 | 2.61 → 0.50 |

The earlier two successful Windows runs took 48.34 and 29.86 seconds to pick up the note because each event triggered a scan of all 100,000 files. The final worker can update small groups of changed files directly. It rechecks membership in a selected root and uses the same file eligibility checks as the normal scan. Renames, removals, ambiguous notifications, overflow and periodic reconciliation still use the full scanner. A separate test covers creating, editing, renaming and deleting files while the app runs, including a blocked filename.

Windows reached 24.32 seconds against 47.92 seconds for the prior service on the same runner. That meets the one-minute minimum but misses the five-second goal. Mac and Linux met the five-second goal. The hosted timer includes notification delivery, indexing and the first successful content query. It cannot attribute the remaining Windows delay to an individual step.

The latency table measures exact filename probes. It does not cover every prefix typed in the UI. A 100,000-name test does not establish capacity at one million files or ten million passages.

## Startup, memory and search

| Platform and service | Startup (ms) | First query (ms) | Warm median (ms) | Warm p95 (ms) | Peak RSS (MB) | Download (MB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [Windows](reports/phase5/report-windows-x86_64.json) · Beta | 550.7 | 1186.1 | 28.40 | 37.23 | 196.1 | 68.84 |
| [Windows](reports/phase5/report-windows-x86_64.json) · Prior Rust | 73.7 | 261.9 | 20.04 | 26.89 | 164.8 | — |
| [Windows](reports/phase5/report-windows-x86_64.json) · Candidate | 71.0 | 248.6 | 20.05 | 26.66 | 375.9 | 36.08 |
| [Mac](reports/phase5/report-macos-arm64.json) · Beta | 376.8 | 906.8 | 22.45 | 31.55 | 422.5 | 72.81 |
| [Mac](reports/phase5/report-macos-arm64.json) · Prior Rust | 28.0 | 154.1 | 14.17 | 19.81 | 353.7 | 39.89 |
| [Mac](reports/phase5/report-macos-arm64.json) · Candidate | 26.7 | 168.1 | 14.13 | 19.74 | 365.2 | 40.01 |
| [Linux](reports/phase5/report-linux-x86_64.json) · Beta | 123.2 | 311.3 | 18.87 | 24.50 | 290.8 | 17.15 |
| [Linux](reports/phase5/report-linux-x86_64.json) · Prior Rust | 9.7 | 151.5 | 12.43 | 17.55 | 216.7 | 40.77 |
| [Linux](reports/phase5/report-linux-x86_64.json) · Candidate | 9.1 | 146.1 | 12.18 | 17.38 | 363.8 | 40.84 |

Startup is the median of six alternating launches to service status with a fresh profile. The first query is separate from the remaining 119. RSS is the maximum summed resident memory of the service and child processes sampled every 50 ms throughout indexing and querying. It can double-count shared pages. Two inference sessions use more scratch memory during a scan. This measure excludes the desktop and cannot establish idle memory after indexing. MB uses decimal units.

The Linux beta archive also needs [runtime downloads](reports/phase4/beta-linux-downloads.json) of about 100.28 MB on a machine without Python. The native downloads include the text model, tokenizer, ONNX Runtime, PDFium, the recording adapter and notices. OCR, desktop system libraries and optional packs are separate. Windows uses a freshly compiled prior service inside the candidate folder, so it has no separate prior package size.

## Accuracy

The benchmark uses only the two frozen development lists, 120 queries in all, against hash-checked CPython 3.12.5 source files. No holdout data was read, evaluated or used for tuning. The ranking weights, text model, tokenizer, inference groups and graph settings stayed fixed. The reports compare ordered file metadata, passages and complete embedding bytes. The clean test fails on a newly lost first-place or top-five target against either control. Replaying an identical graph in both programs checks whether the complete response agrees, including order and snippets.

| Platform | Target first | Target in five | Same first file as prior | Same ordered five as prior | Identical full responses vs prior | Shared graph vs prior, both ways |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Windows | 98/120 | 114/120 | 120/120 | 116/120 | 102/120 | 120, 120 |
| Mac | 98/120 | 114/120 | 119/120 | 117/120 | 94/120 | 120, 120 |
| Linux | 98/120 | 114/120 | 120/120 | 118/120 | 92/120 | 120, 120 |

### All paired runs

Each row retains the initial graph build, including failures. Hits and losses are counts at rank one / within five. The last column gives the two additional candidate graph builds on the same stored embeddings. The CPU and speed vary across hosted machines, so compare within a row. The 118-file test always ran beta, prior Rust, then candidate. The short-note test reversed that order.

| Run | OS | Beta s | Prior s | RC s | Beta hits | Prior hits | RC hits | Lost vs beta | Lost vs prior | RC rebuild hits |
| --- | --- | ---: | ---: | ---: | --- | --- | --- | --- | --- | --- |
| [61d9582](https://github.com/shaykashif/ShayFind/actions/runs/52934993302) | Mac | 127.5 | 122.1 | 99.9 | 98/114 | 98/114 | 97/114 | 1/0 | 1/0 | 98/114, 98/114 |
| [61d9582](https://github.com/shaykashif/ShayFind/actions/runs/52934993302) | Linux | 74.8 | 73.4 | 56.8 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [712be16](https://github.com/shaykashif/ShayFind/actions/runs/52935660720) | Windows | 171.2 | 148.4 | 104.4 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [712be16](https://github.com/shaykashif/ShayFind/actions/runs/52935660720) | Mac | 190.5 | 168.1 | 129.6 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/113 |
| [712be16](https://github.com/shaykashif/ShayFind/actions/runs/52935660720) | Linux | 60.4 | 61.9 | 52.9 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [fadedf0](https://github.com/shaykashif/ShayFind/actions/runs/52936661004) | Windows | 214.5 | 226.6 | 161.1 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [fadedf0](https://github.com/shaykashif/ShayFind/actions/runs/52936661004) | Mac | 145.3 | 139.8 | 109.4 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [fadedf0](https://github.com/shaykashif/ShayFind/actions/runs/52936661004) | Linux | 77.0 | 74.3 | 58.0 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [70ab1f2](https://github.com/shaykashif/ShayFind/actions/runs/52937482900) | Windows | 128.9 | 128.7 | 93.6 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [70ab1f2](https://github.com/shaykashif/ShayFind/actions/runs/52937482900) | Mac | 113.3 | 118.0 | 92.8 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [70ab1f2](https://github.com/shaykashif/ShayFind/actions/runs/52937482900) | Linux | 105.1 | 104.3 | 85.4 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [8e4bd61](https://github.com/shaykashif/ShayFind/actions/runs/53025551976) | Windows | 234.3 | 209.6 | 159.5 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 97/114, 98/114 |
| [8e4bd61](https://github.com/shaykashif/ShayFind/actions/runs/53025551976) | Mac | 172.9 | 165.5 | 132.2 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |
| [8e4bd61](https://github.com/shaykashif/ShayFind/actions/runs/53025551976) | Linux | 107.6 | 103.4 | 85.3 | 98/114 | 98/114 | 98/114 | 0/0 | 0/0 | 98/114, 98/114 |

Independent approximate-neighbor graphs can differ because insertion is parallel. In the first Mac trial, the candidate lost one first-place target, the accuracy check failed and both subsequent rebuilds recovered it. On the packaged Windows build, the first of two extra graph rebuilds returned 97 first-place hits. The fresh index and second rebuild returned 98. All three retained 114 top-five targets. Same-graph replay matched all 120 responses in both directions for each control. That points to graph variation. It does not guarantee identical rankings across future independent indexes.

## Reproducing the checks

* [Native workflow](../../.github/workflows/native-release.yml) builds the packages on Windows x64, macOS 15 arm64 and Ubuntu 24.04 x86-64. Separate fresh jobs unpack them, restrict PATH for the desktop and search process, and check core search. The CI machines include developer tools. The tests do not require those tools in the application directory.
* [Release comparison](posix/release_compare.py) and [scale driver](posix/scale.py) run as external test programs. They use Python to drive the released beta and to observe the candidate. The release ZIPs and tarball contain no Python runtime or scripts. The exact [prior sources](https://github.com/shaykashif/ShayFind/tree/5c4606037f35a5f24a45c84a0d0b120d94ef4208) and [Mac and Linux controls](reports/phase4/SHA256SUMS.txt) are pinned. The workflow offers a beta-only POSIX comparison after the older Actions artifacts expire.
* Model checks exercise cancellation, verified installation of all four packs, photo and cross-language retrieval and a source quote selected by the assistant. Mac and Linux also exercise PDF text, OCR and media extraction. Installing packs uses the network. The tests do not measure packet traffic or video search accuracy across a labeled collection.
* The [first Windows job](https://github.com/shaykashif/ShayFind/actions/runs/52934993302) omitted a shared source directory when compiling the old control. The corrected job includes it. A cold Mac assistant call fell back to ordinary results around the original 18-second deadline. The release limits inference threads to available CPUs and allows 28 seconds within the broker's 35-second deadline. One intermediate Mac installer test hit a timestamp collision. The test fixture now uses an atomically created temporary directory.
* The packages have no verified publisher signature. See [native notices](NATIVE-NOTICES.txt), [optional pack terms](OPTIONAL-MODELS.txt) and the [upstream Apple SDK note](notices/objc2-SDK.txt). Keep optional runtimes separate from the core distribution.
