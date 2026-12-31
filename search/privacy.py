"""Local file policy, explicit user actions and current-user Windows DPAPI."""

from __future__ import annotations

import ctypes as ct
import math
import os
import re
import stat
import subprocess
from ctypes import wintypes as wt
from pathlib import Path

if os.name == "nt":
    _kernel = ct.WinDLL("kernel32", use_last_error=True)
    _crypt = ct.WinDLL("crypt32", use_last_error=True)
    _shell = ct.WinDLL("shell32", use_last_error=True)
    _ole = ct.WinDLL("ole32", use_last_error=True)


    def _bind(fn, result, *args):
        fn.argtypes = args
        fn.restype = result
        return fn


    _drive_type = _bind(_kernel.GetDriveTypeW, wt.UINT, wt.LPCWSTR)
    _device = _bind(_kernel.QueryDosDeviceW, wt.DWORD, wt.LPCWSTR, wt.LPWSTR, wt.DWORD)
    _attributes = _bind(_kernel.GetFileAttributesW, wt.DWORD, wt.LPCWSTR)
    _long_name = _bind(_kernel.GetLongPathNameW, wt.DWORD, wt.LPCWSTR, wt.LPWSTR, wt.DWORD)
    _system_dir = _bind(_kernel.GetSystemDirectoryW, wt.UINT, wt.LPWSTR, wt.UINT)
    _special_dir = _bind(
        _shell.SHGetFolderPathW, ct.c_long, wt.HWND, ct.c_int, wt.HANDLE, wt.DWORD, wt.LPWSTR
    )

# Read attributes only, parent first. Resolving or stat'ing the whole path up
# front could follow a junction to a share or hydrate an offline placeholder.
_UNSAFE = (
    stat.FILE_ATTRIBUTE_REPARSE_POINT
    | stat.FILE_ATTRIBUTE_OFFLINE
    | stat.FILE_ATTRIBUTE_DEVICE
    | stat.FILE_ATTRIBUTE_SYSTEM
    | 0x40000
    | 0x400000
)  # RECALL_ON_OPEN, RECALL_ON_DATA_ACCESS
_INVALID = 0xFFFFFFFF
_BLOCKED = {
    "windows",
    "windows.old",
    "system32",
    "syswow64",
    "program files",
    "program files (x86)",
    "programdata",
    "system volume information",
    "recovery",
    "msocache",
    "perflogs",
    "windowsapps",
    "config.msi",
    "node_modules",
    "bower_components",
    "site-packages",
    "dist-packages",
    "venv",
    "vendor",
    "packages",
    "__pycache__",
    "target",
    "build",
    "dist",
    "bin",
    "obj",
    "cache",
    "caches",
    "deriveddata",
    "pods",
    "secrets",
    "credentials",
    "keychains",
    "keyrings",
    "passwords",
    "ntuser.dat",
    "desktop.ini",
    "thumbs.db",
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "login data",
    "web data",
    "cookies",
    "shadow",
}
_SENSITIVE = re.compile(
    r"(?:^|[_. -])(?:passwords?|passwd|passphrases?|credentials?|secrets?|"
    r"api[ _-]?keys?|access[ _-]?keys?|private[ _-]?keys?|client[ _-]?secrets?|"
    r"(?:access|refresh|auth|api)?tokens?|id_(?:rsa|dsa|ecdsa|ed25519)|service[ _-]?accounts?|"
    r"recovery[ _-]?(?:keys?|codes?)|seed[ _-]?phrase)(?:$|[_. -])"
)
_NEVER = tuple(
    """
    .pfx .p12 .pem .key .ppk .jks .keystore .kdbx .kdb .gpg .asc .ovpn
    .rdp .env .netrc .npmrc .dpapi .lnk .url .website .scf .library-ms .search-ms
    .searchconnector-ms .settingcontent-ms .exe .com .dll .scr .pif .msi .msp
    .msix .appx .cpl .sys .hta .application .chm .msc .jar .reg .gadget
""".split()
)
_INVALID_NAME = re.compile(r'[\x00-\x1f<>:"/\\|?*\u202a-\u202e\u2066-\u2069]')
_LOCAL_TEMP = Path(os.environ.get("LOCALAPPDATA", ".")) / "Temp"


