# ShayFind for Windows x64

Version 0.2.0-rc.1 · Unsigned release candidate

## Install

1. Download `ShayFind-native-windows-x86_64.zip` and its `.sha256` file from the same release. In PowerShell, run `Get-FileHash .\ShayFind-native-windows-x86_64.zip` and compare the SHA-256 value with the published checksum.
2. Use **Extract All** and keep the entire ShayFind folder together. Use a separate folder from any older installation.
3. Open **ShayFind.exe** on Windows with .NET Framework 4.8 or later. Windows may warn about the unsigned publisher. Verify the source and checksum before proceeding. Read the Microsoft runtime terms on first launch.

The desktop and Rust service include the core search model. You need neither Python nor a separate model download for text search.

## Search

Add the folders you want to search. Press **Ctrl + Alt + Space** to reopen ShayFind. If the shortcut is taken, try **Ctrl + Alt + F** or the tray icon. Click the pixel portrait to go home. Open the model manager for optional downloads and check `OPTIONAL-MODELS.txt` for their terms.

## Upgrades and removal

Choose **Exit** from the tray icon before replacing the app. This version uses `%LOCALAPPDATA%\ShayFind-NativeV3` for local data. The v0.1.0 beta keeps its own profile. If you are coming from that beta, add your folders again to build the new index.

To uninstall, exit ShayFind and delete the extracted folder. Keep the local data folder if you want to reuse this profile. Deleting it also removes the native preview's local index, settings and any model downloads stored there. Your original documents stay in their own folders.
