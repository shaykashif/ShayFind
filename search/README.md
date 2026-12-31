# ShayFind

ShayFind indexes only the local folders you choose. The Windows app and the macOS and Linux launchers share the same search service, local ranking, encrypted library and optional models. ShayType has separate shortcuts, processes, data and models.

Click the pixel portrait to return to **Files** and clear the search. The Windows keyboard shortcut is **Alt+Home**. Indexing and active downloads continue in the background.

## macOS and Linux

Extract the complete `ShayFind-Core-macOS-Linux.tar.gz` folder. On macOS 14 or later with Apple Silicon use `ShayFind.command`. On Linux x86-64 with glibc 2.28 or later use `./ShayFind.sh` from a graphical desktop session. The first run needs internet access to install verified dependencies in your own account. Later launches work offline. [Setup, system requirements and checks](release/PORTABLE.txt) include the first-run download totals.

Create a library passphrase and keep it safe. This version uses SQLCipher with a passphrase-derived key. The public salt stays with the catalog under `~/Library/Application Support/ShayFind` or `~/.local/share/ShayFind`. The key travels only through private local pipes. There is no passphrase recovery. These desktop builds use Tk with the same pixel portrait, search, Questions, related files, folder management and optional downloads. They use normal desktop window controls. The tray, global shortcut, timed VLC opening and glass effects are Windows-specific. Tesseract is optional for OCR.

Build the archive with `python -I -B search/package_posix.py --output runs/ShayFind-Core-macOS-Linux.tar.gz` after provisioning MiniLM. Run `./ShayFind.sh --check` or `./ShayFind.command --check` in the extracted folder. These commands test disposable libraries and include a hidden desktop check.

## Windows

1. For the portable Windows x64 build, extract the entire ZIP to a short local path and open **ShayFind.exe** inside the extracted folder. For the development build, open [ShayFind.exe](desktop/bin/Release/net10.0-windows/ShayFind.exe) in this project. Keep the app, Python runtime and model folders together.
2. Select **Add a folder**. Start with one local folder. Names appear first. Reading each document, picture and recording can take longer.
3. Search by part of a name, words you remember, or a description. Use the arrow keys and **Enter** to open a result. **Ctrl+Enter** selects it in Explorer. A page number identifies the matching page in a document. Opening a document uses the viewer's usual starting page. For timed hits, ShayFind starts VLC at the match if installed in Program Files. Other players can start at the beginning.
4. **Escape** hides the window. **Ctrl+Alt+Space** toggles it, with **Ctrl+Alt+F** as the fallback. The title bar shows the available shortcut. You can also click the pixel portrait in the notification area. **X** or **Exit** in the tray menu stops the app and indexing. There is no startup task.

Use **Glass** in the title bar to choose **Frosted**, **Transparent** or **Solid**. Transparent shows the desktop directly through a tint. Both Transparent and Solid skip desktop sampling. High contrast and disabled Windows **Transparency effects** force a solid background on launch.

Frosted blends blurred colors from the area behind the active search window. The Windows Magnification API supplies pixels while the window is visible and active. ShayFind reduces them to color grids of at most 120 × 80 in memory. Moving or resizing the window temporarily switches to direct transparency. Switching away, minimizing or hiding the window clears the blur. ShayFind never saves, indexes or transmits these samples.

The interface respects the Windows animation setting. After 20 seconds hidden, the search window unloads unless a download is active. The tray and folder watcher remain available. The first full search after unloading can take longer while the local models reload.

## Optional models

The Windows core ZIP includes English MiniLM, local ranking, document readers, OCR for common formats using Windows, and Answers with source passages. Under **Models**, select **Download** for the features you need. The title bar shows progress if you leave the panel. You can cancel or retry. Downloads are separate from offline search.

| Pack | Download | Adds |
| --- | ---: | --- |
| Photos | 159.2 MB | CLIP ViT-B/32 description and example searches, RAW and HEIF support, and photo metadata |
| Recordings | 232.6 MB | Whisper base transcription, speaker labels, video decoding and video OCR. Install Photos too for visual scene search. |
| Languages | 135.4 MB | Multilingual MiniLM. Choose **Folders → Multilingual** after installing. |
| Assistant | 1.15 GB | Qwen 2.5 1.5B and a CPU runtime for **Pick best quote** and **Refine name** |