def _local(drive: str) -> bool:
    # Reject remote mappings and SUBST aliases before touching the path.
    target = ct.create_unicode_buffer(1024)
    return (
        bool(_device(drive, target, len(target)))
        and target.value.lower().startswith((r"\device\harddiskvolume", r"\device\cdrom"))
        and _drive_type(drive + "\\") in (2, 3, 5)
    )  # removable, fixed, CD-ROM


def _allowed_name(part: str) -> bool:
    return (
        not part.startswith((".", "$", "~$"))
        and part not in _BLOCKED
        and not _SENSITIVE.search(part)
        and not part.startswith(("ntuser.dat.", "id_ed25519", "id_rsa"))
        and not part.endswith(_NEVER)
    )


def _checked(path: Path) -> tuple[Path, bool] | None:
    path = Path(path)
    if os.name != "nt":
        from unix_local import checked
        return checked(path, _allowed_name, _INVALID_NAME)
    if (
        not path.is_absolute()
        or not re.fullmatch("[a-zA-Z]:", path.drive)
        or len(path.parts) < 2
        or not _local(path.drive)
    ):
        return None

    current = path.anchor
    for i, part in enumerate(path.parts[1:], 1):
        if part.endswith((" ", ".")) or _INVALID_NAME.search(part) or Path(part).is_reserved():
            return None
        current = os.path.join(current, part)
        attrs = _attributes(current)
        if attrs == _INVALID or attrs & _UNSAFE:
            return None
        if attrs & stat.FILE_ATTRIBUTE_HIDDEN and part.lower() != "appdata":
            return None
        directory = bool(attrs & stat.FILE_ATTRIBUTE_DIRECTORY)
        if i < len(path.parts) - 1 and not directory:
            return None

    # Check real names too, including 8.3 aliases. The normal user TEMP is
    # sometimes represented by a short profile name in Windows environments.
    buf = ct.create_unicode_buffer(512)
    n = _long_name(current, buf, len(buf))
    if n > len(buf):
        buf = ct.create_unicode_buffer(n)
        n = _long_name(current, buf, len(buf))
    if not 0 < n < len(buf):
        return None
    full = Path(buf.value)
    if len(full.parts) != len(path.parts):
        return None
    for i, part in enumerate(full.parts[1:], 1):
        name = part.casefold()
        if part.endswith((" ", ".")) or _INVALID_NAME.search(part):
            return None
        if name == "appdata":
            if not (
                full != _LOCAL_TEMP
                and full.is_relative_to(_LOCAL_TEMP)
                and i == len(_LOCAL_TEMP.parts) - 3
            ):
                return None
        elif not _allowed_name(name):
            return None
    return full, directory


def allow(path: Path) -> bool:
    """Recheck every component. No cached permission survives a rescan."""
    return _checked(path) is not None


def safe_root(path: Path) -> Path:
    result = _checked(path)
    if result is None or not result[1]:
        raise ValueError(
            "Choose an existing local folder below a drive root. "
            "System, hidden, linked, cloud-only, dependency and "
            "credential locations are excluded."
        )
    return result[0]


# Only an explicit UI action may invoke open_file. Never pass extracted text,
# a URL, or the contents of a shortcut to the shell.
_TEXT = set(
    """
    .txt .md .markdown .rst .org .tex .log .csv .tsv .json .jsonl .yaml .yml
    .toml .ini .cfg .conf .xml .html .htm .css .scss .svg .sql .ipynb .py
    .pyi .pyw .js .jsx .ts .tsx .mjs .cjs .rs .go .c .cpp .cc .cxx .h .hpp
    .cs .csproj .java .kt .kts .rb .php .swift .lua .sh .bat .cmd .ps1 .r
    .dart .vue .svelte .srt .vtt .ass .vbs .pl .scala .fs .vb .gradle
""".split()
)
_MEDIA = set(
    """
    .mp3 .m4a .flac .ogg .oga .opus .wav .aac .wma .aiff .aif .m4b .webm
    .mp4 .mov .mkv .avi .m4v .mpg .mpeg .wmv .flv .mts .m2ts .3gp
""".split()
)
_DOCUMENTS = set(
    """
    .pdf .docx .xlsx .pptx .odt .ods .odp .jpg .jpeg .jpe .png .webp .bmp
    .gif .heic .heif .avif .tif .tiff .dng .cr2 .cr3 .nef .arw .orf .raf
    .rw2 .pef .srw .nrw .raw .3fr .rwl .sr2 .jfif
""".split()
)


