"""Unpack and verify a trusted core ZIP. --download-tests also exercises optional setup."""

import os
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from release import check_runtime, notices


def verify(archive, downloads=False):
    checksum = archive.with_suffix(archive.suffix + ".sha256")
    if checksum.exists():
        with archive.open("rb") as source:
            if hashlib.file_digest(source, "sha256").hexdigest() != checksum.read_text("ascii").split()[0]:
                raise ValueError("Archive SHA-256 mismatch")
    if archive.stat().st_size >= 100_000_000 or check_runtime.check(archive):
        raise ValueError("Core size or native dependency check failed")
    with tempfile.TemporaryDirectory(prefix="ShayFind Trial ") as staging:
        home = Path(staging).resolve() / "ShayFind"
        with ZipFile(archive) as bundle:
            files = bundle.namelist()
            if len(files) != len(set(f.casefold() for f in files)):
                raise ValueError("Duplicate paths in package")
            for item in files:
                path = Path(item)
                if (
                    not item.startswith("ShayFind/")
                    or path.is_absolute()
                    or ".." in path.parts
                    or path.suffix.lower() in {".gguf", ".pdb", ".db", ".pth", ".pyc"}
                    or item.startswith("ShayFind/models/search/assistant/")
                    or any(name in item.casefold() for name in ("pymupdf", "/fitz/", "mobileclip"))
                ):
                    raise ValueError(f"Unexpected archive entry {item}")
            print(f"{len(files)} files, {sum(f.file_size for f in bundle.infolist()) / 1e6:.2f} MB extracted")
            bundle.extractall(staging)  # ZipFile checks CRCs while reading.
        original = {f.name: f.read_bytes() for f in (home / "licenses").iterdir() if f.is_file()}
        existing = (home / notices.INDEX).read_bytes()
        if (home / "LICENSE").read_text("utf8") != (notices.HERE.parents[1] / "LICENSE").read_text("utf8"):
            raise ValueError("Application license mismatch")
        if (home / "WINDOWS-RUNTIME.txt").read_bytes() != (notices.HERE / "WINDOWS-RUNTIME.txt").read_bytes():
            raise ValueError("Runtime conditions changed")
        if not (home / "OPTIONAL-MODELS.txt").is_file() or notices.write(home).read_bytes() != existing:
            raise ValueError("License inventory mismatch")
        if original != {f.name: f.read_bytes() for f in (home / "licenses").iterdir() if f.is_file()}:
            raise ValueError("Missing or outdated license supplements")
        print("Third-party notices and binary inventory verified")
        osdir = os.environ["SystemRoot"]
        env = dict(
            os.environ,
            PATH=osdir + "\\System32;" + osdir,
            DOTNET_MULTILEVEL_LOOKUP="0",
            DOTNET_ROOT=str(home / "no-system-dotnet"),
            SHAYFIND_TEST_HOME=str(Path(staging) / "state"),
        )

        def run(*args):
            result = subprocess.run(args, cwd=home, env=env, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT, timeout=900,
                                    creationflags=subprocess.CREATE_NO_WINDOW)
            if result.stdout:
                print(result.stdout.decode("utf-8", errors="replace").rstrip())
            result.check_returncode()

        if not (home / "coreclr.dll").is_file():
            env.pop("DOTNET_ROOT")
        if any(path.name != "mini" for path in (home / "models/search").iterdir()):
            raise ValueError("Unexpected optional models in core")
        if "--first-run" in sys.argv:
            run(Path(osdir) / "System32/WindowsPowerShell/v1.0/powershell.exe", "-NoProfile",
                "-NonInteractive", "-ExecutionPolicy", "RemoteSigned", "-File",
                Path(__file__).resolve().parent / "release/check_first_run.ps1")
        for mode in ("--self-test", "--test-service"):
            run(home / "ShayFind.exe", mode)
            print(mode, "passed")
        if downloads:
            subprocess.run([home / "python/python.exe", "-I", "-B", "-u",
                            Path(__file__).resolve().with_name("check_downloads.py"),
                            *(["--cached-models"] if "--cached-models" in sys.argv else [])],
                           cwd=home, env=env, timeout=1200, check=True)
        run(home / "python/python.exe", "-I", "-B", "-c", """
import pathlib, runpy, sys
root = pathlib.Path.cwd().resolve()
assert all(pathlib.Path(p).resolve().is_relative_to(root) for p in sys.path), sys.path
sys.path.insert(0, str(root / "search"))
import assistant_local, media, server
assert assistant_local._available() == ("--installed" in sys.argv)
assert root in pathlib.Path(server.__file__).resolve().parents
from semantic import Encoder
import packs
for model in (["mini", "multi"] if packs.has_pack("languages") else ["mini"]):
    assert Encoder(model).embed(["An example sentence."]).shape[0] == 1
script = sys.argv.pop()
sys.argv = [script, "-v"]
runpy.run_path(script, run_name="__main__")
""", *(["--installed"] if downloads else []), Path(__file__).resolve().with_name("test_media.py"))


if __name__ == "__main__":
    verify(Path(sys.argv[1]).resolve(), "--download-tests" in sys.argv[2:])
