"""Collect exactly the Windows files that ship. No build tools enter the ZIP."""

import argparse
import hashlib
import os
import sys
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

HERE = Path(__file__).resolve().parents[1]
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))
import notices

BETA = REPO / "runs/ShayFind-Core-Windows-x64.zip"
BETA_SHA256 = "cd142e90aac628a6bdf8273a75c341442654282e73a16d5d0c5f6b22b1bff831"
ARCHIVE = "ShayFind-native-windows-x86_64.zip"
MANAGED = (
    "Microsoft.Bcl.AsyncInterfaces.dll",
    "System.Buffers.dll",
    "System.IO.Pipelines.dll",
    "System.Memory.dll",
    "System.Numerics.Vectors.dll",
    "System.Runtime.CompilerServices.Unsafe.dll",
    "System.Text.Encodings.Web.dll",
    "System.Text.Json.dll",
    "System.Threading.Tasks.Extensions.dll",
)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def write(root, name, data):
    path = root / name
    if not path.resolve().is_relative_to(root) or not data:
        raise ValueError(f"Invalid package entry {name}")
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as out:
        out.write(data)


def from_beta(root, desktop):
    if digest(BETA) != BETA_SHA256:
        raise ValueError("Unexpected Windows v0.1.0 beta archive")
    with ZipFile(BETA) as beta:
        def read(name):
            return beta.read("ShayFind/" + name)

        if read("search/file_rank.json") != (HERE.parent / "file_rank.json").read_bytes():
            raise ValueError("Ranker weights differ from the Windows beta")
        for path in (
            "LICENSE",
            "licenses/Apache-2.0.txt",
            "licenses/SQLCipher.txt",
            "licenses/dotnet.txt",
            "licenses/dotnet-third-party.txt",
            "licenses/dotnet-maintenance.txt",
            "licenses/OpenSSL-3.5-authors.txt",
            "models/search/mini/model_quantized.onnx",
            "models/search/mini/tokenizer.json",
        ):
            write(root, path, read(path))
        for dll in MANAGED:
            # The dependency versions and redistribution notices stay together.
            data = (desktop.parent / dll).read_bytes()
            if data != read(dll):
                raise ValueError(f"Review changed desktop dependency {dll}")
            write(root, dll, data)
        for dll in ("msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll", "vcruntime140_1.dll"):
            write(root, dll, read("python/" + dll))
        write(root, "licenses/redistributables.txt", read("python/LICENSE.txt"))
        write(root, "WINDOWS-RUNTIME.txt", read("WINDOWS-RUNTIME.txt").replace(
            b"python/LICENSE.txt", b"licenses/redistributables.txt"))
        packages = "python/Lib/site-packages/"
        for name in ("LICENSE", "ThirdPartyNotices.txt"):
            write(root, "licenses/onnxruntime/" + name, read(packages + "onnxruntime/" + name))
        write(root, "onnxruntime.dll", read(packages + "onnxruntime/capi/onnxruntime.dll"))
        write(root, "pdfium.dll", read(packages + "pypdfium2_raw/pdfium.dll"))
        prefix = "ShayFind/" + packages + "pypdfium2-5.16.1.dist-info/licenses/"
        for name in beta.namelist():
            if name.startswith(prefix) and not name.endswith("/"):
                write(root, "licenses/pdfium/" + name.removeprefix(prefix), beta.read(name))
        if not (root / "licenses/pdfium").is_dir():
            raise ValueError("Missing PDFium redistribution notices")


def check_output(root, output, private):
    for required in ("THIRD-PARTY-NOTICES.txt", "OPTIONAL-MODELS.txt", "licenses/rust"):
        if not (root / required).exists():
            raise ValueError(f"Missing {required}")
    for path in root.rglob("*"):
        name = path.relative_to(root).as_posix().lower()
        if path.is_symlink() or path.is_junction() or path.suffix.lower() in (
            ".py", ".pyc", ".pyw", ".pyd", ".whl", ".zip", ".pdb"
        ) or ("python" in name and not name.startswith("licenses/")):
            raise ValueError(f"Unexpected staged file {name}")
        if path.is_dir() or private:
            continue
        if name.startswith("shayfind") or name.startswith("licenses/"):
            data = path.read_bytes().lower()
            for base in (Path.home(), REPO, output):
                for variant in {str(base), base.as_posix()}:
                    for encoding in ("utf-8", "utf-16-le"):
                        if variant.lower().encode(encoding) in data:
                            raise ValueError(f"Build path leaked into {name}")


def stage(output, service, desktop, inputs, private):
    if private and os.getenv("GITHUB_ACTIONS"):
        raise ValueError("Private staging is for local tests only")
    output = output.resolve()
    root = output / ("private" if private else "build/stage") / "ShayFind"
    root.mkdir(parents=True)
    notices.collect(root)
    from_beta(root, desktop)
    for name, path in {
        "README.md": HERE / "windows/README.md",
        "ShayFind.exe": desktop,
        "ShayFind.exe.config": desktop.with_suffix(".exe.config"),
        "ShayFindService.exe": service,
        "libcrypto-3.dll": inputs / "store/deps/amd64/libcrypto-3.dll",
        "OpenSSL-native.txt": inputs / "store/deps/amd64/LICENSE.txt",
        "ShayFindWhisper.dll": inputs / "recordings/deps/ShayFindWhisper.dll",
    }.items():
        write(root, name, path.read_bytes())
    with ZipFile(inputs / "recordings/deps/headers.zip") as headers:
        write(root, "licenses/ctranslate2.txt", headers.read(
            "CTranslate2-9682411cc1fe1251617838ea02e70fa91112159b/LICENSE"))
    check_output(root, output, private)
    if private:
        print("Private smoke build only. No ZIP was created.")
        return
    archive = output / ARCHIVE
    with ZipFile(archive, "x", ZIP_DEFLATED, compresslevel=9) as z:
        for path in sorted(root.rglob("*")):
            if path.is_file():
                z.write(path, path.relative_to(root.parent).as_posix())
    size = archive.stat().st_size
    with ZipFile(archive) as z:
        if size >= 100_000_000 or z.testzip() is not None:
            raise ValueError("Windows archive exceeds 100 MB or failed integrity check")
    checksum = f"{digest(archive)}  {ARCHIVE}\n"
    (output / (ARCHIVE + ".sha256")).write_text(checksum, encoding="ascii", newline="\n")
    print(f"Windows x64, {size:,} bytes\n{checksum}", end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for arg in ("output", "service", "desktop", "inputs"):
        parser.add_argument(arg, type=Path)
    parser.add_argument("--private-build", action="store_true")
    args = parser.parse_args()
    stage(args.output, args.service, args.desktop, args.inputs, args.private_build)
