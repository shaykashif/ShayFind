# ShayFind 0.2.0-rc.4

> **Archived preview.** For v0.2.0 Beta, use the [installation guide](INSTALL.md) and [published downloads](https://github.com/shaykashif/ShayFind/releases/tag/v0.2.0-beta). The checksums below apply only to RC4.

Search by filename or describe what you remember. Text search works offline as soon as you add a folder and the app indexes it. The desktop packages include the Rust search service, English MiniLM model, PDF reader and local database. No Python installation or first-run runtime download is needed.

**This is an unsigned release candidate.** Windows may show a publisher warning. macOS uses a local ad hoc signature and has no Apple Developer ID signature or notarization. Gatekeeper may block the app. Verify the source and checksum, follow your device policy and leave system protections enabled.

Windows now skips redundant folder notifications after a file changes. RC4 groups writes during first imports and short document indexing. Text indexing uses less peak memory and keeps the same model. Existing native users can retain their index.

## Choose a download

| Platform | Archive | Size |
| --- | --- | ---: |
| Windows x64 | `ShayFind-native-windows-x86_64.zip` | 36.09 MB |
| macOS 14 or later on Apple Silicon | `ShayFind-native-macos-arm64.zip` | 40.02 MB |
| Linux x86-64, tested on Ubuntu 24.04 | `ShayFind-native-linux-x86_64.tar.gz` | 40.86 MB |

[Build and test run](https://github.com/shaykashif/ShayFind/actions/runs/53043097229) · [Checksums](https://github.com/shaykashif/ShayFind/blob/perf/live-index/search/native-service/reports/rc4/SHA256SUMS.txt) · [Benchmark details](https://github.com/shaykashif/ShayFind/blob/perf/live-index/search/native-service/LIVE-INDEX.md)

For an Actions download, sign in to GitHub and choose the artifact called `native-` followed by your platform. Unzip the outer artifact once to get the archive listed above and its checksum. Actions artifacts are temporary.

## Verify and install

Compare the entire hash printed by your platform's command with the corresponding entry in `SHA256SUMS.txt`. Stop if it differs. A matching hash verifies the bytes against that list. It does not identify the publisher.

### Windows

```powershell
(Get-FileHash .\ShayFind-native-windows-x86_64.zip -Algorithm SHA256).Hash
```

Choose **Extract All**, keep the folder together and open **ShayFind.exe**. The Windows desktop uses .NET Framework 4.8 or later. Read the runtime terms before continuing. Use **Ctrl+Alt+Space** or the tray icon to reopen search. Choose **Exit** in the tray before updating.

### Mac

```sh
shasum -a 256 ShayFind-native-macos-arm64.zip
```

Double-click the ZIP and move **ShayFind.app** to Applications. If you already have an older copy there, keep the candidate in its own folder. Open it and grant access only to the folders you want to search. See [Apple's guidance on opening apps](https://support.apple.com/en-us/102445) for publisher warnings.

### Linux

```sh
sha256sum ShayFind-native-linux-x86_64.tar.gz
```

In a fresh directory containing the verified archive, run

```sh
tar -xzf ShayFind-native-linux-x86_64.tar.gz
./ShayFind/ShayFind
```

Use an X11 or XWayland desktop with Mesa or equivalent graphics libraries, OpenSSL 3 and xdg-utils. For the folder chooser, install Zenity or KDialog. You can also paste a folder path. The optional Assistant needs libgomp1.

## Start searching

1. Choose your local folders. On Mac and Linux, save your new passphrase somewhere safe. There is no recovery service.
2. Let indexing finish. Try a filename, a phrase or a description. Use the pixel portrait to go home.
3. Open **Models** for optional photo, recording, multilingual and assistant downloads. These contact the upstream providers when requested. The Assistant selects text from your own files. Check the source before relying on the answer.
4. For scanned documents, install Tesseract with English data. Text PDFs work without it.

## Updating and removing

The 0.1.0 beta has a separate library. If you used the beta, leave it installed while testing and add your folders again in the candidate. Returning native preview users reuse their existing native profile. Back up that profile with the app closed before testing. Run only one copy against a library at a time.

| Platform | Native profile |
| --- | --- |
| Windows | `%LOCALAPPDATA%\ShayFind-NativeV3` |
| Mac | `~/Library/Application Support/ShayFind-NativeV4` |
| Linux | `~/.local/share/ShayFind-NativeV4` |

To uninstall, exit the app and remove its extracted folder or app bundle. Keep the native profile to preserve your index, settings and optional downloads. Your documents stay in the folders you selected.

ShayFind is MIT licensed. The package includes third-party notices, component licenses and separate terms for optional models. [Report issues](https://github.com/shaykashif/ShayFind/issues) with your OS, app version and steps to reproduce. Please use fictional filenames and exclude personal files, keys, database contents and passphrases.
