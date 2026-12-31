# ShayFind

[![Windows and Mac checks](https://github.com/shaykashif/ShayFind/actions/workflows/validate.yml/badge.svg)](https://github.com/shaykashif/ShayFind/actions/workflows/validate.yml)

Find a document by what you remember about it, search photos by description, or ask a question and see the relevant passage in your files. ShayFind indexes only folders you choose. Searches, indexing and inference run on your computer.

## Try the release candidates

These test builds lack publisher signatures. Review the source and verify the SHA-256 sidecar before running a download.

For a self-contained **ShayFind.app** on Apple Silicon (macOS 14+), download the test artifact from a successful [Mac build](https://github.com/shaykashif/ShayFind/actions/workflows/mac.yml). Extract both ZIPs and drag the app into Applications. It has an ad hoc signature only. Gatekeeper may block it until a [signed and notarized release](SIGNING.md) is available.

| Platform | Download | First launch |
| --- | --- | --- |
| Windows 11 x64 | [Core ZIP](https://github.com/shaykashif/ShayFind/raw/refs/heads/main/runs/ShayFind-Core-Windows-x64.zip) · [SHA-256](runs/ShayFind-Core-Windows-x64.zip.sha256) | Extract the entire folder, open ShayFind.exe and review the runtime terms. |
| Apple Silicon macOS 14+ and Linux x86-64 | [Launcher archive](https://github.com/shaykashif/ShayFind/raw/refs/heads/main/runs/ShayFind-Core-macOS-Linux.tar.gz) · [SHA-256](runs/ShayFind-Core-macOS-Linux.tar.gz.sha256) | Extract the folder. Open ShayFind.command on Mac or run ./ShayFind.sh in a Linux desktop terminal. |

Windows and the self-contained Mac app include their runtimes. The Mac and Linux launcher archive installs verified dependencies on first launch. Mac and Linux use a separate Tk interface and require a passphrase for the encrypted index. Save your passphrase somewhere safe.

Choose **Add a folder**, then try a filename or a sentence. **Questions** shows passages with sources. Use **Models** for optional photo, recording, language and assistant downloads. Click the portrait to go Home.

## Build from source

- Windows developers can run `python -I search/build.py --install --test` with Python 3.12, uv and the .NET 10 SDK. This provisions the development models.
- Mac and Linux developers can run `python3.12 search/prepare_text.py mini` followed by `sh search/ShayFind.command --check`. Omit `--check` to open the desktop.
- See the [build guide](search/README.md) and [portable setup instructions](search/release/PORTABLE.txt). Private evaluation data and personal libraries are excluded.

## License

ShayFind is part of the free and open-source ShayTools suite. The original application code is [MIT licensed](LICENSE). Third-party software, models and data retain their respective licenses. See the bundled notices, [Windows runtime terms](search/release/WINDOWS-RUNTIME.txt) and [optional model credits](search/release/OPTIONAL-MODELS.txt).
