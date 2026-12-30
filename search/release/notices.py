"""Offline third-party notices for a staged ShayFind Core release.

Use write(root) after copying Windows components, or write(root, source=True)
for a source archive with optional English weights. No installed packages,
environment metadata or network access are needed to reproduce the output.
"""

import argparse
import hashlib
import json
import re
from email.parser import BytesHeaderParser
from pathlib import Path

HERE = Path(__file__).resolve().parent
INDEX = "THIRD-PARTY-NOTICES.txt"
MODEL = {
    "model_quantized.onnx": "afdb6f1a0e45b715d0bb9b11772f032c399babd23bfc31fed1c170afc848bdb1",
    "tokenizer.json": "da0e79933b9ed51798a3ae27893d3c5fa4a201126cef75586296df9b4d2c62a0",
}
MODEL_NOTICE = """English search model and vocabulary
-----------------------------------

all-MiniLM-L6-v2, from Sentence Transformers and the Xenova ONNX conversion.
The files under models/search/mini are the quantized ONNX model and its
tokenizer.json from the same release. ShayFind includes these unchanged.
Both model repositories identify Apache License 2.0. See licenses/Apache-2.0.txt.

https://huggingface.co/Xenova/all-MiniLM-L6-v2/tree/751bff37182d3f1213fa05d7196b954e230abad9
https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2
"""
WINDOWS_NOTICE = """Python runtime and native libraries
-----------------------------------

CPython 3.12.5 for Windows x64, Python Software Foundation and contributors.
See python/LICENSE.txt, including its Microsoft Distributable Code terms.
ShayFind packages a subset of the standard library, omitting developer
tools, some extensions and tests. The included interpreter and library
files are unchanged. No changes to the CPython source are included.
See licenses/python-incorporated.txt for upstream acknowledgements.

Expat, zlib and XZ Utils notices appear in licenses/expat.txt, licenses/zlib.txt
and licenses/xz.txt. The libffi and bzip2 notices are in python/LICENSE.txt.
SQLite is dedicated to the public domain by its authors.
https://www.sqlite.org/copyright.html
https://www.python.org/downloads/release/python-3125/

SQLCipher and OpenSSL
---------------------

SQLCipher 4.22.0 Community Edition, Copyright (c) 2025, ZETETIC LLC.
The SQLCipher copyright, license and disclaimer are in licenses/SQLCipher.txt.
The sqlcipher3 Python wrapper's separate notice appears in the wheel list.
https://www.zetetic.net/sqlcipher/license/
https://github.com/sqlcipher/sqlcipher/blob/v4.22.0/LICENSE.md
https://github.com/coleifer/sqlcipher3

The sqlcipher3 wheel includes OpenSSL 3.5.10. CPython includes OpenSSL 3.0.13.
Both use the Apache License 2.0. See licenses/OpenSSL.txt and the two
OpenSSL authors files in licenses/ for upstream attribution.
https://github.com/openssl/openssl

PDF and image components
------------------------

pypdfium2 © 2026 geisserml <geisserml@gmail.com> (Apache-2.0 OR BSD-3-Clause)
The Windows wheel supplies PDFium and its dependency licenses, including
its BUILD_LICENSES directory listed below. Pillow also includes the
licenses of its bundled libraries. Some notices describe alternative
platforms and features that are not present in this distribution.

This software is based in part on the work of the Independent JPEG Group.
This software is based in part on the work of the FreeType Team (https://freetype.org/).
https://github.com/pypdfium2-team/pypdfium2

Additional native and Python package credits
---------------------------------------------

USearch 2.26.6 by Ash Vardanian and contributors uses Apache License 2.0.
See the wheel license below and licenses/pybind11.txt for pybind11.
https://github.com/unum-cloud/usearch/tree/v2.26.6

Hugging Face Tokenizers 0.22.2 uses Apache License 2.0.
See licenses/Apache-2.0.txt and licenses/tokenizers-dependencies.txt,
including PyO3 and the Oniguruma license. This Python extension is
separate from the model's tokenizer.json vocabulary and settings.
https://github.com/huggingface/tokenizers/tree/v0.22.2

The protobuf UTF-8 range library notice is in licenses/utf8-range.txt.
The ONNX Runtime third-party notices and the NumPy wheel's OpenBLAS,
LAPACK, GCC runtime exception and Microsoft notices are listed below.

The included tqdm Python source is unmodified. Its author notices and MIT
license appear with the wheel. See licenses/MPL-2.0.txt for the Mozilla
Public License 2.0 and the following link for the full upstream source.
https://pypi.org/project/tqdm/4.70.2/#files
"""
VC_NOTICE = """Microsoft Visual C++ runtime
----------------------------

Copyright © Microsoft Corporation. All rights reserved.
The following unmodified x64 files come from Microsoft.VC145.CRT,
Visual Studio 2026 Community, MSVC redistributable version 14.51.36231.
The applicable Microsoft terms govern these components.
NumPy separately ships an MSVC runtime library under numpy.libs.
See the NumPy wheel license file for its notice.
https://learn.microsoft.com/en-us/visualstudio/releases/2026/redistribution
https://visualstudio.microsoft.com/license-terms/
"""


