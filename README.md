<p align="center"><img src="search/desktop/Brand.png" width="88" alt="ShayFind pixel portrait"></p>

<h1 align="center">ShayFind</h1>
<p align="center"><strong>For everyone who has ever saved a file as <code>final_FINAL_v7.pdf</code>.</strong></p>
<p align="center"><a href="https://github.com/shaykashif/ShayFind/releases/tag/v0.2.0-beta">Download v0.2.0 Beta</a> · <a href="#install-the-beta">Install</a> · <a href="#how-fast">Benchmarks</a> · <a href="https://github.com/shaykashif/ShayFind/issues">Report a bug</a></p>

<p align="center">Search local files by name or description on Windows, macOS and Linux.<br><strong>v0.2.0 Beta</strong> ships with a Rust search engine and an offline English text model. No Python required.</p>

![Windows demo of searching for a cabin by the lake, finding Cedar Cove.pdf and looking up Friday's 4 pm check-in on page two](docs/shayfind.gif)

## What do you remember?

| You remember… | Try this |
| --- | --- |
| The trip, somewhere near a lake | Type `cabin by the lake` in **Files** on Windows or **Search** on Mac and Linux. |
| A check-in time buried in a PDF | Ask `When can we check in?` in **Answers** on Windows or **Questions** on Mac and Linux. Read the source passage and page number. |
| A yellow kayak at sunset | Add **Photos** from **Models** and describe the picture. |
| The meeting where someone mentioned a deadline | Add **Recordings** and search for the words you heard. Look for the timestamp. |

**Your files stay on your computer.** Choose which folders to index. ShayFind stores an encrypted local catalog and runs searches and model inference on your machine. Text search works without a chatbot. Install extra models only when you want them.

## How fast?

### ⚡ Warm filename lookups

The Rust beta was **12.7× faster than Windows Search** and **6.1× faster than Spotlight** at the median. We timed each search from sending a prefix like `quartz0317` to receiving the matching filename.

| Platform | ShayFind median | System search median | Speedup |
| --- | ---: | ---: | ---: |
| Windows 11 | **1.16 ms** | Windows Search · 14.82 ms | **12.7×** |
| macOS on Apple Silicon | **0.37 ms** | Spotlight · 2.28 ms | **6.1×** |

Every provider found the right file on **1,200 of 1,200** timed requests per platform. We repeated 200 prefixes across six passes over 500 synthetic files. The Mac test used [Spotlight, the search service behind Finder](https://developer.apple.com/library/archive/documentation/Carbon/Conceptual/MetadataIntro/Concepts/HowDoesItWork.html). Timings exclude indexing, AI search and time to display results in any app. [See the methodology and raw timings](docs/performance.md).

### Indexing and search accuracy

⚡ **New notes were searchable in 0.62–0.81 seconds** with 100,000 filenames already indexed. Across eight Windows tests on clean GitHub runners, we timed each small text file from saving it until a content search returned it first.

| Windows benchmark | v0.2.0 RC1 | v0.2.0 Beta |
| --- | ---: | ---: |
| Index 100,000 filenames | 225.24–340.76 s | **131.21–137.48 s** |
| Peak memory during text indexing and search | 378 MB | **247 MB** |
| Index 11,280 passages | 93.15 s | **90.78 s** |
| Index 512 short notes | 3.38 s | **2.61 s** |

The filename tests used empty files and ran in both orders. Other rows show medians of five runs per build. Peak memory fell **35%**. Mean indexing time for the larger text test was nearly unchanged at 91.75 s for RC1 and 92.05 s for the beta. On a separate Windows library with 100,000 files and 2,000 indexed passages, three new notes took **0.64–0.83 seconds**.

On Windows, macOS and Linux, the beta ranked the right file first on **98 of 120** frozen development queries and in the top five on **114 of 120**. [See measurements for all three platforms](docs/v0.2.0-benchmarks.md).

## Install the beta

| Your computer | Download | After verifying the archive |
| --- | --- | --- |
| Windows x64 | [Windows ZIP · 36.09 MB](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/ShayFind-native-windows-x86_64.zip) | Choose **Extract All** and open **ShayFind.exe**. |
| macOS 14+ on Apple Silicon | [Mac ZIP · 40.02 MB](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/ShayFind-native-macos-arm64.zip) | Unzip, move **ShayFind.app** to Applications and open it. |
| Linux x86-64 | [Linux archive · 40.86 MB](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/ShayFind-native-linux-x86_64.tar.gz) | Extract the archive and run `./ShayFind/ShayFind`. |

**Unsigned beta.** Verify your archive against [SHA256SUMS.txt](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/SHA256SUMS.txt) before opening it. Windows may warn about an unknown publisher. The Mac app has only an ad hoc signature and no Apple notarization. Gatekeeper may block it. See the [installation guide](INSTALL.md) for verification commands, system requirements and update instructions.

**Coming from v0.1.0?** This beta uses a separate library. Add your folders again and let ShayFind build the new index. On Mac and Linux, save your library passphrase somewhere safe. There is no recovery service.

### Your first search

Choose a local folder. Names appear first. Once the contents are indexed, type a few words you remember and press **Enter** to open a match. Click the pixel portrait to go home. On Windows, **Ctrl+Alt+Space** brings search back.

## Under the hood

The Rust service handles indexing and search on all three platforms. Windows uses a WPF desktop. Mac and Linux use a Rust desktop. The packages include English MiniLM and a PDF reader. For scanned pages, install Tesseract with English data.

[Build and test workflow](.github/workflows/native-release.yml) · [Beta test run](https://github.com/shaykashif/ShayFind/actions/runs/53046405752) · [Windows packaging](search/native-service/windows/package.ps1) · [Mac and Linux packaging](search/native-service/posix/package.sh)

Found a weird result? Share your OS, what you searched for and what you expected. Use made-up filenames and remove personal details before [opening an issue](https://github.com/shaykashif/ShayFind/issues).

## License

ShayFind is part of the free and open-source ShayTools suite. The original app code uses the [MIT license](LICENSE). Third-party software, models and data keep their respective licenses. See the bundled notices, [Windows runtime terms](search/release/WINDOWS-RUNTIME.txt) and [optional model credits](search/native-service/OPTIONAL-MODELS.txt).