def _reveal(path: Path) -> None:
    # Select an item by shell ID, avoiding Explorer's command-line parser.
    create = _bind(_shell.ILCreateFromPathW, ct.c_void_p, wt.LPCWSTR)
    select = _bind(
        _shell.SHOpenFolderAndSelectItems, ct.c_long, ct.c_void_p, wt.UINT, ct.c_void_p, wt.DWORD
    )
    release = _bind(_shell.ILFree, None, ct.c_void_p)
    hr = _ole.CoInitialize(None)
    if hr < 0 and hr != -2147417850:  # RPC_E_CHANGED_MODE means COM is ready.
        raise OSError("Could not initialize Explorer")
    try:
        item = create(str(path))
        if not item:
            raise OSError("Explorer could not locate this file")
        try:
            if select(item, 0, None, 0) < 0:
                raise OSError("Explorer could not show this file")
        finally:
            release(item)
    finally:
        if hr >= 0:
            _ole.CoUninitialize()


def _vlc() -> Path | None:
    # Only use system Program Files locations. Never search PATH or the
    # selected directory for a player with a familiar executable name.
    buf = ct.create_unicode_buffer(260)
    for csidl in (0x26, 0x2A):  # PROGRAM_FILES and PROGRAM_FILESX86
        if _special_dir(None, csidl, None, 0, buf) == 0:
            player = Path(buf.value) / "VideoLAN" / "VLC" / "vlc.exe"
            if player.is_file():
                return player
    return None


def open_file(path: Path, start: float | None = None, reveal: bool = False) -> None:
    result = _checked(path)
    if result is None or result[1]:
        raise ValueError("The file is missing or excluded by the local file policy.")
    full = result[0]
    suffix = full.suffix.casefold()
    if os.name != "nt":
        from unix_local import open_local
        return open_local(full, reveal, _TEXT, _MEDIA | _DOCUMENTS)
    if reveal:
        _reveal(full)
    elif suffix in _TEXT or full.name.casefold() in {"readme", "license", "makefile", "dockerfile"}:
        buf = ct.create_unicode_buffer(260)
        if not 0 < _system_dir(buf, len(buf)) < len(buf):
            raise OSError("Windows Notepad is unavailable")
        subprocess.Popen([str(Path(buf.value) / "notepad.exe"), str(full)])
    elif suffix in _MEDIA or suffix in _DOCUMENTS:
        if suffix in _MEDIA and start is not None:
            if not math.isfinite(start) or start < 0:
                raise ValueError("Invalid playback time")
            player = _vlc()
            if player is not None:
                subprocess.Popen(
                    [
                        str(player),
                        "--no-metadata-network-access",
                        f"--start-time={start:.3f}",
                        "--",
                        str(full),
                    ]
                )
                return
        os.startfile(str(full), "open")
    else:
        raise ValueError("This format cannot be opened directly. Show it in Explorer instead.")


class _Blob(ct.Structure):
    _fields_ = [("size", wt.DWORD), ("data", ct.c_void_p)]


if os.name == "nt":
    _blob_ptr = ct.POINTER(_Blob)
    for _fn in (_crypt.CryptProtectData, _crypt.CryptUnprotectData):
        _bind(_fn, wt.BOOL, _blob_ptr, ct.c_void_p, _blob_ptr, ct.c_void_p, ct.c_void_p, wt.DWORD, _blob_ptr)
    _free = _bind(_kernel.LocalFree, ct.c_void_p, ct.c_void_p)


def _dpapi(fn, data: bytes) -> bytes:
    if not isinstance(data, bytes) or len(data) > 0xFFFFFFFF:
        raise ValueError("Expected bytes within the DPAPI size limit")
    src = _Blob(len(data), ct.cast(ct.c_char_p(data), ct.c_void_p))
    dst = _Blob()
    # UI_FORBIDDEN only. Omitting LOCAL_MACHINE scopes protection to this user.
    if not fn(ct.byref(src), None, None, None, None, 1, ct.byref(dst)):
        raise ct.WinError(ct.get_last_error())
    try:
        return ct.string_at(dst.data, dst.size)
    finally:
        if dst.data:
            ct.memset(dst.data, 0, dst.size)
            _free(dst.data)


def protect(data: bytes) -> bytes:
    return _dpapi(_crypt.CryptProtectData, data)


def unprotect(data: bytes) -> bytes:
    return _dpapi(_crypt.CryptUnprotectData, data)
