"""Pinned optional wheel sources for CPython 3.12 x64 on Windows.

The app only calls wheels() and never resolves dependencies online.
Developers can run this file explicitly with --check-pypi to verify the
pinned release metadata and URLs, or --refresh to regenerate the reviewed
list from requirements.txt. Neither command fetches wheel payloads.
"""

import hashlib
import json
from pathlib import Path

_MANIFEST = Path(__file__).with_name("pack_wheels.json")
_SHA256 = "9d232710c7ebfa559f19c8ffcf4a7aa299c494ad057bede11df2c61b10c328fb"
# Optional Windows components. Offline transcription never uses Xet.
_PACKS = {
    "photos": ("exifread", "pi-heif", "rawpy"),
    "recordings": (
        "anyio",
        "av",
        "certifi",
        "click",
        "ctranslate2",
        "faster-whisper",
        "filelock",
        "fsspec",
        "h11",
        "httpcore",
        "httpx",
        "huggingface-hub",
        "idna",
        "kaldi-native-fbank",
        "pyyaml",
    ),
}


def _digest(data):
    encoded = json.dumps(data, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(encoded).hexdigest()


def wheels(pack: str) -> list[dict]:
    """Return fresh, trusted download records without importing any package manager."""
    if pack not in _PACKS:
        raise ValueError(f"Unknown wheel pack: {pack}")
    data = json.loads(_MANIFEST.read_text(encoding="utf-8"))
    if _digest(data) != _SHA256:
        raise ValueError("Unexpected optional wheel manifest")
    return data[pack]


def _pypi_wheel(name, version, priority):
    """Developer tool. Use the PyPI release endpoint and check the artifact by HEAD."""
    from urllib.request import Request, urlopen

    from packaging.specifiers import SpecifierSet
    from packaging.utils import parse_wheel_filename
    from packaging.version import Version

    release = f"https://pypi.org/pypi/{name}/{version}/json"
    with urlopen(release, timeout=20) as response:
        files = json.load(response)["urls"]
    matches = []
    for file in files:
        if file["packagetype"] != "bdist_wheel" or file["yanked"]:
            continue
        project, found, _, tags = parse_wheel_filename(file["filename"])
        if project != name or found != Version(version):
            continue
        if not SpecifierSet(file["requires_python"] or "").contains("3.12.5"):
            continue
        eligible = tags.intersection(priority)
        if eligible:
            matches.append((min(priority[tag] for tag in eligible), file))
    if not matches:
        raise ValueError(f"No compatible wheel for {name}=={version}")
    file = min(matches, key=lambda item: (item[0], item[1]["filename"]))[1]
    url, size, sha = file["url"], file["size"], file["digests"]["sha256"]
    if (
        not url.startswith("https://files.pythonhosted.org/packages/")
        or url.rsplit("/", 1)[-1] != file["filename"]
    ):
        raise ValueError(f"Unexpected wheel URL for {name}")
    if type(size) is not int or size <= 0 or len(sha) != 64 or len(bytes.fromhex(sha)) != 32:
        raise ValueError(f"Invalid PyPI release metadata for {name}")
    with urlopen(Request(url, method="HEAD"), timeout=20) as response:
        if (
            response.status != 200
            or response.url != url
            or int(response.headers["Content-Length"]) != size
        ):
            raise ValueError(f"Wheel URL or size mismatch for {name}")
    return {"name": name, "url": url, "sha256": sha, "size": size}


def _main():
    import argparse
    from concurrent.futures import ThreadPoolExecutor

    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check-pypi", action="store_true")
    mode.add_argument("--refresh", action="store_true")
    args = parser.parse_args()

    from packaging.tags import compatible_tags, cpython_tags

    # Resolve against the packaged interpreter even on a different build host.
    platforms = ["win_amd64"]
    tags = [
        *cpython_tags((3, 12), abis=["cp312"], platforms=platforms),
        *compatible_tags((3, 12), interpreter="cp312", platforms=platforms),
    ]
    priority = {tag: rank for rank, tag in enumerate(tags)}
    pins = dict(
        line.split("==")
        for line in _MANIFEST.with_name("requirements.txt").read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.startswith("#")
    )
    with ThreadPoolExecutor(4) as pool:
        pending = {
            name: pool.submit(_pypi_wheel, name, pins[name], priority)
            for names in _PACKS.values()
            for name in names
        }
        data = {pack: [pending[name].result() for name in names] for pack, names in _PACKS.items()}
    if args.refresh:
        _MANIFEST.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8", newline="\n")
        print("Review the manifest and pin the following _SHA256 in pack_sources.py")
        print(_digest(data))
    else:
        for pack, rows in data.items():
            if wheels(pack) != rows:
                raise ValueError(f"PyPI metadata changed for {pack}")
            print(pack, len(rows), "wheels,", sum(item["size"] for item in rows), "bytes verified")


if __name__ == "__main__":
    _main()
