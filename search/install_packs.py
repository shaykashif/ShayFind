"""Separate, user-initiated download process. Never receives a query or catalog path."""

import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
from pathlib import Path, PurePosixPath
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener
from zipfile import ZipFile, BadZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import packs
if os.name == "nt":
    from pack_sources import wheels
else:
    from posix_deps import target as posix_target, wheels

MODELS_SHA256 = "9a8cfda7ed63933ca94e30f90a2837a6fce6824e51de510c31beb22cabdba6e4"
RUNTIME_FILES = {
    "llama-completion.exe", "llama-completion-impl.dll", "llama-common.dll", "llama.dll",
    "ggml.dll", "ggml-base.dll", "libomp.dll", "LICENSE-LLVM-OpenMP",
}
MIB = 1 << 20
POSIX_RUNTIMES = {
    "linux-x86_64": (
        "ubuntu-x64", 24874296, "231c2c3a7c6390f41f88a6de35aaa21fc6e6fc969e66981aeb3eecc79ab25884",
    ),
    "macos-arm64": (
        "macos-arm64", 17968692, "c9f4df19633a383999d9821a9293bfccdfee9f6465f95b92e5dd751756788621",
    ),
}


class SetupError(Exception):
    pass


def plan():
    data = json.loads(Path(__file__).with_name("pack_models.json").read_text("utf-8"))
    encoded = json.dumps(data, sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(encoded).hexdigest() != MODELS_SHA256:
        raise SetupError("Damaged model list. Reinstall ShayFind.")
    if os.name != "nt":
        try:
            platform, size, sha = POSIX_RUNTIMES[posix_target()]
        except RuntimeError as exc:
            raise SetupError(str(exc)) from exc
        runtime = next(item for item in data["assistant"] if item["path"] == "runtime.zip")
        runtime.update(
            path="runtime.tar.gz", size=size, sha256=sha,
            url=f"https://github.com/ggml-org/llama.cpp/releases/download/b13791/llama-b13791-bin-{platform}.tar.gz",
        )
    for key in ("photos", "recordings"):
        for item in wheels(key):
            data[key].append(dict(item, path=item["name"] + ".whl"))
    return data


def check_url(url):
    parts = urlsplit(url)
    host = parts.hostname or ""
    if (parts.scheme != "https" or parts.username or parts.password or parts.port not in (None, 443)
            or not (host in {"huggingface.co", "files.pythonhosted.org", "github.com",
                             "raw.githubusercontent.com", "release-assets.githubusercontent.com",
                             "objects.githubusercontent.com"} or host.endswith(".hf.co"))):
        raise SetupError("Unexpected download address. Nothing was installed.")
    return url


class VerifiedRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return super().redirect_request(req, fp, code, msg, headers, check_url(newurl))


def fetch(item, path, report, check_cancel):
    if os.name == "nt":
        opener = build_opener(VerifiedRedirect)
    else:
        # Standalone Python on macOS may have no system PEM bundle.
        import certifi
        import ssl
        from urllib.request import HTTPSHandler
        context = ssl.create_default_context()
        context.load_verify_locations(cafile=certifi.where())
        opener = build_opener(VerifiedRedirect, HTTPSHandler(context=context))
    request = Request(check_url(item["url"]), headers={"User-Agent": "ShayFind-ModelSetup/1"})
    for attempt in range(3):
        check_cancel()
        try:
            received = 0
            digest = hashlib.sha256()
            with opener.open(request, timeout=25) as response, path.open("wb") as output:
                check_url(response.url)
                if response.status != 200:
                    raise SetupError("The download was incomplete. Try again.")
                while chunk := response.read(256 * 1024):
                    check_cancel()
                    received += len(chunk)
                    if received > item["size"]:
                        raise SetupError("Unexpected download size. Nothing was installed.")
                    output.write(chunk)
                    digest.update(chunk)
                    report(received)
            if received != item["size"]:
                raise OSError("Short download")
            if digest.hexdigest() != item["sha256"]:
                raise SetupError("Checksum verification failed. Nothing was installed.")
            return
        except OSError as exc:
            if attempt == 2:
                raise SetupError("Download failed. Check your connection and available space, then retry.") from exc
            time.sleep(0.5 * (attempt + 1))


def unpack_posix(archive, destination, system, check_cancel):
    """Extract only pinned completion binaries. Never follow an archive link."""
    mac = system == "macos-arm64"
    required = {"llama-completion", "libllama-completion-impl." + ("dylib" if mac else "so")}
    libraries = {"libllama": "1.2.0", "libllama-common": "1.2.0",
                 "libggml": "1.3.0", "libggml-base": "1.3.0"}
    if mac:
        # The macOS binary directly links these libraries, including the RPC
        # backend. No server executable or RPC configuration is installed.
        for backend in ("cpu", "blas", "metal", "rpc"):
            libraries["libggml-" + backend] = "1.3.0"
    else:
        architectures = (
            "alderlake cannonlake cascadelake cooperlake haswell icelake ivybridge "
            "piledriver sandybridge sapphirerapids skylakex sse42 x64 zen4"
        )
        required.update(f"libggml-cpu-{arch}.so" for arch in architectures.split())
    aliases = {}
    for name, version in libraries.items():
        full = f"{name}.{version}.dylib" if mac else f"{name}.so.{version}"
        required.add(full)
        aliases[full] = ((name + ".1.dylib", name + ".dylib") if mac
                         else (name + ".so.1", name + ".so"))

    destination.mkdir(exist_ok=True, parents=True)
    if destination.is_symlink() or not destination.is_dir():
        raise SetupError("Invalid assistant directory.")
    remaining = 256 * MIB
    with tarfile.open(archive, "r|gz") as bundle:
        for member in bundle:
            check_cancel()
            name = PurePosixPath(member.name).name
            if name not in required or member.name != "llama-b13791/" + name:
                continue
            if not member.isreg() or not 0 < member.size <= remaining:
                raise SetupError("Unexpected assistant archive contents.")
            remaining -= member.size
            target = destination / name
            with bundle.extractfile(member) as src, target.open("xb") as dst:
                shutil.copyfileobj(src, dst, 256 * 1024)
            if target.stat().st_size != member.size:
                raise SetupError("Incomplete assistant runtime.")
            target.chmod(0o700 if name == "llama-completion" else 0o600)
            required.remove(name)
    if required:
        raise SetupError("Incomplete assistant runtime.")
    # Rebuild the known library names using only regular files just written.
    # The archive's own symlink/hardlink targets are never consulted.
    for full, names in aliases.items():
        source = destination / full
        if not stat.S_ISREG(source.lstat().st_mode):
            raise SetupError("Invalid assistant library.")
        for name in names:
            os.link(source, destination / name, follow_symlinks=False)


def verify_posix_runtime(folder):
    try:
        if sys.platform == "linux":
            # The Linux launcher loads OpenMP only when using a CPU backend,
            # so even a successful --version may hide a missing libgomp.
            import ctypes

            ctypes.CDLL(str(folder / "libggml-cpu-x64.so"))
        subprocess.run(
            [str(folder / "llama-completion"), "--offline", "--version"],
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            cwd=folder, env={}, check=True, timeout=15,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        message = ("The assistant needs glibc 2.34+, libstdc++ (GCC 12+), OpenSSL 3 and libgomp."
                   if sys.platform == "linux" else "The assistant could not start on this Mac.")
        raise SetupError(message) from exc


def unpack(archive, destination, runtime, check_cancel):
    # Only verified wheels and the pinned llama.cpp archive get here. Do not run
    # packaging code, dependency resolution, scripts or .pth startup hooks.
    extracted = set()
    with ZipFile(archive) as z:
        if sum(i.file_size for i in z.infolist()) > 512 * MIB:
            raise SetupError("Unexpected archive size.")
        for info in z.infolist():
            check_cancel()
            if info.is_dir():
                continue
            path = PurePosixPath(info.filename)
            if (not path.parts or path.is_absolute() or ".." in path.parts or ":" in info.filename
                    or "\\" in info.filename or any(p.endswith((" ", ".")) for p in path.parts)):
                raise SetupError("Unsafe archive path.")
            if runtime:
                if len(path.parts) != 1 or not (
                    path.name in RUNTIME_FILES or (path.name.startswith("ggml-cpu-") and path.suffix == ".dll")
                ):
                    continue
            else:
                if path.parts[0].endswith(".data"):
                    if len(path.parts) < 3 or path.parts[1] not in {"purelib", "platlib"}:
                        continue
                    path = PurePosixPath(*path.parts[2:])
                if (path.suffix.lower() in {".pth", ".pyc", ".exe", ".pdb"} or
                        {"__pycache__", "tests", "test", "examples"}.intersection(path.parts)):
                    continue
            target = destination / path
            if not target.resolve().is_relative_to(destination.resolve()):
                raise SetupError("Invalid package layout.")
            target.parent.mkdir(parents=True, exist_ok=True)
            with z.open(info) as source, target.open("xb") as output:
                shutil.copyfileobj(source, output, 256 * 1024)
            extracted.add(path.name)
    if runtime and not RUNTIME_FILES.issubset(extracted):
        raise SetupError("Incomplete assistant runtime.")


def install(key, report, cancelled):
    if key not in packs.GROUPS:
        raise SetupError("Unknown pack.")
    if packs.has_pack(key):
        return
    items = plan()[key]
    total = sum(item["size"] for item in items)
    parent = packs.STORE
    for directory in (packs.PROFILE, parent.parent, parent):
        if directory.is_symlink() or directory.is_junction():
            raise SetupError("Model storage must be a local folder.")
        directory.mkdir(exist_ok=True, parents=True, mode=0o700)
        if not packs.regular(directory):
            raise SetupError("Model storage must be a local folder.")
    target = packs.pack_folder(key)
    if target.exists():
        raise SetupError("The installed pack is incomplete. Check the model folder before reinstalling.")
    if shutil.disk_usage(parent).free < total + (210 if key == "recordings" else 90) * MIB:
        raise SetupError("Free up disk space and try again.")

    def check_cancel():
        if cancelled.is_set():
            raise SetupError("Download cancelled.")

    done = 0
    report(0, total, "Downloading")
    with tempfile.TemporaryDirectory(dir=parent, prefix="setup-") as temp:
        stage = Path(temp) / "pack"
        for item in items:
            check_cancel()
            relative = item["path"]
            archive = relative.endswith((".whl", ".zip", ".tar.gz"))
            local = Path(temp) / relative if archive else stage / relative
            local.parent.mkdir(parents=True, exist_ok=True)
            fetch(item, local, lambda count: report(done + count, total, "Downloading"), check_cancel)
            done += item["size"]
            if archive:
                if relative == "runtime.tar.gz":
                    unpack_posix(local, stage / "assistant", posix_target(), check_cancel)
                    verify_posix_runtime(stage / "assistant")
                else:
                    runtime = relative == "runtime.zip"
                    unpack(local, stage / ("assistant" if runtime else "lib"), runtime, check_cancel)
                local.unlink()
        report(done, total, "Verifying")
        files = {f.relative_to(stage).as_posix(): f.stat().st_size for f in stage.rglob("*") if f.is_file()}
        (stage / "installed.json").write_text(json.dumps(dict(pack=key, files=files)), "utf-8")
        if not packs.installed(stage, key):
            raise SetupError("Pack verification failed.")
        check_cancel()
        stage.rename(target)


def emit(**value):
    print(json.dumps(value), flush=True)


def main():
    key = sys.argv[1] if len(sys.argv) == 2 else ""
    cancelled = threading.Event()
    last = 0

    def report(received, total, stage):
        nonlocal last
        now = time.monotonic()
        if now - last > 0.08 or received == total:
            last = now
            emit(progress=dict(received=received, total=total, stage=stage))

    def monitor():
        # The desktop closes the pipe on cancellation or exit.
        try:
            os.read(sys.stdin.fileno(), 1)
        finally:
            cancelled.set()

    try:
        if key == "list":
            emit(complete=True, packs=[
                dict(id=k, bytes=sum(item["size"] for item in items), installed=packs.has_pack(k))
                for k, items in plan().items()
            ])
        else:
            threading.Thread(target=monitor, daemon=True).start()
            install(key, report, cancelled)
            emit(complete=True)
        return 0
    except SetupError as exc:
        emit(error=str(exc))
    except (OSError, BadZipFile, tarfile.TarError, ValueError, KeyError):
        emit(error="Could not install the pack. Check storage and permissions, then retry.")
    return 1


if __name__ == "__main__":
    sys.exit(main())