def _verify(path, digest):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Missing license input or packaged component: {path.name}")
    with path.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != digest:
            raise ValueError(f"Unexpected component or notice: {path.name}")


def _wheels(site, inventory):
    lines = [
        "Python distributions and included license files",
        "-----------------------------------------------",
        "",
        "The following file locations are relative to python/Lib/site-packages/.",
        "Each link points to the corresponding upstream release on PyPI.",
        "",
    ]
    packages = {}
    for folder in site.glob("*.dist-info"):
        with (folder / "METADATA").open("rb") as f:
            meta = BytesHeaderParser().parse(f)
        name = re.sub(r"[-_.]+", "-", meta["Name"].lower())
        if name in packages or name not in inventory or meta["Version"] != inventory[name]["version"]:
            raise ValueError(f"Review the license obligations for {name} {meta['Version']}")
        packages[name] = inventory[name]
    missing = set(inventory) - packages.keys()
    if missing:
        raise ValueError(f"Missing wheel metadata: {sorted(missing)}")
    for name, item in sorted(packages.items()):
        version = item["version"]
        lines.append(f"{name} {version}  |  {item['terms']}")
        lines.append(f"  https://pypi.org/project/{name}/{version}/")
        if name == "tokenizers":
            lines.append("  See the Tokenizers credits above.")
        for rel, digest in item["files"].items():
            _verify(site / rel, digest)
            lines.append("  " + rel)
        lines.append("")
    return "\n".join(lines)


def _dotnet(root, inventory):
    if (root / "ShayFind.exe.config").is_file():
        lines = [
            "Microsoft .NET Framework application dependencies",
            "-------------------------------------------------",
            "",
            ".NET Framework itself is supplied by Windows. These NuGet libraries",
            "are copyright Microsoft Corporation and the .NET Foundation and",
            "contributors. See licenses/dotnet.txt, licenses/dotnet-maintenance.txt",
            "and licenses/dotnet-third-party.txt for the MIT licenses and notices.",
            "",
        ]
        for name, item in sorted(inventory["net48"].items()):
            _verify(root / (name + ".dll"), item["sha256"])
            lines.append(f"  {name}  {item['version']}")
            lines.append(f"  https://www.nuget.org/packages/{name}/{item['version']}")
        return "\n".join(lines) + "\n"
    if (root / "coreclr.dll").is_file():
        for name in ("LICENSE.txt", "ThirdPartyNotices.txt"):
            if not (root / "licenses/dotnet" / name).is_file():
                raise ValueError(f"Missing .NET Desktop {name}")
        return "The bundled .NET Desktop license and notices are in licenses/dotnet/.\n"
    if (root / "ShayFind.runtimeconfig.json").is_file():
        return "The .NET Desktop runtime is installed separately.\n"
    raise ValueError("Expected a staged Windows desktop build")


def write(root: Path, source: bool = False) -> Path:
    """Create a deterministic, readable index. Reject unreviewed versions and missing notices."""
    root = Path(root)
    inventory = json.loads((HERE / "inventory.json").read_text(encoding="utf-8"))
    parts = [
        "ShayFind | Third-party notices\n==============================\n",
        (
            "These notices cover bundled third-party materials. File paths are\n"
            "relative to the application folder unless otherwise indicated.\n"
        ),
    ]
    selected = set()
    model = root / "models/search/mini"
    if not source or model.exists():
        for name, digest in MODEL.items():
            _verify(model / name, digest)
        selected.add("Apache-2.0.txt")
        parts.append(MODEL_NOTICE)
    if source:
        parts.append(
            "This source distribution does not include Python or third-party runtime packages.\n"
        )
    else:
        selected.update(inventory["texts"])
        if not (root / "ShayFind.exe.config").is_file():
            selected = {n for n in selected if not n.startswith("dotnet")}
        _verify(root / "python/LICENSE.txt", inventory["python_license"])
        for name, digest in inventory["vcruntime"].items():
            _verify(root / "python" / name, digest)
        parts.extend(
            [
                WINDOWS_NOTICE,
                VC_NOTICE
                + "\n"
                + "\n".join("  python/" + name for name in inventory["vcruntime"])
                + "\n",
                _dotnet(root, inventory),
                _wheels(root / "python/Lib/site-packages", inventory["wheels"]),
            ]
        )
    if selected:
        lines = ["Sources of accompanying license texts", "-------------------------------------", ""]
        for name in sorted(selected):
            info = inventory["texts"][name]
            file = HERE / "texts" / name
            data = file.read_bytes().replace(b"\r\n", b"\n")
            if hashlib.sha256(data).hexdigest() != info["sha256"]:
                raise ValueError(f"Check local notice text {name}")
            dest = root / "licenses" / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
            lines.extend([f"  licenses/{name}", "  " + info["source"]])
        parts.append("\n".join(lines) + "\n")
    out = root / INDEX
    out.write_text("\n".join(parts), encoding="utf-8", newline="\n")
    return out


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("--source", action="store_true")
    args = parser.parse_args()
    print(write(args.stage, source=args.source))
