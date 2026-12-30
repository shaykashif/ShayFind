"""Inspect regular and delayed VC++ imports in a trusted ShayFind ZIP without loading binaries."""

import argparse
from collections import defaultdict
from pathlib import Path, PurePosixPath
import re
from struct import unpack_from
from zipfile import ZipFile


def imports(data):
    """Read DLL names only. Both 32-bit managed assemblies and x64 native files occur."""

    def u16(offset):
        return unpack_from("<H", data, offset)[0]

    def u32(offset):
        return unpack_from("<I", data, offset)[0]

    pe = u32(60)
    if data[:2] != b"MZ" or data[pe : pe + 4] != b"PE\0\0":
        raise ValueError("Expected a Windows executable image")
    optional = pe + 24
    magic = u16(optional)
    directories = optional + {0x10B: 96, 0x20B: 112}[magic]
    sections = optional + u16(pe + 20)

    def offset(rva):
        for index in range(u16(pe + 6)):
            address, raw_size, raw_start = unpack_from("<III", data, sections + 40 * index + 12)
            if address <= rva < address + raw_size:
                return raw_start + rva - address
        raise ValueError("Import outside the executable sections")

    for entry, stride, name in [(1, 20, 12), (13, 32, 4)]:
        if u32(directories - 4) <= entry:
            continue
        rva, size = unpack_from("<II", data, directories + entry * 8)
        if not rva:
            continue
        base = offset(rva)
        for pos in range(base, min(base + size, len(data)) - stride + 1, stride):
            ref = u32(pos + name)
            if not ref:
                break
            if entry == 13 and not u32(pos) & 1:
                ref -= u32(optional + 28)
            start = offset(ref)
            yield data[start : data.index(b"\0", start)].decode("ascii").lower(), entry == 13


def check(archive):
    users = defaultdict(set)
    with ZipFile(archive) as bundle:
        files = {
            PurePosixPath(item.filename.lower()): item
            for item in bundle.infolist()
            if item.filename.lower().endswith((".exe", ".dll", ".pyd"))
        }
        if PurePosixPath("shayfind/python/pythonw.exe") not in files:
            raise ValueError("Expected a ShayFind Core ZIP with the embedded Python runtime")
        site = PurePosixPath("shayfind/python/lib/site-packages")
        for path, entry in files.items():
            for dll, delayed in imports(bundle.read(entry)):
                if re.fullmatch(r"(?:msvcp|vcruntime|concrt|vcomp|vccorlib)\d+[\w-]*\.dll", dll):
                    app = PurePosixPath("shayfind/python" if "python" in path.parts else "shayfind")
                    # NumPy's __init__ registers numpy.libs. Its private runtime
                    # has a hash suffix and cannot satisfy ordinary DLL imports.
                    if (
                        path.is_relative_to(site / "numpy")
                        and dll.startswith("msvcp140-")
                        and site / "numpy.libs" / dll in files
                    ):
                        continue
                    if path.parent / dll not in files and app / dll not in files:
                        users[dll].add(path.name + (" (delay)" if delayed else ""))
    print(f"Checked {len(files)} PE images in {archive.name}")
    for dll, consumers in sorted(users.items()):
        print(
            f"{dll} required outside package or via a custom DLL path by {', '.join(sorted(consumers))}"
        )
    if not users:
        print(
            "All statically referenced VC++ DLL names are present in their expected package locations."
        )
    return bool(users)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("zip", type=Path)
    raise SystemExit(int(check(parser.parse_args().zip)))
