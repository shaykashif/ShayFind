# ShayFind 0.2.0-beta for macOS and Linux

This unsigned beta uses an encrypted library separate from v0.1.0. If you used v0.1.0, add your folders again to build the new index. Existing native preview users can reuse their native profile. Close the old app before starting this one. When creating a new library, choose a passphrase of at least 10 characters and keep it somewhere safe. It cannot be recovered.

* On Apple Silicon with macOS 14 or newer, unpack the ZIP, move ShayFind.app to Applications and open it. The app has a local ad hoc signature only. It has no Developer ID signature or notarization. Verify the archive and source and follow your device policy if macOS blocks the app.
* On x86-64 Linux, extract the tarball and run `./ShayFind/ShayFind` from the destination directory. Keep the files together. The tested target is Ubuntu 24.04 with a graphical desktop, Mesa or equivalent graphics libraries, OpenSSL 3 and xdg-utils. The X11 keyboard bridge ships with the app. Install zenity or kdialog for the Browse dialog, or paste or drop a path.
* Install Tesseract with English data to read scans. On Ubuntu use `sudo apt install tesseract-ocr` and on macOS use `brew install tesseract`. Text PDFs do not require OCR.
* Open Models to review optional downloads. On Ubuntu, the Assistant needs libgomp1. A download contacts upstream providers. Searches and inference run locally. In Folders, choose Multilingual after installing Languages. Click the pixel portrait to return home. Use arrow keys and Enter to open a result.

The app stores data in `~/Library/Application Support/ShayFind-NativeV4` on macOS or `~/.local/share/ShayFind-NativeV4` on Linux. Removing a folder from the search library does not delete your documents. See the licenses folder for component notices. No Python installation is required.
