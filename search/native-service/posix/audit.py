"""Check a downloaded Actions archive without installing or executing it."""
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path, PurePosixPath
import sys
import tarfile
import zipfile

from stage import verified_beta


@contextmanager
def contents(path):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as z:
            yield ((e.filename, e.file_size, lambda: z.read(e))
                   for e in z.infolist() if not e.is_dir())
    else:
        with tarfile.open(path) as t:
            yield ((e.name, e.size, lambda: t.extractfile(e).read())
                   for e in t if e.isfile())


def audit(path):
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    assert digest == Path(str(path) + ".sha256").read_text().split()[0]
    size = path.stat().st_size
    assert size < 100_000_000
    mac = path.suffix == ".zip"
    folder = "ShayFind.app/Contents/" if mac else "ShayFind/"
    app = folder + "MacOS/" if mac else folder
    res = folder + "Resources/" if mac else folder
    libraries = ["libonnxruntime", "libpdfium", "libShayFindWhisper"]
    native = {app + l + (".dylib" if mac else ".so") for l in libraries}
    native.update({app + "ShayFind", app + "ShayFindService"})
    if not mac:
        native.update({app + "lib/libxkbcommon-x11.so.0", app + "lib/libxcb-xkb.so.1"})
    seen, models = set(), {}
    total = 0
    with contents(path) as entries, verified_beta() as beta:
        for name, n, read in entries:
            assert name.startswith(folder) and name not in seen
            p = PurePosixPath(name)
            assert ".." not in p.parts and "\\" not in name
            assert p.suffix.lower() not in {".py", ".pyc", ".pyd", ".whl", ".pyz", ".db", ".key"}
            assert not any(part.lower().startswith(("libpython", "cpython-", "site-packages")) for part in p.parts)
            if name in native:
                data = read()
                assert data[:4] == (b"\xcf\xfa\xed\xfe" if mac else b"\x7fELF")
                assert b"libpython3." not in data
            if name.startswith(res + "models/"):
                data = read()
                assert data == beta.extractfile("ShayFind/" + name[len(res):]).read()
                models[p.name] = hashlib.sha256(data).hexdigest()
            seen.add(name)
            total += n
    assert native <= seen and res + "LICENSE" in seen
    assert set(models) == {"model_quantized.onnx", "tokenizer.json"}
    return dict(archive=path.name, sha256=digest, archive_bytes=size, unpacked_bytes=total,
                files=len(seen), binaries_checked=len(native), model_sha256=models)


if __name__ == "__main__":
    print(json.dumps([audit(Path(f)) for f in sys.argv[1:]], indent=2))
