# ShayFind Phase 4

The preview adds a Rust desktop, service, text and media indexer, model installer and query workers for Apple Silicon and x86-64 Linux. See [installation instructions](posix/README.md) and [archive checksums](reports/phase4/SHA256SUMS.txt). It has a separate profile, so people coming from the beta must add folders again.

* [Source ref](https://github.com/shaykashif/ShayFind/tree/f4a327f3478a3449c7b29aeb36b0020396318a61) and [hosted builds and tests](https://github.com/shaykashif/ShayFind/actions/runs/52931950591)
* [macOS results](reports/phase4/report-macos-arm64.json) and [Linux results](reports/phase4/report-linux-x86_64.json)
* [Package audit](reports/phase4/audit.json) and [Linux beta setup payloads](reports/phase4/beta-linux-downloads.json)

## Downloads

| Target | Beta archive | Beta on a fresh machine | Native archive |
| --- | ---: | ---: | ---: |
| macOS arm64 | 72.81 MB | 72.81 MB | 39.89 MB |
| Linux x86-64 | 17.15 MB | 117.42 MB | 40.77 MB |

The Linux beta bootstraps its runtime. Its 16 SHA-verified wheels add 69.27 MB, plus 31.01 MB for standalone CPython if a suitable interpreter is missing. These are compressed payload bytes, excluding protocol overhead, desktop system libraries, OCR and optional packs. macOS ships the interpreter in the beta ZIP. The native downloads contain neither a Python interpreter nor application scripts. Each includes MiniLM, its tokenizer, ONNX Runtime, PDFium, the Whisper adapter and license notices. The model and tokenizer match the beta byte for byte.

## Hosted comparison with v0.1.0 Beta

All six [jobs](https://github.com/shaykashif/ShayFind/actions/runs/52931950591) passed. On both operating systems, service startup took about one eleventh as long and warm queries were faster. Indexing took 10% longer on Mac and was essentially unchanged on Linux. Both platforms returned the same first file for every development query in the final paired run. The expected target stayed at rank one for 98 queries and within the first five for 114.

Each row compares the original beta to the native service on a single fresh runner. Lower time and memory values are better. MB uses decimal units.

| Metric | Mac beta | Mac Rust | Linux beta | Linux Rust |
| --- | ---: | ---: | ---: | ---: |
| Service ready, median of six (ms) | 227.0 | 19.7 | 118.8 | 10.6 |
| Index 118 files (s) | 124.0 | 136.4 | 188.0 | 187.9 |
| First result (ms) | 661.0 | 172.7 | 389.4 | 183.4 |
| Warm median (ms) | 19.66 | 11.67 | 24.53 | 16.84 |
| Warm p95 (ms) | 29.51 | 17.04 | 31.49 | 23.41 |
| Peak sampled RSS (MB) | 424.6 | 367.4 | 310.1 | 237.0 |
| Correct first result out of 120 | 98 | 98 | 98 | 98 |
| Correct in first five out of 120 | 114 | 114 | 114 | 114 |

## Variation across hosted machines

These medians use the three hosted comparisons with the released platform workers, including the last run. Each comparison ran the same development workload on a newly provisioned machine. The intermediate builds changed packaging and optional pack setup. They used the same text ranking and embedding code.

| Target | Index, beta → Rust (s) | Warm median, beta → Rust (ms) | Peak RSS, beta → Rust (MB) |
| --- | ---: | ---: | ---: |
| Mac | 147.8 → 145.2 | 25.2 → 11.7 | 424.6 → 358.4 |
| Linux | 109.5 → 109.3 | 21.9 → 15.0 | 310.1 → 214.3 |

## Accuracy and reproducibility

Each library contained the same 118 files and 11,280 passages. The ordered database records, passage contents and embedding bytes matched. The following counts use all 120 development queries. The holdout was neither read nor used for tuning. The ranking weights, model, graph settings and development query set stayed fixed.

| Target | Independent builds with the same first file | Same ordered top five | Identical full responses | Target losses at rank 1 / 5 |
| --- | ---: | ---: | ---: | ---: |
| Mac | 120 | 112 | 83 | 0 / 0 |
| Linux | 120 | 116 | 94 | 0 / 0 |

The approximate nearest-neighbor index uses parallel insertions. The first measured build and two extra rebuilds per engine allow direct comparison of this variation. In each replay the other engine uses the same graph. All other catalog data, queries and weights stay fixed.

| Platform | Graph built by | First-place counts | Top-five counts | Exact matches after graph exchange |
| --- | --- | --- | --- | --- |
| Mac | Beta | 98, 98, 98 | 114, 114, 114 | 120, 120, 120 |
| Mac | Rust | 98, 98, 98 | 114, 114, 114 | 120, 120, 120 |
| Linux | Beta | 98, 98, 98 | 114, 114, 114 | 120, 120, 120 |
| Linux | Rust | 98, 98, 98 | 114, 114, 114 | 120, 120, 120 |

## Earlier checks

The [initial Mac control](reports/phase4/first-mac-core.json) used the shared POSIX server with the pinned Python environment. It scored 99 first-place hits against 98 for Rust and 114 top-five hits for both. The no-loss check failed on this pair. Exchanging the graphs reproduced all 120 original responses in each direction. Subsequent Mac comparisons use the published app’s own worker and embedded interpreter. Independent graph builds can still change a rank.

| Previous trial | Index seconds, beta → Rust | Warm median milliseconds, beta → Rust | Top 1, beta → Rust | Top 5, beta → Rust |
| --- | ---: | ---: | ---: | ---: |
| [Mac, first release worker](reports/phase4/second-report-macos-arm64.json) | 161.0 → 181.5 | 25.25 → 15.34 | 98 → 98 | 114 → 114 |
| [Mac, repeated graphs](reports/phase4/third-report-macos-arm64.json) | 147.8 → 145.2 | 30.58 → 11.23 | 98 → 98 | 114 → 114 |
| [Linux, first clean pass](reports/phase4/second-report-linux-x86_64.json) | 109.5 → 109.3 | 20.54 → 14.03 | 98 → 98 | 114 → 114 |
| [Linux, repeated graphs](reports/phase4/third-report-linux-x86_64.json) | 100.5 → 97.0 | 21.89 → 15.02 | 98 → 98 | 114 → 114 |
| [Local WSL, concurrent build](reports/phase4/wsl-first.json) | 115.2 → 94.7 | 36.20 → 18.20 | 98 → 98 | 114 → 114 |
| [Local WSL, repeat](reports/phase4/wsl.json) | 79.4 → 89.1 | 20.52 → 15.92 | 98 → 98 | 114 → 114 |

These earlier observations include prerelease builds. The first WSL run shared CPU time with Windows compilation. WSL used the beta setup’s standalone CPython 3.12.16 interpreter and the same digest-verified 3.12.5 text corpus. Indexing differences varied by run, including a slower local Rust run and a slower Mac run. The more consistent benefits were smaller resident memory use and lower query latency.

## How the comparison works

The clean jobs download the GitHub artifacts on new hosted runners, verify SHA-256, then launch the desktop with an empty executable search path before checkout. On Linux, Xvfb runs the desktop with software rendering. The Mac job verifies the ad hoc signature. These are preview builds, without Developer ID signing or notarization. A real user may still see Gatekeeper prompts.

[Offline tests](posix/smoke.py) check the encrypted library, wrong passphrases, directory restrictions and symlinks, file changes and renames, search filters, semantic matches, source passages, PDF text, suggestions and process cleanup. [Integration tests](posix/models.py) use separate runners and generated inputs. Tesseract and a speech synthesizer are test dependencies for OCR and transcription. No user files are needed.

[The comparison](posix/compare.py) runs the published macOS worker inside the verified release bundle. Linux runs the published server and hash-pinned dependencies with CPython 3.12.5. The test driver runs outside both applications. The Python file fixture contains only standard-library source, read as text. The frozen file manifest, development labels, and ranking weights are verified before measurements. The holdout is absent from the branch and workflow.

The first status measurement starts immediately before process creation. Six trials per engine alternate order. Each uses an empty profile and an already derived session key. It excludes passphrase derivation and drawing the window. Full indexing uses one fresh library for each version on the same host, beta first, from adding the folder until idle, polled at 50 ms. The first semantic query includes reader startup. Warm latency covers the remaining 119 queries. Memory is sampled every 50 ms as the sum of resident bytes across the service and its children through indexing and search. Shared mappings can be counted more than once. The UI and test driver are excluded. Hosted timings are individual observations and can vary with processor allocation, file caching and runner load.

## Reproduce

Use a fresh checkout of the [tested branch](https://github.com/shaykashif/ShayFind/tree/phase4/native-posix) on the target architecture. Install a recent stable Rust toolchain, a C++17 compiler, CMake, Perl, Python 3.12 for staging, curl and unzip. Ubuntu builds use libssl-dev, a configured Ubuntu archive and dpkg-deb. macOS builds use Xcode command line tools and system CommonCrypto. In normal use, the installer contacts providers only for the models selected by the user. The integration job explicitly downloads all four packs on disposable runners.

```sh
cd search/native-service
out=$(mktemp -d)
bash posix/package.sh "$out"
cd "$out"
shasum -a 256 -c *.sha256
```

See [the workflow](https://github.com/shaykashif/ShayFind/blob/f4a327f3478a3449c7b29aeb36b0020396318a61/.github/workflows/native-posix.yml) for exact dependency installation, package verification and test commands. All repeated graph builds and exchanges operate on temporary encrypted catalogs.
