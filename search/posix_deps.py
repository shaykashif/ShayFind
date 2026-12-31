"""Pinned POSIX dependencies for Python 3.12. Runtime never resolves packages or imports pip.

Use python -I search/posix_deps.py to select the local requirements file.
The two lockfiles use wheel URLs and hashes for --no-deps --require-hashes.
Only the developer option --check-pypi contacts PyPI.
"""

import hashlib
import json
import platform
import sys
from pathlib import Path

_HERE = Path(__file__).resolve().parent
_MANIFEST = _HERE / "posix_wheels.json"
_SHA256 = "7f675ea69c2234fded9f2831dd25ab96e51cbc1ce3f8d7804719ef845b1b61df"
_LOCKS = {
    "linux-x86_64": "591c9d78c1c721688c7c0d68c57c00a3b3827efc10c76e6e3b6b91e480ade7ac",
    "macos-arm64": "3e831a8cfbf92dcb3f89b0214a70d2ec1169165f785062049148235c0c74df7b",
}


def target():
    if sys.implementation.name != "cpython" or sys.version_info[:2] != (3, 12):
        raise RuntimeError("ShayFind requires CPython 3.12.")
    machine = platform.machine().lower()
    if sys.platform == "linux" and machine == "x86_64":
        libc, release = platform.libc_ver()
        if libc != "glibc" or tuple(map(int, release.split(".")[:2])) < (2, 28):
            raise RuntimeError("ShayFind requires glibc 2.28 or later on Linux.")
        return "linux-x86_64"
    if sys.platform == "darwin" and machine == "arm64":
        if int(platform.mac_ver()[0].split(".")[0]) < 14:
            raise RuntimeError("ShayFind requires macOS 14 or newer.")
        return "macos-arm64"
    raise RuntimeError("Use native CPython 3.12 for Apple Silicon or x86-64 Linux.")


def _checked(path, checksum):
    content = path.read_bytes().replace(b"\r\n", b"\n")
    if hashlib.sha256(content).hexdigest() != checksum:
        raise ValueError(f"Unexpected contents of {path.name}. Reinstall ShayFind.")
    return content


def requirements(system=None):
    """Return the verified core lockfile for this host or an explicit packaging target."""
    system = system or target()
    checksum = _LOCKS[system]
    path = _HERE / f"requirements-{system}.txt"
    _checked(path, checksum)
    return path


def wheels(pack, system=None):
    """Return fresh URL, size and SHA-256 records, as in pack_sources.wheels()."""
    if pack not in ("photos", "recordings"):
        raise ValueError(f"Unknown wheel pack: {pack}")
    return json.loads(_checked(_MANIFEST, _SHA256))[system or target()][pack]


def _check_pypi():
    """Cross-check the pinned URLs against upstream metadata without downloading payloads."""
    from concurrent.futures import ThreadPoolExecutor
    from urllib.request import Request, urlopen

    def check(item):
        url, sha = item["url"], item["sha256"]
        filename = url.rsplit("/", 1)[-1]
        project, version = filename.split("-")[:2]
        with urlopen(f"https://pypi.org/pypi/{project}/{version}/json", timeout=30) as page:
            release = json.load(page)
        matches = [f for f in release["urls"] if f["url"] == url and not f["yanked"]]
        if len(matches) != 1 or matches[0]["digests"]["sha256"] != sha:
            raise ValueError(f"Unexpected release for {filename}")
        expected = matches[0]["size"]
        if item.get("size", expected) != expected:
            raise ValueError(f"Unexpected size for {filename}")
        with urlopen(Request(url, method="HEAD"), timeout=30) as response:
            if response.url != url or int(response.headers["Content-Length"]) != expected:
                raise ValueError(f"Invalid URL or size for {filename}")

    with ThreadPoolExecutor(6) as pool:
        for system in _LOCKS:
            items = wheels("photos", system) + wheels("recordings", system)
            for line in requirements(system).read_text("utf-8").splitlines():
                if not line or line.startswith("#"):
                    continue
                source, sha = line.split(" --hash=sha256:")
                items.append({"url": source.split(" @ ")[1], "sha256": sha})
            list(pool.map(check, items))
            print(system, len(items), "wheels verified")


if __name__ == "__main__":
    if sys.argv[1:] == ["--check-pypi"]:
        _check_pypi()
    elif sys.argv[1:]:
        sys.exit("Usage: posix_deps.py [--check-pypi]")
    else:
        print(requirements())