After core setup, only the **Download** action contacts the model and package hosts. It uses pinned HTTPS sources at Hugging Face, PyPI and GitHub, checks sizes and SHA-256 hashes, and installs into `%LOCALAPPDATA%\ShayFind\packs`. An incomplete download never becomes active. The installer uses a temporary folder and removes its working files on cancellation, failure or success. The search service picks up each successful installation without a restart. It queues files that were waiting on the new pack. Development builds also recognize bundled models already in the project.

The table shows Windows sizes. This version replaces the old research-only visual encoder. Upgrade users should download **Photos** again. Old visual vectors are discarded on upgrade, and compatible photo embeddings are generated when the pack is active. The app preserves the original photos and the previous downloaded pack directory. See [optional model terms](release/OPTIONAL-MODELS.txt).

## Examples

| What you want | How to find it |
| --- | --- |
| A presentation from a previous March | `pitch deck from last March` |
| A specific document type | `type:pdf travel expenses` |
| A date interval | `after:2026-03-01 before:2026-04-01` |
| A specific moment | `type:video sunset over water` or a phrase you remember hearing |
| A picture from a description | In **Files**, try `a sailboat on blue water`. Use `type:image a red apple with a green leaf` to limit matches to pictures. |
| Similar photos or clips | Drop a local file on the window or use the picture button. An example outside the library is read for this search only. |
| An answer with sources | In **Answers**, ask a question such as “When is the project due?” Read up to three matching passages and press **Enter** to open a source. With the optional assistant, **Pick best quote** selects an exact quote. Check the source to confirm that it answers the question. |
| Versions, copies and exports | Select a result, then **Related files & name**. Look for matching hashes, similar filenames and content. **Copy** copies the suggested name. The optional assistant adds **Refine name**. |

Dates use the file's last modification time, in local time. The starting date is included. The ending date is excluded. Other type filters include `type:image`, `type:audio`, `type:code`, `type:presentation` and `type:docx`. The calendar and natural-language filter phrases are English.

Under **Folders**, select **Multilingual** for a mixed-language library. This rebuilds text embeddings from the stored passages while filenames and full-text search stay available. **English** uses the smaller MiniLM model and was more accurate on this project's English development searches. Windows OCR uses installed profile languages. Speech transcription uses multilingual Whisper base. Speaker numbers are approximate and local to a single recording.

English searches use a small, locally fitted ranking model. It compares up to 50 files using the matching passages, filenames, headings, identifiers and likely type of file. For example, include “raw measurements” to look for the table that accompanies a report, or “instructions” to look for a usage guide. The final pass puts more weight on direct matches when ordering the first five results. The model ships with the app. It requires no training on your folders.

## Files and privacy

- The library starts empty. Removing a folder clears its indexed paths, passages, thumbnails, embeddings, affected graph segments and learned preferences. Source files stay in place. ShayFind has no move, rename or delete action for originals.
- On Windows the SQLCipher database lives in `%LOCALAPPDATA%\ShayFind\catalog.db`. Its random key is protected with current-user Windows DPAPI in the same directory. Keep both files private. Encryption protects stored data. Programs running as the same Windows user can still access it.
- File changes trigger updates. A full check also runs on startup, on **Rescan**, and periodically. Files with unchanged size and modification time are skipped. Changed files are hashed before expensive extraction. A change that preserves both size and timestamp can be missed.
- The scanner excludes hidden, system, dependency, common credential, executable and shortcut paths. On Windows it avoids network drives, junctions, symlinks, reparse points and cloud placeholders. The macOS and Linux versions reject symlinks, special files and common system paths. Linux checks the mount type and macOS restricts normal selection to the home tree. This also excludes some locally hydrated cloud folders. Name filters cannot detect every sensitive file. Select folders accordingly.
- Only deliberate opens influence ranking. The encrypted library stores counts by file and a digest of the normalized query. **Clear learning** removes them. The app keeps recent queries in memory. Opening a result launches a local viewer, which has its own privacy and network settings.
- The app communicates over private pipes. Runtime inference loads local assets. The optional installer runs as a separate process. It receives a pack identifier and has no access to the search pipe. File text cannot initiate tool calls. The optional Qwen helper returns a quote number or words for a proposed name. If it cannot select a quote, ShayFind reports no answer or keeps the source passages available.

