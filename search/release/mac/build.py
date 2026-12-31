"""Build the offline arm64 application from the same pinned inputs as the portable release."""
from pathlib import Path
import hashlib
import os
import platform
import plistlib
import shutil
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
PYTHON = ("https://github.com/astral-sh/python-build-standalone/releases/download/20261215/"
          "cpython-3.12.16%2B20261215-aarch64-apple-darwin-install_only_stripped.tar.gz")
DIGEST = "608715a9847420a9928bdf8d2fb8138b85fdd688880a5f957c25513160597255"


def run(*args):
    subprocess.run(args, check=True)


def verify(path, expected):
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise ValueError(f"Checksum mismatch for {path.name}")


def build(output, work):
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise SystemExit("Build on Apple Silicon.")
    contents = output / "ShayFind.app/Contents"
    mac = contents / "MacOS"
    mac.mkdir(parents=True)
    res = contents / "Resources"
    bundle = ROOT / "runs/ShayFind-Core-macOS-Linux.tar.gz"
    verify(bundle, Path(str(bundle) + ".sha256").read_text().split()[0])
    with tarfile.open(bundle) as archive:
        for member in archive:
            if not member.isfile():
                raise ValueError("Expected regular files in launcher archive")
            rel = Path(member.name).relative_to("ShayFind")
            if ".." in rel.parts or rel.is_absolute():
                raise ValueError("Unexpected resource path")
            if rel.suffix in (".command", ".sh") or rel.name.startswith("requirements-linux"):
                continue
            if rel.parts[0] == "search":
                source, packaged = (ROOT / rel).read_bytes(), archive.extractfile(member).read()
                if rel.suffix in {".json", ".txt", ".py"}:
                    source, packaged = (b.replace(b"\r\n", b"\n") for b in (source, packaged))
                if source != packaged:
                    raise ValueError(f"Stale launcher resource {rel}")
            if rel.name == "README.txt":
                continue
            dest = res / rel
            dest.parent.mkdir(exist_ok=True, parents=True)
            dest.write_bytes(archive.extractfile(member).read())
    if (res / "LICENSE").read_bytes() != (ROOT / "LICENSE").read_bytes():
        raise ValueError("Application license mismatch")

    py_archive = work / "python.tgz"
    run("curl", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--retry", "3", PYTHON, "-o", py_archive)
    verify(py_archive, DIGEST)
    run("tar", "-xzf", py_archive, "-C", work)
    base = work / "python"
    python = base / "bin/python3.12"
    runtime = res / "runtime"
    lib = runtime / "lib"
    stdlib = lib / "python3.12"
    omit = shutil.ignore_patterns("*.a", "*.pyc", "__pycache__", "site-packages", "ensurepip",
                                  "idlelib", "turtledemo", "test", "tests", "config-3.12-*")
    shutil.copytree(base / "lib", lib, ignore=omit)
    lock = subprocess.check_output([python, "-I", "-B", res / "search/posix_deps.py"], text=True).strip()
    run(python, "-I", "-B", "-m", "pip", "--isolated", "--disable-pip-version-check", "install",
        "--no-index", "--no-cache-dir", "--no-deps", "--require-hashes", "--only-binary=:all:",
        "--no-compile", "--target", stdlib / "site-packages", "-r", lock, "--quiet")
    scripts = stdlib / "site-packages/bin"
    if scripts.exists():
        shutil.rmtree(scripts)
    for cache in runtime.rglob("__pycache__"):
        shutil.rmtree(cache)
    for path in runtime.rglob("direct_url.json"):
        path.unlink()
    notices = res / "THIRD-PARTY-NOTICES.txt"
    body = notices.read_text().split("Separately installed runtimes")[0]
    body = body.replace("This source distribution does not include Python or third-party runtime packages.",
                        "The application includes a subset of CPython 3.12.16 and pinned macOS binary wheels.")
    notices.write_text(body + (HERE / "runtime.txt").read_text())
    shutil.copytree(HERE / "licenses", res / "licenses/python")
    for name in ("tokenizers-dependencies.txt", "pybind11.txt", "utf8-range.txt", "MPL-2.0.txt"):
        shutil.copyfile(HERE.parent / "texts" / name, res / "licenses" / name)
    iconset = work / "ShayFind.iconset"
    iconset.mkdir()
    for points in (16, 32, 128, 256, 512):
        for multiple, suffix in [(1, ""), (2, "@2x")]:
            n = str(points * multiple)
            run("sips", "-z", n, n, res / "search/desktop/Brand.png", "--out",
                iconset / f"icon_{points}x{points}{suffix}.png")
    run("iconutil", "-c", "icns", iconset, "-o", res / "ShayFind.icns")
    with (contents / "Info.plist").open("wb") as stream:
        plistlib.dump(dict(CFBundleIdentifier="io.github.shaykashif.ShayFind",
            CFBundleName="ShayFind", CFBundleDisplayName="ShayFind", CFBundleExecutable="ShayFind",
            CFBundlePackageType="APPL", CFBundleShortVersionString="0.1.0", CFBundleVersion="1",
            CFBundleIconFile="ShayFind.icns", LSMinimumSystemVersion="14.0",
            LSApplicationCategoryType="public.app-category.productivity", NSHighResolutionCapable=True,
            NSDocumentsFolderUsageDescription="Search the Documents folders you choose on this Mac.",
            NSDesktopFolderUsageDescription="Search the Desktop folders you choose on this Mac.",
            NSDownloadsFolderUsageDescription="Search the Downloads folders you choose on this Mac."), stream)
    run("install_name_tool", "-id", "@rpath/libpython3.12.dylib", lib / "libpython3.12.dylib")
    for name, flags in (("ShayFind", []), ("ShayFindWorker", ["-DWORKER"])):
        run("xcrun", "clang", "-Os", "-arch", "arm64", "-mmacosx-version-min=14.0",
            "-framework", "Cocoa", "-I", base / "include/python3.12", *flags, HERE / "main.m",
            "-L", lib, "-lpython3.12", "-Wl,-rpath,@executable_path/../Resources/runtime/lib",
            "-o", mac / name)
    run("plutil", "-lint", contents / "Info.plist")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        build(Path(sys.argv[1]).resolve(), Path(temp))
