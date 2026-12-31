# ShayFind native preview for macOS and Linux

This preview keeps an independent encrypted library. Your beta profile and installed models stay in place. Pick a new passphrase, add selected local folders and allow indexing to finish before comparing results. Keep your passphrase somewhere safe. It cannot be recovered.

* On Apple Silicon with macOS 14 or newer, unpack the ZIP, move ShayFind.app to Applications and open it. The preview has a local ad hoc signature only. It has no Developer ID signature or notarization. Verify the archive and source before allowing it in Privacy & Security.
* On x86-64 Linux, extract the tarball and run `./ShayFind/ShayFind` from the destination directory. Keep the files together. The tested target is Ubuntu 24.04 with a graphical desktop, Mesa or equivalent graphics libraries, OpenSSL 3 and xdg-utils. The X11 keyboard bridge ships with the app. Install zenity or kdialog for the Browse dialog, or paste or drop a path.
* Install Tesseract with English data to read scans. On Ubuntu use `sudo apt install tesseract-ocr` and on macOS use `brew install tesseract`. Text PDFs do not require OCR.
* Open Models to review optional downloads. On Ubuntu, the Assistant needs libgomp1. A download contacts upstream providers. Searches and inference run locally. In Folders, choose Multilingual after installing Languages. Click the pixel portrait to return home. Use arrow keys and Enter to open a result.

The preview stores data in `~/Library/Application Support/ShayFind-NativeV4` on macOS or `~/.local/share/ShayFind-NativeV4` on Linux. Removing a folder from the search library does not delete your documents. See the licenses folder for component notices. The original beta notices describe the source of the bundled assets. Python, Tk and a virtual environment are absent from this build.
