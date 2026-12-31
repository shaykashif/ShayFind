"""macOS and Linux local library policy and in-memory unlock state."""
import hashlib
import os
from pathlib import Path
import re
import secrets
import stat
import subprocess
import sys
import time

_key = None
_home = None


def set_session_key(home, key):
    global _key, _home
    if len(key) != 32:
        raise ValueError("No library key was supplied.")
    _home, _key = home, key


def session_key(home):
    if _key is None or _home != home:
        raise RuntimeError("Unlock this library first.")
    return _key


def unlock(home, password):
    """Only the public salt goes on disk. Send the raw key over a private pipe."""
    if not password:
        raise ValueError("Enter a library passphrase.")
    home.mkdir(mode=0o700, parents=True, exist_ok=True)
    if home.is_symlink() or home.stat().st_uid != os.getuid():
        raise PermissionError("Choose a private local profile.")
    home.chmod(0o700)
    salt_path = home / "library.salt"
    if not salt_path.exists():
        if (home / "catalog.db").exists():
            raise RuntimeError("Library salt missing. Restore it from your backup.")
        with salt_path.open("xb") as stream:
            stream.write(secrets.token_bytes(32))
    salt = salt_path.read_bytes()
    if len(salt) != 32:
        raise RuntimeError("Damaged library salt.")
    key = hashlib.scrypt(password.encode(), salt=salt, n=1 << 17, r=8, p=1,
                         maxmem=192 * 1024 * 1024, dklen=32)
    set_session_key(home, key)
    if (home / "catalog.db").exists():
        import catalog
        try:
            db = catalog.connect(home)
            try:
                db.execute("SELECT count(*) FROM sqlite_master").fetchone()
            finally:
                db.close()
        except catalog.sqlite.DatabaseError as exc:
            raise ValueError("Cannot unlock this library. Check your passphrase.") from exc
    return key


_LOCAL = {"ext2", "ext3", "ext4", "xfs", "btrfs", "tmpfs", "zfs", "vfat", "exfat",
          "ntfs3", "f2fs", "overlay", "ramfs", "iso9660", "udf", "squashfs"}
_mounts = {}
_next_check = 0.0


def _local_mounts():
    global _mounts, _next_check
    now = time.monotonic()
    if now >= _next_check:
        # Reject remote, FUSE/portal and automounted subtrees even when
        # nested inside an approved folder. Decode Linux mountinfo escapes.
        found = {}
        with open("/proc/self/mountinfo", encoding="utf-8", errors="surrogateescape") as mounts:
            for line in mounts:
                entry, fs = line.split(" - ", 1)
                root = re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), entry.split()[4])
                found[root] = fs.split()[0] in _LOCAL
        _mounts, _next_check = found, now + 1
    return _mounts


def checked(path, allowed, invalid):
    if path.anchor != "/" or len(path.parts) < 2:
        return None
    if path.parts[1].casefold() in {"etc", "usr", "boot", "dev", "run", "sys", "proc", "root",
                                   "opt", "sbin", "snap", "lib", "lib64", "applications", "system",
                                   "library", "network", "volumes", "net", "cores", "lost+found"}:
        return None
    if path.parts[1].casefold() in {"private", "var"} and path.parts[2:3] != ("tmp",):
        return None
    try:
        mac = sys.platform == "darwin"
        if mac and not (path.is_relative_to(Path.home()) or path.is_relative_to("/private/tmp")):
            return None
        mounts = {} if mac else _local_mounts()
        current = Path("/")
        local = mac or mounts.get("/", False)
        for part in path.parts[1:]:
            if not allowed(part.casefold()) or invalid.search(part) or part.casefold().endswith(
                (".app", ".bundle", ".framework", ".keychain-db", ".photoslibrary", ".desktop")
            ):
                return None
            current /= part
            local = mounts.get(str(current), local)
            if not local or (mac and part.casefold() in {"library", "icloud drive"}):
                return None
            info = current.lstat()
            if getattr(info, "st_flags", 0) & 0x40008000:  # dataless or hidden
                return None
            directory = stat.S_ISDIR(info.st_mode)
            if not directory and (current != path or not stat.S_ISREG(info.st_mode)):
                return None
        return path, directory
    except (OSError, ValueError):
        return None


def open_local(path, reveal, text, documents):
    mac = sys.platform == "darwin"
    if reveal:
        cmd = ["/usr/bin/open", "-R", path] if mac else ["/usr/bin/xdg-open", path.parent]
    elif path.suffix.casefold() in text or path.name.casefold() in {"readme", "license", "makefile", "dockerfile"}:
        if mac:
            cmd = ["/usr/bin/open", "-t", path]
        else:
            editor = next((Path("/usr/bin") / name for name in (
                "gnome-text-editor", "gedit", "kate", "kwrite", "mousepad", "xed", "pluma", "leafpad"
            ) if (Path("/usr/bin") / name).is_file()), None)
            if editor:
                cmd = [editor, path]
            elif path.suffix.casefold() in {".txt", ".md", ".csv", ".log"} and not os.access(path, os.X_OK):
                cmd = ["/usr/bin/xdg-open", path]
            else:
                raise ValueError("No supported text editor found. Use Show folder.")
    elif path.suffix.casefold() in documents and not os.access(path, os.X_OK):
        cmd = ["/usr/bin/open" if mac else "/usr/bin/xdg-open", path]
    else:
        raise ValueError("This file cannot be opened directly. Use Show folder.")
    subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                     stderr=subprocess.DEVNULL, start_new_session=True)
