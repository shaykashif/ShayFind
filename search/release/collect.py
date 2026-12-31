"""Maintainer-only inventory of verified local package notices.

Run with the pinned .search-env Python on Windows after the net48 restore.
No install, extraction or build occurs. Explicit --refresh fetches license
texts from upstream, replacing the local notice inputs for review. Release
assembly uses notices.py and is entirely offline.
"""

import argparse
import hashlib
import json
import os
import re
import sys
import xml.etree.ElementTree as ET
from importlib import metadata
from pathlib import Path
from urllib.request import urlopen

HERE = Path(__file__).resolve().parent
SITE = HERE.parents[1] / ".search-env/Lib/site-packages"
TEXTS = HERE / "texts"
RAW = "https://raw.githubusercontent.com/"
SOURCES = {
    "Apache-2.0.txt": "https://www.apache.org/licenses/LICENSE-2.0.txt",
    "MPL-2.0.txt": "https://www.mozilla.org/media/MPL/2.0/index.815ca599c9df.txt",
    "SQLCipher.txt": RAW + "sqlcipher/sqlcipher/v4.22.0/LICENSE.md",
    "OpenSSL.txt": RAW + "openssl/openssl/openssl-3.5.10/LICENSE.txt",
    "OpenSSL-3.5-authors.txt": RAW + "openssl/openssl/openssl-3.5.10/AUTHORS.md",
    "OpenSSL-3.0-authors.txt": RAW + "openssl/openssl/openssl-3.0.13/AUTHORS.md",
    "python-incorporated.txt": RAW + "python/cpython/v3.12.5/Doc/license.rst",
    "expat.txt": RAW + "python/cpython/v3.12.5/Modules/expat/COPYING",
    "xz.txt": RAW + "tukaani-project/xz/v5.2.5/COPYING",
    "zlib.txt": RAW + "madler/zlib/v1.3.1/LICENSE",
    "pybind11.txt": RAW + "pybind/pybind11/v3.0.1/LICENSE",
    "utf8-range.txt": RAW + "protocolbuffers/protobuf/v37.1/third_party/utf8_range/LICENSE",
    "dotnet.txt": RAW + "dotnet/dotnet/4099f83977f4d29604a9aeb971fb0a7bc1d5f699/LICENSE.TXT",
    "dotnet-maintenance.txt": RAW
    + "dotnet/maintenance-packages/f62ca0009b038cab4725a720f386623a969d73ad/LICENSE",
}
NUGETS = {
    "Microsoft.Bcl.AsyncInterfaces": "10.0.13",
    "System.Buffers": "4.6.1",
    "System.IO.Pipelines": "10.0.13",
    "System.Memory": "4.6.3",
    "System.Numerics.Vectors": "4.6.1",
    "System.Runtime.CompilerServices.Unsafe": "6.1.2",
    "System.Text.Encodings.Web": "10.0.13",
    "System.Text.Json": "10.0.13",
    "System.Threading.Tasks.Extensions": "4.6.3",
}
WHEELS = {
    "colorama": "BSD-3-Clause",
    "defusedxml": "PSF-2.0",
    "flatbuffers": "Apache-2.0",
    "numpy": "BSD-3-Clause, 0BSD, MIT and CC0-1.0 plus bundled library terms",
    "onnxruntime": "MIT plus third-party notices",
    "packaging": "Apache-2.0 OR BSD-2-Clause",
    "pillow": "MIT-CMU plus bundled library terms",
    "protobuf": "BSD-3-Clause",
    "pypdfium2": "Apache-2.0 OR BSD-3-Clause plus PDFium and third-party licenses",
    "sqlcipher3": "zlib-style wrapper plus SQLCipher and OpenSSL terms",
    "tokenizers": "Apache-2.0 plus dependency notices",
    "tqdm": "MPL-2.0 AND MIT",
    "typing-extensions": "PSF-2.0",
    "usearch": "Apache-2.0",
    "watchdog": "Apache-2.0",
    "winrt-runtime": "MIT",
    **{
        "winrt-windows-" + suffix: "MIT"
        for suffix in (
            "foundation",
            "foundation-collections",
            "globalization",
            "graphics-imaging",
            "media-ocr",
            "storage",
            "storage-streams",
        )
    },
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def collect_wheels():
    result = {}
    for dist in metadata.distributions(path=[str(SITE)]):
        name = re.sub(r"[-_.]+", "-", dist.name.lower())
        if name not in WHEELS:
            continue
        documents = {}
        for path in dist.files:
            if not path.parts[0].endswith(".dist-info") and name != "onnxruntime":
                continue
            if "licenses" not in path.parts and not path.name.lower().startswith(
                ("copyright", "license", "licence", "copying", "thirdparty", "notice", "authors")
            ):
                continue
            file = path.locate()
            if not file.resolve().is_relative_to(SITE) or not path.hash or path.hash.mode != "sha256":
                raise ValueError(f"Unexpected wheel record {path}")
            documents[path.as_posix()] = digest(file.read_bytes())
        if not documents and name != "tokenizers":
            raise ValueError(f"Missing license files for {name}")
        result[name] = {"version": dist.version, "terms": WHEELS[name], "files": documents}
    if set(WHEELS) - result.keys():
        raise ValueError("Missing expected distributions")
    return result


def collect_dotnet():
    cache = Path(os.environ.get("NUGET_PACKAGES", Path.home() / ".nuget/packages"))
    result = {}
    texts = set()
    for name, version in NUGETS.items():
        folder = cache / name.lower() / version
        nuspec = ET.parse(folder / (name.lower() + ".nuspec"))
        if nuspec.findtext(".//{*}license") != "MIT":
            raise ValueError(f"Review NuGet license for {name}")
        file = folder / "lib/net462" / (name + ".dll")
        result[name] = {"version": version, "sha256": digest(file.read_bytes())}
        for path in folder.iterdir():
            if path.is_file() and path.name.lower().startswith(("third", "licen", "notice")):
                texts.add(path.read_bytes().replace(b"\r\n", b"\n"))
    if len(texts) != 1:
        raise ValueError("NuGet notices have changed. Review each package.")
    (TEXTS / "dotnet-third-party.txt").write_bytes(texts.pop())
    return result


def collect_vcruntime():
    directory = (
        Path(os.environ["ProgramFiles"])
        / "Microsoft Visual Studio/18/Community/VC/Redist/MSVC/14.51.36231/x64/Microsoft.VC145.CRT"
    )
    return {
        name: digest((directory / name).read_bytes())
        for name in ("msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll", "vcruntime140_1.dll")
    }


def fetch(url):
    with urlopen(url, timeout=20) as stream:
        data = stream.read(256 * 1024)
    if len(data) < 200 or len(data) >= 256 * 1024 or b"<html" in data.lower():
        raise ValueError(f"Unexpected license content from {url}")
    return data.replace(b"\r\n", b"\n")


def refresh():
    if sys.version_info[:3] != (3, 12, 5) or sys.platform != "win32":
        raise ValueError("Recheck CPython and native dependency versions before updating the inventory")
    TEXTS.mkdir(exist_ok=True)
    inventory = {
        "wheels": collect_wheels(),
        "net48": collect_dotnet(),
        "vcruntime": collect_vcruntime(),
        "python_license": digest((Path(sys.base_prefix) / "LICENSE.txt").read_bytes()),
    }
    for name, url in SOURCES.items():
        data = fetch(url)
        if name == "python-incorporated.txt":
            data = data[data.index(b"Licenses and Acknowledgements for Incorporated Software") :]
        (TEXTS / name).write_bytes(data)
    if fetch(RAW + "openssl/openssl/openssl-3.0.13/LICENSE.txt") != (TEXTS / "OpenSSL.txt").read_bytes():
        raise ValueError("Review the two OpenSSL versions independently")
    sources = {
        **SOURCES,
        "dotnet-third-party.txt": "https://www.nuget.org/packages/System.Text.Json/10.0.13",
        "tokenizers-dependencies.txt": RAW + "huggingface/tokenizers/v0.22.2/bindings/python/Cargo.lock",
    }
    inventory["texts"] = {
        name: {"source": url, "sha256": digest((TEXTS / name).read_bytes())}
        for name, url in sources.items()
    }
    (HERE / "inventory.json").write_text(
        json.dumps(inventory, sort_keys=True, indent=2) + "\n", encoding="utf-8", newline="\n"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--refresh", action="store_true", required=True)
    parser.parse_args()
    refresh()
