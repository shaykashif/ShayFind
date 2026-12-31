"""Install the pinned Windows x64 CPU build of llama.cpp and its C headers."""

import hashlib
from pathlib import Path
import sys
from urllib.request import urlopen
from zipfile import ZipFile


ROOT = Path(__file__).resolve().parents[1] / "runtime"
TAG = "b13791"
REVISION = "fb89eb95f8936e56d5ca22241a37f5cb1075dadb"
ARCHIVE = f"llama-{TAG}-bin-win-cpu-x64.zip"
ARCHIVE_SHA256 = "6a8ebb9ff26303a1d1516026c5b41f7d6db43658968a5edc743eacb748d2baf4"
RELEASE = f"https://github.com/ggml-org/llama.cpp/releases/download/{TAG}"
SOURCE = f"https://raw.githubusercontent.com/ggml-org/llama.cpp/{REVISION}"
FILES = {
    "LICENSE": "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d",
    "include/llama.h": "5709e3079e193accfc386c84cd7b0955aab0aa24278c50ef276efc4c33172191",
    "ggml/include/ggml.h": "08e576b8622d7b44f1c790ff0b64caa986c557e977c350a9e9df999ecd1ac159",
    "ggml/include/ggml-alloc.h": "d759012aa9a7ec0bc9b23a690d17bb42d56d839b2131d7ac3e65d45f764eac84",
    "ggml/include/ggml-backend.h": "9c6ae50c00c698b4433166dc2e938863c84245a57ab2db4c99601466d8b80482",
    "ggml/include/ggml-cpu.h": "316279e004cdeb8e6ef78599acb602bf79a8abdf897fed9fd1914808c1518c6e",
    "ggml/include/ggml-opt.h": "3586de1bc8a934b5c72339e2b6937b0641e8f149b512231e666f67de0736eea2",
    "ggml/include/gguf.h": "108cb431b4e2c04e1ff1f1f21a8588a019da7d1f24ceca610d0d1ff0e24769fa",
}


def store(path, data):
    if path.exists():
        if path.is_symlink() or path.read_bytes() != data:
            raise ValueError(f"Unexpected contents at {path}. Move it aside before retrying.")
    else:
        with path.open("xb") as out:
            out.write(data)


def fetch(url, path, digest, offline):
    if path.is_symlink():
        raise ValueError(f"Refusing linked file {path}")
    if path.exists():
        data = path.read_bytes()
    elif offline:
        raise ValueError("Missing runtime asset, run python -I tools/prepare_llama.py")
    else:
        with urlopen(url, timeout=90) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"SHA-256 mismatch for {path.name}")
    if not path.exists():
        store(path, data)


def prepare(offline=False):
    for folder in (ROOT, ROOT / "bin", ROOT / "include"):
        if folder.is_symlink() or folder.is_junction():
            raise ValueError(f"Expected a local directory at {folder}")
        folder.mkdir(exist_ok=True)

    fetch(f"{RELEASE}/{ARCHIVE}", ROOT / ARCHIVE, ARCHIVE_SHA256, offline)
    # Use only the offline CPU backends, core DLLs and OpenMP license.
    with ZipFile(ROOT / ARCHIVE) as archive:
        names = ["llama.dll", "ggml.dll", "ggml-base.dll", "libomp.dll", "LICENSE-LLVM-OpenMP"]
        names.extend(n for n in archive.namelist() if n.startswith("ggml-cpu-") and n.endswith(".dll"))
        if any(p.name not in names for p in (ROOT / "bin").glob("*.dll")):
            raise ValueError("Unexpected DLL in runtime/bin, use a clean runtime directory")
        for name in names:
            store(ROOT / "bin" / name, archive.read(name))

    for name, sha in FILES.items():
        folder = "bin" if name == "LICENSE" else "include"
        fetch(f"{SOURCE}/{name}", ROOT / folder / Path(name).name, sha, offline)
    print(f"Verified llama.cpp {TAG} Windows CPU x64 in runtime/bin and runtime/include")


if __name__ == "__main__":
    try:
        prepare()
    except (OSError, ValueError) as exc:
        sys.exit(f"Cannot prepare llama.cpp: {exc}")