## Coverage and practical limits

With the relevant packs installed, the app extracts plain text and code, PDF text and scans, modern Word, Excel and PowerPoint files, OpenDocument files, screenshots, common camera formats including RAW, audio and video. Detection and quality vary by codec, OCR language and camera. Text and code readers use the first 8 MiB of UTF-8 or BOM-marked UTF-16 input. Unsupported and unreadable files can still appear by name. Protected documents require an accessible copy.

The app stores camera metadata, reads previews where available, and samples video for scene changes twice a second with a five-second refresh for long shots. It uses word timings and the closest available scene for preview. Results show the strongest moment per file. No face recognition or cloud search is included.

Large first indexing runs can be CPU- and disk-intensive. At 65,536 vectors in a search category, ShayFind starts grouping similar passages into encrypted blocks. It uses HNSW to find likely blocks, searches their 8-bit vectors and checks the finalists against the original floats. Broad keyword searches also use a bounded candidate set at scale. Both choices trade some recall for speed. See the benchmark results in the development checkout before relying on it for a large library.

## Rebuild

On the prepared computer, run the offline build from the ShayTools root in PowerShell.

~~~powershell
python -I search/build.py --test
~~~

For a new checkout use Windows x64 with Python 3.12, uv, .NET 10 SDK with Windows Desktop and Windows OCR. The following command uses the network for initial package and checksum-pinned model setup, then builds the app. Add `--comparison` for optional benchmark models.

~~~powershell
python -I search/build.py --install --test
~~~

The developer setup provisions the full search test environment. The core distribution includes only English search by default. Add `--assistant` to the install command for **Pick best quote** and **Refine name**. This adds about 1.16 GB of installed Qwen weights and inference libraries. To check those installed components and run the optional tests offline, run `python -I search/build.py --assistant --test`. A regular build leaves previously installed models alone.

The Python environment is isolated in `.search-env`. [Pinned packages](requirements.txt), [text models](prepare_text.py), [media models](prepare_media.py) and [Qwen and llama.cpp setup](prepare_assistant.py) list the exact artifacts. Downloaded files stay under ignored project directories.

## Build and check the Windows x64 core

This target uses .NET Framework 4.8, [included with Windows 11](https://learn.microsoft.com/en-us/dotnet/framework/get-started/system-requirements). It bundles an isolated Python 3.12 runtime. The first SDK build may need to restore Microsoft packages. Use a fresh output ZIP name for each build. The packager takes Microsoft.VC145.CRT from Visual Studio 2026 Community MSVC 14.51.36231 or `SHAYFIND_VC_REDIST`. The exact hashes and attribution files are checked against `release/inventory.json`.

~~~powershell
dotnet build search/desktop/ShayFind.csproj -c Release -p:ShayFindLegacy=true --artifacts-path runs/core-build
.\.search-env\Scripts\python.exe -I -B search/package_windows.py --desktop runs/core-build/bin/ShayFind/release --output runs/ShayFind-Core-Windows-x64.zip
python -I -B search/check_package.py runs/ShayFind-Core-Windows-x64.zip
~~~

Only run the package check on your own trusted builds. It extracts and runs the packaged app with a temporary profile. Add `--download-tests` to install all four packs in that disposable profile and test cancellation, search, and activation. Add `--cached-models` with that option to reuse previously downloaded model files and the llama.cpp archive. This still downloads the optional Python wheels. The normal check does not require network access.

The unsigned archives have a separate distribution review in the development checkout. It covers component licenses, changes, run results, platform differences, signing and release checks. Use **Models → Licenses** and **Model terms** in the packaged builds to read the notices.
