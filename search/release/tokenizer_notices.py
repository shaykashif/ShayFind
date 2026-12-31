"""Regenerate dependency notices for the pinned Hugging Face Tokenizers wheel.

Only maintainers need network access. The release build uses the checked-in
output. Never execute crate code or extract untrusted archives to disk.
"""

import hashlib
import io
import re
import tarfile
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.request import urlopen

HERE = Path(__file__).resolve().parent
LOCK = "https://raw.githubusercontent.com/huggingface/tokenizers/v0.22.2/bindings/python/Cargo.lock"
LOCK_SHA256 = "a3ff2022b3790e2f5863fe59732ab76da81dd75bc3a94905127206e87125170d"
NOTICE = re.compile(r"^(?:licen[sc]e|copying|copyright|notice|third[_-]party)(?:$|[._-])", re.IGNORECASE)


def checked(url, sha256):
    with urlopen(url, timeout=25) as response:
        data = response.read(16 * 1024 * 1024)
    if hashlib.sha256(data).hexdigest() != sha256:
        raise ValueError(f"Checksum mismatch for {url}")
    return data


def read_crate(item):
    name, version = item["name"], item["version"]
    key = f"{name}-{version}"
    url = f"https://static.crates.io/crates/{name}/{key}.crate"
    data = checked(url, item["checksum"])
    texts = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        meta = tomllib.loads(tar.extractfile(key + "/Cargo.toml").read().decode())["package"]
        if (meta["name"], meta["version"]) != (name, version):
            raise ValueError(f"Unexpected crate metadata in {url}")
        for entry in tar:
            path = entry.name.removeprefix(key + "/")
            if not entry.isfile() or not (
                NOTICE.match(path.rsplit("/", 1)[-1]) or path == meta.get("license-file")
            ):
                continue
            if entry.size > 512 * 1024:
                raise ValueError(f"Unexpected notice length in {key}")
            content = tar.extractfile(entry).read()
            try:
                text = content.decode("utf-8-sig")
            except UnicodeDecodeError:
                text = content.decode("latin-1")
            texts[path] = text.replace("\r\n", "\n")
    return (key, url, meta.get("license") or meta.get("license-file", ""), texts)


def generate():
    packages = tomllib.loads(checked(LOCK, LOCK_SHA256).decode())["package"]
    packages = [p for p in packages if "source" in p]
    if not all(p["source"] == "registry+https://github.com/rust-lang/crates.io-index" for p in packages):
        raise ValueError("Review unexpected Cargo sources")
    lines = [
        "Hugging Face Tokenizers 0.22.2 for Python",
        "",
        "This supplement includes published notices for dependencies listed in",
        "the Python binding's Cargo.lock. It also covers build tools and other",
        "platforms. Inclusion here does not imply a particular feature is enabled.",
        "The originating license expressions and any alternative terms are retained.",
        "",
        LOCK,
        "Cargo.lock SHA-256 " + LOCK_SHA256,
        "",
    ]
    unique = {}
    with ThreadPoolExecutor(5) as pool:
        for key, url, license_name, texts in pool.map(read_crate, packages):
            lines.extend([key + "    " + license_name, url])
            if not texts:
                print("Check missing license file", key, license_name, flush=True)
            for path, text in sorted(texts.items()):
                tag = unique.setdefault(text, len(unique) + 1)
                lines.append(f"  [{tag}] {path}")
            lines.append("")
    for text, tag in unique.items():
        lines.extend([f"------------- [{tag}] -------------", text, ""])
    return "\n".join(lines)


if __name__ == "__main__":
    text = generate()
    dest = HERE / "texts" / "tokenizers-dependencies.txt"
    dest.parent.mkdir(exist_ok=True)
    dest.write_text(text, encoding="utf-8", newline="\n")
    print(dest.name, len(text.encode()), "bytes")
