"""Assemble an offline Windows core from installed, pinned x64 components.

Run with .search-env/Scripts/python.exe -I -B search/package_windows.py
--desktop DIR --output runs/ShayFind.zip [--stage runs/new-directory].
Use a clean Release publish with -p:DebugType=None -p:DebugSymbols=false.
"""

import argparse
import base64
import hashlib
import importlib.metadata as metadata
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
SITE = ROOT / ".search-env/Lib/site-packages"
sys.path.insert(0, str(HERE))
import prepare_text
from release.notices import write as write_notices


RUNTIME = """
assistant_local catalog engine file_rank ingest media privacy relevance routing semantic server
packs install_packs pack_sources
""".split()
PYTHON = """
python.exe pythonw.exe python3.dll python312.dll LICENSE.txt
""".split()
EXTENSIONS = """
_asyncio _bz2 _ctypes _decimal _elementtree _hashlib _lzma _multiprocessing _overlapped
_queue _socket _sqlite3 _ssl _uuid _wmi _zoneinfo pyexpat select unicodedata winsound
""".split()
LIBRARIES = "libcrypto-3 libffi-8 libssl-3 sqlite3".split()
# CPython itself supplies the standard library module allowlist. Never copy its
# installation directory wholesale. It can also contain a user's own scripts.
OMIT_STDLIB = {
    "ensurepip", "idlelib", "lib2to3", "turtledemo", "turtle", "tkinter",
    "test", "venv", "sitecustomize", "usercustomize",
}
# Updating the research environment must never silently grow the release.
WHEELS = set("""
defusedxml flatbuffers numpy onnxruntime packaging pillow protobuf pypdfium2 sqlcipher3
tokenizers typing-extensions usearch watchdog colorama tqdm
winrt-runtime winrt-windows-foundation winrt-windows-foundation-collections
winrt-windows-globalization winrt-windows-graphics-imaging winrt-windows-media-ocr
winrt-windows-storage winrt-windows-storage-streams
""".split())
SKIP_DIRS = {
    "test", "tests", "testdata", "benchmarks", "examples", "samples", "__pycache__",
    "f2py", "distutils",
}
PRIVATE = {
    str(p).replace("\\", slash).encode(enc)
    for p in (ROOT, Path.home(), Path(sys.base_prefix))
    for slash in ("\\", "/") for enc in ("utf-8", "utf-16le")
}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def copy(source, dest, *, digest=None):
    check(not source.is_symlink() and source.is_file(), f"Expected regular file {source.name}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    if digest:
        check(prepare_text.digest(source) == digest, f"Model checksum mismatch for {source.name}")
        shutil.copyfile(source, dest)
        return
    data = source.read_bytes()
    check(not any(p in data for p in PRIVATE), f"Local path in {source.name}. Publish without debug info.")
    dest.write_bytes(data)


def desktop(source, root):
    if (source / "ShayFind.exe.config").is_file():
        # .NET Framework is part of Windows 11. Include only the app and the
        # pinned System.Text.Json dependency set, never the build/test folder.
        for name in (
            "ShayFind.exe", "ShayFind.exe.config", "Microsoft.Bcl.AsyncInterfaces.dll",
            "System.Buffers.dll", "System.IO.Pipelines.dll", "System.Memory.dll",
            "System.Numerics.Vectors.dll", "System.Runtime.CompilerServices.Unsafe.dll",
            "System.Text.Encodings.Web.dll", "System.Text.Json.dll", "System.Threading.Tasks.Extensions.dll",
        ):
            copy(source / name, root / name)
        return "Uses .NET Framework 4.8 or newer, included with Windows 11."
    deps = json.loads((source / "ShayFind.deps.json").read_text("utf-8-sig"))
    target = deps["runtimeTarget"]["name"]
    components = deps["targets"][target]
    files = {"ShayFind.exe", "ShayFind.dll", "ShayFind.deps.json", "ShayFind.runtimeconfig.json"}
    for package, groups in components.items():
        name = package.split("/")[0]
        check(name in {"ShayFind", "runtimepack.Microsoft.NETCore.App.Runtime.win-x64",
                       "runtimepack.Microsoft.WindowsDesktop.App.Runtime.win-x64"},
              f"Unexpected .NET dependency {name}")
        if name == "ShayFind":
            continue
        for group in ("runtime", "native", "resources"):
            for filename in groups.get(group, {}):
                path = Path(filename)
                check(not path.drive and not path.root and ".." not in path.parts, "Invalid .NET path")
                if path.suffix.lower() in {".dll", ".exe", ".dat"}:
                    files.add(path)
    standalone = Path("coreclr.dll") in files
    if standalone:
        files.update(("hostfxr.dll", "hostpolicy.dll"))
        host = shutil.which("dotnet.exe")
        if host:
            for name in ("LICENSE.txt", "ThirdPartyNotices.txt"):
                license_path = Path(host).parent / name
                if license_path.is_file():
                    copy(license_path, root / "licenses/dotnet" / name)
    else:
        check("frameworks" in json.loads((source / "ShayFind.runtimeconfig.json").read_text())["runtimeOptions"],
              "Expected a framework-dependent or self-contained publish")
    for file in files:
        copy(source / file, root / file)
    return "Includes .NET Desktop." if standalone else "Requires .NET 10 Desktop Runtime x64."


def interpreter(dest):
    prefix = Path(sys.base_prefix)
    # Never harvest system32 DLLs. notices.write verifies the exact files
    # against the reviewed Visual Studio release redistributable inventory.
    redist = Path(os.environ.get("SHAYFIND_VC_REDIST", Path(os.environ["ProgramFiles"]) /
                  "Microsoft Visual Studio/18/Community/VC/Redist/MSVC/14.51.36231/x64/Microsoft.VC145.CRT"))
    for name in ("msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll", "vcruntime140_1.dll"):
        copy(redist / name, dest / name)
    for name in PYTHON:
        copy(prefix / name, dest / name)
    for names, suffix in ((EXTENSIONS, ".pyd"), (LIBRARIES, ".dll")):
        for name in names:
            file = Path("DLLs") / (name + suffix)
            copy(prefix / file, dest / file)
    lib = prefix / "Lib"
    for name in sorted(sys.stdlib_module_names - OMIT_STDLIB):
        if (lib / (name + ".py")).is_file():
            copy(lib / (name + ".py"), dest / "Lib" / (name + ".py"))
        folder = lib / name
        if (folder / "__init__.py").is_file():
            for file in folder.rglob("*.py"):
                relative = file.relative_to(lib)
                if not SKIP_DIRS.intersection(relative.parts) and not file.name.startswith("test_"):
                    check(file.resolve().is_relative_to(lib), "External standard library path")
                    copy(file, dest / "Lib" / relative)


def runtime_file(rel):
    name = rel.name.lower()
    if name.startswith(("license", "licence", "notice", "thirdpartynotices", "copying")):
        return True
    if rel.parts[0].endswith(".dist-info"):
        return name == "metadata" or "licenses" in rel.parts
    if SKIP_DIRS.intersection(rel.parts) or name.startswith(("test_", "_test_")):
        return False
    if rel.parts[0] in {"pypdfium2", "pypdfium2_raw"} and name == "version.json":
        return True
    if rel.parts[0] == "onnxruntime" and len(rel.parts) > 2 and rel.parts[1] != "capi":
        return False
    return rel.suffix.lower() in {".py", ".dll", ".pyd", ".pywinrt"}


def packages(dest):
    index = {re.sub(r"[-_.]+", "-", d.name.lower()): d for d in metadata.distributions(path=[str(SITE)])}
    included = []
    for line in (HERE / "requirements.txt").read_text().splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        name, version = line.strip().split("==")
        if name not in WHEELS:
            continue
        dist = index[name]
        check(dist.version == version and dist.files, f"Expected pinned wheel {line}")
        included.append(line)
        for file in dist.files:
            rel = Path(file)
            if rel.drive or rel.root or ".." in rel.parts or not runtime_file(rel):
                continue
            source = SITE / rel
            check(source.resolve().is_relative_to(SITE), "External wheel path")
            check(file.hash and file.hash.mode == "sha256", f"No RECORD hash for {rel}")
            expected = base64.urlsafe_b64decode(file.hash.value + "==").hex()
            check(prepare_text.digest(source) == expected, f"Wheel checksum mismatch for {rel}")
            copy(source, dest / rel)
    check({pin.split("==")[0] for pin in included} == WHEELS, "Missing pinned runtime package")
    return included


def models(root):
    repo, rev, onnx, tokenizer = prepare_text.MODELS["mini"]
    for filename, digest in (("model_quantized.onnx", onnx), ("tokenizer.json", tokenizer)):
        file = Path("models/search/mini") / filename
        copy(ROOT / file, root / file, digest=digest)
    return [f"mini  {repo}  {rev}"]


SMOKE = """
import sys, pathlib
root = pathlib.Path.cwd()
assert sys.flags.isolated and pathlib.Path(sys.prefix).resolve() == root / 'python'
assert all(pathlib.Path(p).resolve().is_relative_to(root) for p in sys.path)
sys.path.insert(0, str(root / 'search'))
import server
sys.addaudithook(server.prevent_network)
import ingest, file_rank, routing, sqlcipher3, onnxruntime, numpy, pypdfium2
with pypdfium2.PdfDocument.new() as doc:
    assert len(doc) == 0
from PIL import Image
from winrt.windows.media.ocr import OcrEngine
from winrt.windows.graphics.imaging import SoftwareBitmap
from winrt.windows.storage.streams import Buffer
from usearch.index import Index
from tokenizers import Tokenizer
from watchdog.observers import Observer
from defusedxml.ElementTree import fromstring
import install_packs, packs
assert len(install_packs.plan()) == 4 and not any(map(packs.has_pack, packs.GROUPS))
file_rank.model()
print('Isolated runtime and core imports passed')
"""


def assemble(folder, source, output):
    root = folder / "ShayFind"
    root.mkdir()
    framework = desktop(source, root)
    interpreter(root / "python")
    wheels = packages(root / "python/Lib/site-packages")
    for name in [x + ".py" for x in RUNTIME] + ["file_rank.json", "pack_models.json", "pack_wheels.json"]:
        copy(HERE / name, root / "search" / name)
    subprocess.run([root / "python/python.exe", "-I", "-B", "-c", SMOKE],
                   cwd=root, check=True, timeout=120,
                   env={**os.environ, "HF_HUB_OFFLINE": "1", "SHAYFIND_TEST_HOME": str(folder / "smoke")})
    assets = models(root)
    copy(HERE / "release/OPTIONAL-MODELS.txt", root / "OPTIONAL-MODELS.txt")
    copy(HERE / "release/WINDOWS-RUNTIME.txt", root / "WINDOWS-RUNTIME.txt")
    copy(ROOT / "LICENSE", root / "LICENSE")
    write_notices(root)
    (root / "README.txt").write_text(f"""ShayFind Core for Windows x64

Extract the entire folder to a short local path. Run ShayFind.exe.
Keep the adjacent folders together. No Python installation is required.
Read WINDOWS-RUNTIME.txt before first use. The app asks once per revision.
{framework} The x64 Visual C++ runtime is included.
Windows OCR uses installed language features. Core includes English search.
Use Models in the title bar for optional downloads. Photos adds visual search.
Recordings adds speech and video decoding. Install both for video scene search.
Languages enables Multilingual in Folders. Assistant adds quote and name tools.
Only setup uses the network. Search stays local and works offline.
Packs are stored in %LOCALAPPDATA%\\ShayFind\\packs and shared across upgrades.
Choose folders in the app. Index data stays in your Windows user profile.

Click the portrait or press Alt+Home to return to search.
See THIRD-PARTY-NOTICES.txt and licenses/ for bundled software and model credits.
Review OPTIONAL-MODELS.txt before downloading optional third-party components.
Both notice files are accessible from Models.
Python {sys.version.split()[0]} license is in python/LICENSE.txt.

Models and source revisions
{chr(10).join(assets)}

Python packages
{chr(10).join(wheels)}
""", encoding="utf-8")
    output.parent.mkdir(parents=True, exist_ok=True)
    check(not output.is_relative_to(root), "Keep the ZIP outside the application folder")
    files = sorted(f for f in root.rglob("*") if f.is_file())
    with tempfile.TemporaryDirectory(dir=output.parent, prefix="packing-") as tmp:
        pending = Path(tmp) / "trial.zip"
        with zipfile.ZipFile(pending, "x", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
            for file in files:
                check(file.suffix not in {".pdb", ".pyc", ".pth"}, f"Unexpected file {file.name}")
                archive.write(file, file.relative_to(folder))
        check(pending.stat().st_size < 100_000_000, "Core exceeded the 100 MB download target")
        pending.rename(output)
    output.with_suffix(output.suffix + ".sha256").write_text(
        f"{prepare_text.digest(output)}  {output.name}\n", "ascii")
    print(f"{output.name}  {output.stat().st_size / 1e6:.1f} MB  SHA256 {prepare_text.digest(output)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--stage", type=Path, help="Keep the build under this new directory")
    args = parser.parse_args()
    check(sys.platform == "win32" and sys.version_info[:2] == (3, 12) and sys.maxsize > 2**32,
          "Use Windows x64 CPython 3.12")
    check(Path(sys.prefix).resolve() == SITE.parents[1], "Use .search-env/Scripts/python.exe")
    check(not args.output.exists(), "Choose a new ZIP filename")
    if args.stage:
        args.stage.mkdir(parents=True)
        assemble(args.stage.resolve(), args.desktop.resolve(), args.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="shayfind-release-") as temp:
            assemble(Path(temp).resolve(), args.desktop.resolve(), args.output.resolve())


if __name__ == "__main__":
    main()
