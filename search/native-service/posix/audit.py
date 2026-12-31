"""Check a downloaded Actions archive without installing or executing it."""
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path, PurePosixPath
import sys
import stat
import tarfile
import zipfile

from stage import verified_beta


@contextmanager
def contents(path):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as z:
            assert not any(stat.S_ISLNK(e.external_attr >> 16) for e in z.infolist())
            yield ((e.filename, e.file_size, lambda: z.read(e))
                   for e in z.infolist() if not e.is_dir())
    else:
        with tarfile.open(path) as t:
            assert all(e.isdir() or e.isfile() for e in t)
            yield ((e.name, e.size, lambda: t.extractfile(e).read())
                   for e in t if e.isfile())


def audit(path):
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    assert digest == Path(str(path) + ".sha256").read_text().split()[0]
    size = path.stat().st_size
    assert size < 100_000_000
    windows = path.name == "ShayFind-native-windows-x86_64.zip"
    mac = path.name == "ShayFind-native-macos-arm64.zip"
    assert windows or mac or path.name == "ShayFind-native-linux-x86_64.tar.gz"
    folder = "ShayFind.app/Contents/" if mac else "ShayFind/"
    app = folder + "MacOS/" if mac else folder
    res = folder + "Resources/" if mac else folder
    libraries = ["libonnxruntime", "libpdfium", "libShayFindWhisper"]
    native = {app + l + (".dylib" if mac else ".so") for l in libraries}
    native.update({app + "ShayFind", app + "ShayFindService"})
    if windows:
        native = {app + part for part in (
            "ShayFind.exe", "ShayFindService.exe", "ShayFindWhisper.dll", "libcrypto-3.dll",
            "onnxruntime.dll", "pdfium.dll", "msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll",
            "vcruntime140_1.dll", "Microsoft.Bcl.AsyncInterfaces.dll", "System.Buffers.dll",
            "System.IO.Pipelines.dll", "System.Memory.dll", "System.Numerics.Vectors.dll",
            "System.Runtime.CompilerServices.Unsafe.dll", "System.Text.Encodings.Web.dll",
            "System.Text.Json.dll", "System.Threading.Tasks.Extensions.dll")}
    elif not mac:
        native.update({app + "lib/libxkbcommon-x11.so.0", app + "lib/libxcb-xkb.so.1"})
    seen, models = set(), {}
    total = 0
    with contents(path) as entries, verified_beta() as beta:
        for name, n, read in entries:
            assert name.startswith(folder) and name not in seen
            p = PurePosixPath(name)
            assert ".." not in p.parts and "\\" not in name
            assert p.suffix.lower() not in {".py", ".pyc", ".pyd", ".whl", ".pyz", ".db", ".key", ".pdb", ".pem", ".pfx", ".pyw"}
            assert not any(part.lower().startswith(("libpython", "cpython-", "site-packages")) for part in p.parts)
            if p.suffix.lower() in {".exe", ".dll", ".so", ".dylib"}:
                assert name in native, name
            if name in native:
                data = read()
                if windows:
                    assert data[:2] == b"MZ"
                else:
                    assert data[:4] == (b"\xcf\xfa\xed\xfe" if mac else b"\x7fELF")
                assert b"libpython3." not in data
            if name.startswith(res + "models/"):
                data = read()
                assert data == beta.extractfile("ShayFind/" + name[len(res):]).read()
                models[p.name] = hashlib.sha256(data).hexdigest()
            seen.add(name)
            total += n
    assert native <= seen and res + "LICENSE" in seen
    for notice in ("THIRD-PARTY-NOTICES.txt", "OPTIONAL-MODELS.txt", "licenses/mini.txt",
                   "licenses/Apache-2.0.txt", "licenses/SQLCipher.txt", "licenses/rust/components.txt",
                   "licenses/ctranslate2.txt", "README.md"):
        assert res + notice in seen, notice
    assert set(models) == {"model_quantized.onnx", "tokenizer.json"}
    return dict(archive=path.name, sha256=digest, archive_bytes=size, unpacked_bytes=total,
                files=len(seen), binaries_checked=len(native), model_sha256=models)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without -O to verify the archives")
    print(json.dumps([audit(Path(f)) for f in sys.argv[1:]], indent=2))
