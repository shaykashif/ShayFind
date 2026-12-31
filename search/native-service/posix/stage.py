"""Build-time only. Copy a strict list of native assets from the pinned beta."""
from pathlib import Path
import hashlib
import io
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile

HERE = Path(__file__).resolve().parents[1]
SOURCE = HERE.parent
ARCHIVE = SOURCE.parent / "runs/ShayFind-Core-macOS-Linux.tar.gz"
BETA = "3b475f70a3d17b6392630530621ba5643e3dcc51596b533f17cb61f14b1abe68"
MAC = sys.platform == "darwin"
PLATFORM = "macos-arm64" if MAC else "linux-x86_64"
SUFFIX = ".dylib" if MAC else ".so"


def verified_beta():
    if hashlib.sha256(ARCHIVE.read_bytes()).hexdigest() != BETA:
        raise ValueError("Expected the published v0.1.0 archive")
    archive = tarfile.open(ARCHIVE)
    if archive.extractfile("ShayFind/search/file_rank.json").read() != (SOURCE / "file_rank.json").read_bytes():
        raise ValueError("Frozen weights differ")
    return archive


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def runtime(app, resources, package, library):
    requirements = (SOURCE / f"requirements-{PLATFORM}.txt").read_text()
    url, sha = re.search(rf"^{package} @ (https://files\.pythonhosted\.org/\S+) --hash=sha256:([a-f0-9]{{64}})$",
                         requirements, re.MULTILINE).groups()
    data = subprocess.check_output(["curl", "-fsSL", "--retry", "3", "--proto", "=https", url])
    if hashlib.sha256(data).hexdigest() != sha:
        raise ValueError("Unexpected runtime digest")
    with zipfile.ZipFile(io.BytesIO(data)) as wheel:
        found = []
        for name in wheel.namelist():
            file = Path(name).name
            if file.startswith(library) and SUFFIX in file and "providers" not in file:
                found.append(name)
            if not name.endswith("/") and ("license" in name.lower() or "notice" in name.lower()):
                write(resources / "licenses" / package / name, wheel.read(name))
        (name,) = found
        write(app / (library + SUFFIX), wheel.read(name))


def notices(resources):
    host = re.search(r"host: (.*)", subprocess.check_output(["rustc", "-vV"], text=True)).group(1)
    index = set()
    for project in [HERE, HERE / "desktop"]:
        meta = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host], cwd=project))
        for item in meta["packages"]:
            if not item["source"]:
                continue
            key = item["name"] + "-" + item["version"]
            index.add(f"{key}   {item['license'] or 'See upstream terms'}   https://crates.io/crates/{item['name']}/{item['version']}")
            root = Path(item["manifest_path"]).parent
            for p in [root, root / "vendor", root / "vendor/aom"]:
                if not p.is_dir():
                    continue
                for file in p.iterdir():
                    if file.is_file() and not file.is_symlink() and file.name.upper().startswith(
                            ("LICENSE", "LICENCE", "COPYING", "NOTICE", "PATENTS")):
                        write(resources / "licenses/rust" / key / file.relative_to(root), file.read_bytes())
    write(resources / "licenses/rust/components.txt", ("\n".join(sorted(index)) + "\n").encode())


def x11(app):
    # Use only authenticated packages from the build host's Ubuntu archive.
    # Extract the two runtime libraries with their distribution notices.
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp)
        for package, soname in (("libxcb-xkb1", "libxcb-xkb.so.1"),
                                ("libxkbcommon-x11-0", "libxkbcommon-x11.so.0")):
            subprocess.run(["apt-get", "download", package], cwd=folder, check=True)
            (archive,) = folder.glob(package + "_*.deb")
            subprocess.run(["dpkg-deb", "-x", archive, folder], check=True)
            write(app / "lib" / soname, (folder / "usr/lib/x86_64-linux-gnu" / soname).read_bytes())
            write(app / "licenses" / package / "copyright",
                  (folder / "usr/share/doc" / package / "copyright").read_bytes())


def stage(destination, target):
    if platform.machine() != ("arm64" if MAC else "x86_64"):
        raise ValueError("Unsupported architecture")
    app = destination / "ShayFind.app/Contents/MacOS" if MAC else destination / "ShayFind"
    resources = app.parent / "Resources" if MAC else app
    app.mkdir(parents=True, exist_ok=False)
    for binary in ("ShayFind", "ShayFindService"):
        shutil.copy2(target / "release" / binary, app)
    with verified_beta() as beta:
        for name in ("LICENSE", "licenses/Apache-2.0.txt", "licenses/SQLCipher.txt", "licenses/OpenSSL.txt",
                     "THIRD-PARTY-NOTICES.txt", "OPTIONAL-MODELS.txt", "models/search/mini/model_quantized.onnx",
                     "models/search/mini/tokenizer.json"):
            write(resources / name, beta.extractfile("ShayFind/" + name).read())
    for package, lib in [("onnxruntime", "libonnxruntime"), ("pypdfium2", "libpdfium")]:
        runtime(app, resources, package, lib)
    notices(resources)
    shutil.copy2(HERE / "posix/README.md", resources / "README.md")
    if not MAC:
        x11(app)
        shutil.copy2(SOURCE / "desktop/Brand.png", app / "ShayFind.png")
    subprocess.run(["bash", str(HERE / "recordings/setup.sh"), str(app)], check=True)
    if any(p.suffix in (".py", ".pyc", ".whl", ".pyd") or "libpython" in p.name for p in destination.rglob("*")):
        raise ValueError("Unexpected Python component")


if __name__ == "__main__":
    stage(Path(sys.argv[1]).resolve(), Path(os.environ.get("CARGO_TARGET_DIR", HERE / "target")).resolve())
