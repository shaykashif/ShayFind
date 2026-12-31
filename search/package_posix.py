"""Create one small source archive for Mac arm64 and Linux x86-64."""
import argparse
import gzip
import io
from pathlib import Path
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from package_windows import models, RUNTIME, copy
from release.notices import write
import posix_deps
import prepare_text


def build(output):
    output = output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists():
        raise FileExistsError(output)
    with tempfile.TemporaryDirectory(prefix="shayfind-port-") as tmp:
        root = Path(tmp) / "ShayFind"
        for name in [*RUNTIME, "check_port", "portable", "posix_deps", "unix_local"]:
            if name != "pack_sources":
                copy(HERE / (name + ".py"), root / "search" / (name + ".py"))
        for name in ("file_rank.json", "pack_models.json", "posix_wheels.json", "desktop/Brand.png"):
            copy(HERE / name, root / "search" / name)
        for platform in ("linux-x86_64", "macos-arm64"):
            lock = posix_deps.requirements(platform)
            posix_deps.wheels("photos", platform)
            copy(lock, root / "search" / lock.name)
        copy(HERE / "release/PORTABLE.txt", root / "README.txt")
        copy(HERE.parent / "LICENSE", root / "LICENSE")
        copy(HERE / "release/OPTIONAL-MODELS.txt", root / "OPTIONAL-MODELS.txt")
        launcher = (HERE / "ShayFind.command").read_text("utf8")
        for name in ("ShayFind.command", "ShayFind.sh"):
            (root / name).write_text(launcher, encoding="utf8", newline="\n")
        models(root)
        index = write(root, source=True)
        with index.open("a", encoding="utf8", newline="\n") as f:
            f.write("""
Separately installed runtimes
-----------------------------
If needed, the launcher downloads a verified standalone build of Python.
https://github.com/astral-sh/python-build-standalone
The CPython distribution has its own LICENSE and dependency notices.
https://docs.python.org/3.12/license.html
See search/requirements-*.txt for exact core package sources. Installed
wheel licenses, metadata and third-party notices are inside the private
runtime under env/lib/python3.12/site-packages/*.dist-info/.

SQLCipher Community Edition by Zetetic LLC, with OpenSSL.
https://www.zetetic.net/sqlcipher/license/
https://www.openssl.org/
See licenses/SQLCipher.txt and licenses/OpenSSL.txt.
pypdfium2 © 2026 geisserml <geisserml@gmail.com> (Apache-2.0 OR BSD-3-Clause).
https://pypdfium2.readthedocs.io/en/stable/readme.html#licensing
This software is based in part on the work of the Independent JPEG Group.
This software is based in part on the work of the FreeType Team (https://freetype.org/).
""")
        for name in ("SQLCipher.txt", "OpenSSL.txt"):
            copy(HERE / "release/texts" / name, root / "licenses" / name)
        # No local path, owner, mode, timestamps or other workstation metadata.
        with output.open("xb") as stream, gzip.GzipFile(
            filename="", mode="wb", fileobj=stream, mtime=0
        ) as compressed, tarfile.open(mode="w", fileobj=compressed) as archive:
            for file in sorted(root.rglob("*")):
                if not file.is_file():
                    continue
                b = file.read_bytes()
                info = tarfile.TarInfo(file.relative_to(root.parent).as_posix())
                info.mode = 0o755 if file.suffix in (".command", ".sh") else 0o644
                info.size = len(b)
                archive.addfile(info, io.BytesIO(b))
    if output.stat().st_size > 100_000_000:
        raise ValueError("Source download exceeds 100 MB")
    digest = prepare_text.digest(output)
    output.with_suffix(output.suffix + ".sha256").write_text(f"{digest}  {output.name}\n", "ascii", newline="\n")
    print(f"{output.name}  {output.stat().st_size / 1e6:.1f} MB  SHA256 {digest}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    build(parser.parse_args().output)
