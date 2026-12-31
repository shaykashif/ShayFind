# Install ShayFind v0.2.0 Beta

[Windows](#windows-x64) · [macOS](#macos-on-apple-silicon) · [Linux](#linux-x86-64) · [Upgrade](#upgrading) · [First search](#your-first-search)

Choose one package from the [official GitHub release](https://github.com/shaykashif/ShayFind/releases/tag/v0.2.0-beta). The app includes the Rust service, PDF reader and English search model. You can index and search text offline without installing Python or downloading another model.

| Computer | App archive | Checksum file |
| --- | --- | --- |
| Windows x64 with .NET Framework 4.8 or newer | [Windows ZIP](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/ShayFind-native-windows-x86_64.zip) | [Windows SHA-256](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/ShayFind-native-windows-x86_64.zip.sha256) |
| Apple Silicon with macOS 14 or newer | [Mac ZIP](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/ShayFind-native-macos-arm64.zip) | [Mac SHA-256](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/ShayFind-native-macos-arm64.zip.sha256) |
| Linux x86-64, tested on Ubuntu 24.04 | [Linux tarball](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/ShayFind-native-linux-x86_64.tar.gz) | [Linux SHA-256](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/ShayFind-native-linux-x86_64.tar.gz.sha256) |

**Unsigned beta.** Windows may show an unknown publisher warning. The Mac app has a local ad hoc signature and no Apple Developer ID signature or notarization. Your computer may block it. Follow your device policy and leave system security protections enabled.

## Verify the download

Save the archive and its matching `.sha256` file in the same directory. Open PowerShell or Terminal there. Keep the filenames as downloaded. Use the commands for your platform below **before** opening the app.

If verification fails, stop and download the files again from the release page. You can also compare the entire 64-character SHA-256 value with [SHA256SUMS.txt](https://github.com/shaykashif/ShayFind/releases/download/v0.2.0-beta/SHA256SUMS.txt). A match confirms that the file agrees with the published checksum. It does not authenticate the publisher.

## Windows x64

```powershell
$file = 'ShayFind-native-windows-x86_64.zip'
$expected = ((Get-Content -LiteralPath "$file.sha256" -Raw).Trim() -split '\s+')[0]
if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $expected) {
    throw 'Checksum mismatch. Stop here.'
}
Write-Output 'Checksum verified'
```

1. Right-click the verified ZIP and choose **Extract All**. Pick a new folder and keep all the files together.
2. Open the extracted **ShayFind** folder and launch **ShayFind.exe**. Read the Microsoft runtime terms on first launch.
3. Press **Ctrl+Alt+Space** to bring the app back. If the shortcut is already in use, try **Ctrl+Alt+F** or use the tray icon. To quit completely, choose **Exit** in the tray.

## macOS on Apple Silicon

```sh
shasum -a 256 -c ShayFind-native-macos-arm64.zip.sha256
```

1. Wait for `OK`, then double-click the ZIP in Finder and move **ShayFind.app** to Applications.
2. Open **ShayFind**. If Gatekeeper blocks the app, review [Apple’s guidance on safely opening apps](https://support.apple.com/en-us/102445). Only proceed if you trust the source and your device permits it.
3. Set a library passphrase on first use. Grant access only to the folders you want to index.

## Linux x86-64

Use a graphical X11 or XWayland session with Mesa or equivalent graphics libraries, OpenSSL 3 and xdg-utils. Install Zenity or KDialog to use the graphical folder chooser, or paste a folder path. The optional Assistant requires libgomp1 on Ubuntu.

In a fresh directory containing the archive and its checksum, run

```sh
sha256sum -c ShayFind-native-linux-x86_64.tar.gz.sha256
```

After the check prints `OK`, extract and run the app from that directory.

```sh
tar -xzf ShayFind-native-linux-x86_64.tar.gz
./ShayFind/ShayFind
```

Keep the extracted folder together. Set a library passphrase on first use.

## Upgrading

Close ShayFind before switching versions. Back up your existing profile with the app closed. Keep the old application and its data until you are happy with the new installation.

- **From v0.1.0 Beta** — v0.2.0 uses a separate library. Add your folders again and let the new app index them. Install optional models from **Models** if you need them.
- **From a native v0.2.0 preview** — the app reuses your native profile. Run one copy of ShayFind at a time.

## Your first search

1. On Mac and Linux, use at least 10 characters for a new library passphrase. Keep it somewhere safe. There is no recovery service.
2. Add a local folder. Try a filename first. Once indexing finishes, type a phrase or description and press **Enter** to open a match.
3. Click the pixel portrait to return home. Open **Models** for optional photo, recording, multilingual and assistant downloads. These downloads contact the upstream providers. Search and inference run locally.
4. For scanned pages, install Tesseract with English data. Text PDFs work without it. Check the quoted source when using answers.

## Local data and removal

| Platform | Native library |
| --- | --- |
| Windows | `%LOCALAPPDATA%\ShayFind-NativeV3` |
| macOS | `~/Library/Application Support/ShayFind-NativeV4` |
| Linux | `~/.local/share/ShayFind-NativeV4` |

To uninstall, quit ShayFind and remove its application folder or Mac app bundle. Keep the library if you want to retain your settings, index and model downloads. Your original files stay in the folders you chose.

ShayFind uses the [MIT license](https://github.com/shaykashif/ShayFind/blob/v0.2.0-beta/LICENSE). The packages include third-party licenses and separate model terms. To [report an issue](https://github.com/shaykashif/ShayFind/issues), share your OS, app version and steps to reproduce using fictional files. Leave out personal documents, database contents, passphrases and keys.
