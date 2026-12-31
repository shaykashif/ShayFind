<p align="center"><img src="search/desktop/Brand.png" width="88" alt="ShayFind pixel portrait"></p>

<h1 align="center">ShayFind</h1>
<p align="center"><strong>For everyone who has ever saved a file as <code>final_FINAL_v7.pdf</code>.</strong></p>
<p align="center"><a href="https://github.com/shaykashif/ShayFind/releases/tag/v0.1.0-beta">Download v0.1.0 Beta</a> · <a href="#install-the-beta">Install</a> · <a href="docs/performance.md">Benchmarks</a> · <a href="https://github.com/shaykashif/ShayFind/issues">Report a bug</a></p>

> **Testing the Python-free release?** [Get 0.2.0-rc.3](RELEASE-CANDIDATE.md) for Windows, Apple Silicon and Linux. See [live indexing, memory and accuracy](search/native-service/LIVE-INDEX.md). The downloads below are for the published beta.

![Windows demo of searching for a cabin by the lake, finding Cedar Cove.pdf and looking up Friday's 4 pm check-in on page two](docs/shayfind.gif)

## What do you remember?

| You remember… | Try this |
| --- | --- |
| The trip, somewhere near a lake | Type `cabin by the lake` in **Files**. |
| A check-in time buried in a PDF | Ask `When can we check in?` in **Answers** on Windows or **Questions** on Mac and Linux. Read the source passage and page number. |
| A yellow kayak at sunset | Add **Photos** from **Models** and describe the picture. |
| The meeting where someone mentioned a deadline | Add **Recordings** and search for the words you heard. Look for the timestamp. |

**Your files stay on your computer.** Choose which folders to index. ShayFind stores an encrypted local catalog and runs searches and model inference on your machine. Text search works without a chatbot. Install extra models only when you want them.

## How fast?

⚡ **About 15× faster than Windows Search** on median filename lookups across 200 queries and 500 indexed files on Windows 11.

| Filename search | Median time |
| --- | ---: |
| **ShayFind** (in-process) | **0.76 ms** |
| Windows Search (via OLE DB) | 11.22 ms |

We timed warm lookups only. Indexing and UI time are excluded. [See how we tested](docs/performance.md).

## Install the beta

| Your computer | Download | What's inside |
| --- | --- | --- |
| Windows 11 x64 | [Windows ZIP · 68.8 MB](https://github.com/shaykashif/ShayFind/releases/download/v0.1.0-beta/ShayFind-Windows-x64.zip) | Portable desktop app with its runtime |
| macOS 14+ on Apple Silicon | [Mac ZIP · 72.8 MB](https://github.com/shaykashif/ShayFind/releases/download/v0.1.0-beta/ShayFind-macOS-arm64.zip) | Self-contained ShayFind.app |
| Linux x86-64 | [Linux archive · 17.1 MB](https://github.com/shaykashif/ShayFind/releases/download/v0.1.0-beta/ShayFind-Linux-x86_64.tar.gz) | Launcher with a one-time online setup |

**Unsigned beta.** Windows may show a SmartScreen warning. The Mac app has an ad hoc test signature only, with no Developer ID or Apple notarization. Gatekeeper may block it. Check the source and only open software you trust. Follow [Apple’s guidance](https://support.apple.com/en-us/102445) and your device policy. Leave system protections enabled.

### Check your download

Get [SHA256SUMS.txt](https://github.com/shaykashif/ShayFind/releases/download/v0.1.0-beta/SHA256SUMS.txt) and your platform archive from this release. Run the matching command from your downloads folder and compare the entire hash with the line for your filename, ignoring capitalization. Stop if they differ. A checksum detects a changed download. It cannot establish publisher identity.

| Platform | Command |
| --- | --- |
| Windows PowerShell | `(Get-FileHash .\ShayFind-Windows-x64.zip -Algorithm SHA256).Hash` |
| Mac Terminal | `shasum -a 256 ShayFind-macOS-arm64.zip` |
| Linux Terminal | `sha256sum ShayFind-Linux-x86_64.tar.gz` |

### Windows

Right-click the ZIP, choose **Extract All**, then open **ShayFind.exe** inside the extracted ShayFind folder. Keep all files together. Review the runtime terms on first launch. Press **Ctrl+Alt+Space** to bring search back. Check the title bar for the shortcut if another app already uses it.

### Mac

Double-click the ZIP in Finder. Drag **ShayFind.app** to Applications and open it. This build requires an M-series Mac. It includes the search runtime and model. Allow access to the folders you choose when macOS asks.

### Linux

Use a graphical session with X11 or XWayland, glibc 2.28+, curl, tar, CA certificates, Tk libraries and xdg-utils. We tested Ubuntu 24.04. In a fresh folder containing the archive, run

```sh
tar -xzf ShayFind-Linux-x86_64.tar.gz
cd ShayFind
./ShayFind.sh
```

Keep the extracted folder. The launcher downloads verified dependencies on first run. Budget about 117 MB total including the archive if it also needs Python. Later launches work offline. For a setup check, run `./ShayFind.sh --check`.

### Your first search

On Mac and Linux, create a library passphrase of at least ten characters and store it safely. There is no recovery option. These builds use standard desktop controls. The glass interface, tray and global shortcut are Windows features.

Choose **Add a folder** and start with a small local folder. Names appear first. Give the index time to read the contents, then type a few words you remember. Select a match and press **Enter**. Open **Models** for optional photo, recording, language and assistant downloads.

## Under the hood

[![Windows, Mac and Linux checks](https://github.com/shaykashif/ShayFind/actions/workflows/validate.yml/badge.svg)](https://github.com/shaykashif/ShayFind/actions/workflows/validate.yml) [![Mac app](https://github.com/shaykashif/ShayFind/actions/workflows/mac.yml/badge.svg)](https://github.com/shaykashif/ShayFind/actions/workflows/mac.yml)

- **Windows** · Use Python 3.12, uv and the .NET 10 SDK. Run `python -I search/build.py --install --test` to provision the development models and run the tests.
- **Mac and Linux** · Run `python3.12 search/prepare_text.py mini` followed by `sh search/ShayFind.command --check`. Omit `--check` to open the desktop.
- [Build and usage guide](search/README.md) · [Launcher details](search/release/PORTABLE.txt) · [Mac app workflow](.github/workflows/mac.yml) · [Signing guide](SIGNING.md)

Found a weird result? Share your OS, what you searched for and what you expected. Use made-up filenames and remove personal details before [opening an issue](https://github.com/shaykashif/ShayFind/issues).

## License

ShayFind is part of the free and open-source ShayTools suite. The original app code uses the [MIT license](LICENSE). Third-party software, models and data keep their respective licenses. See the bundled notices, [Windows runtime terms](search/release/WINDOWS-RUNTIME.txt) and [optional model credits](search/release/OPTIONAL-MODELS.txt).
