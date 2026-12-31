"""One-time setup for the optional Qwen2.5 1.5B local source selector."""

from __future__ import annotations

import argparse
import runpy
from hashlib import file_digest
from pathlib import Path
from shutil import copyfileobj
from tempfile import NamedTemporaryFile
from urllib.request import urlopen
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
DEST = ROOT / "models/search/assistant"
MODEL = "qwen2.5-1.5b-instruct-q4_k_m.gguf"
REVISION = "91cad51170dc346986eccefdc2dd33a9da36ead9"
URL = f"https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/{REVISION}/{MODEL}?download=true"
SHA = "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e"


def digest(path):
    with path.open("rb") as f:
        return file_digest(f, "sha256").hexdigest()


def prepare_model(offline):
    target = DEST / MODEL
    if target.exists():
        if target.is_symlink() or digest(target) != SHA:
            raise ValueError("The existing model does not match its pinned checksum.")
        return
    if offline:
        raise ValueError("Missing local Qwen2.5 model.")
    temp = None
    try:
        print("Downloading the 1.12 GB instruction model", flush=True)
        with NamedTemporaryFile(dir=DEST, delete=False) as f:
            temp = Path(f.name)
            with urlopen(URL, timeout=120) as response:
                copyfileobj(response, f, 1024 * 1024)
        if digest(temp) != SHA:
            raise ValueError("Unexpected checksum for the downloaded GGUF.")
        temp.rename(target)
    finally:
        if temp:
            temp.unlink(missing_ok=True)


def prepare_runtime():
    runtime = runpy.run_path(str(ROOT / "tools/prepare_llama.py"))
    archive = ROOT / "runtime" / runtime["ARCHIVE"]
    if not archive.is_file() or archive.is_symlink() or digest(archive) != runtime["ARCHIVE_SHA256"]:
        raise ValueError("Missing or invalid pinned runtime. Run python -I tools/prepare_llama.py.")
    license_file = ROOT / "runtime/bin/LICENSE"
    if not license_file.is_file() or digest(license_file) != runtime["FILES"]["LICENSE"]:
        raise ValueError("Missing or invalid llama.cpp license. Run python -I tools/prepare_llama.py.")
    runtime["store"](DEST / "LICENSE", license_file.read_bytes())
    with ZipFile(archive) as z:
        for name in z.namelist():
            if name in (
                "llama-completion.exe",
                "llama-completion-impl.dll",
                "llama-common.dll",
                "llama.dll",
                "ggml.dll",
                "ggml-base.dll",
                "libomp.dll",
                "LICENSE-LLVM-OpenMP",
            ) or (name.startswith("ggml-cpu-") and name.endswith(".dll") and Path(name).name == name):
                runtime["store"](DEST / name, z.read(name))
    print("Verified standalone CPU runtime", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true")
    args = parser.parse_args()
    for path in (ROOT / "models", ROOT / "models/search", DEST):
        if path.is_symlink() or path.is_junction():
            raise ValueError("Expected a local model directory")
        path.mkdir(exist_ok=True)
    prepare_runtime()
    prepare_model(args.offline)
    print("Verified Qwen2.5 1.5B Instruct Q4_K_M")
