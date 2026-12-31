"""Offline pack discovery. Only the explicit setup process can fetch anything."""

import json
import os
import sys
from pathlib import Path

BUNDLED = Path(__file__).resolve().parents[1] / "models/search"
if os.name == "nt":
    DEFAULT_PROFILE = Path(os.environ["LOCALAPPDATA"]) / "ShayFind"
    PLATFORM = "win-x64"
else:
    DEFAULT_PROFILE = Path.home() / ("Library/Application Support/ShayFind" if sys.platform == "darwin"
                                     else ".local/share/ShayFind")
    PLATFORM = "macos-arm64" if sys.platform == "darwin" else "linux-x86_64"
PROFILE = Path(os.environ.get("SHAYFIND_TEST_HOME") or DEFAULT_PROFILE)
STORE = PROFILE / "packs" / (PLATFORM + "-cp312-v1")


def pack_folder(key):
    # Leave a prior research-model installation untouched and never load its weights.
    return STORE / ("photos-vit" if key == "photos" else key)


GROUPS = {
    "photos": ("clip-vit",),
    "recordings": ("whisper-base", "speaker"),
    "languages": ("multi",),
    "assistant": ("assistant",),
}
REQUIRED = {
    "clip-vit": ("vision_model_quantized.onnx", "text_model_quantized.onnx", "tokenizer.json"),
    "whisper-base": ("config.json", "model.bin", "tokenizer.json", "vocabulary.txt"),
    "speaker": ("model.onnx",),
    "multi": ("model_quantized.onnx", "tokenizer.json"),
    "assistant": ("qwen2.5-1.5b-instruct-q4_k_m.gguf", "llama-completion.exe", "llama-completion-impl.dll",
                  "llama.dll", "ggml.dll", "ggml-base.dll", "libomp.dll", "llama-common.dll"),
}
if os.name != "nt":
    REQUIRED["assistant"] = (REQUIRED["assistant"][0], "llama-completion",
                             "libllama-completion-impl." + ("dylib" if sys.platform == "darwin" else "so"))
_locations = {}
_paths = []


def regular(path):
    """Avoid cloud recall and linked files when probing optional downloads."""
    try:
        info = path.lstat()
        if os.name == "nt":
            return not info.st_file_attributes & 0x441400
        import stat
        return not stat.S_ISLNK(info.st_mode) and not (getattr(info, "st_flags", 0) & 0x40000000)
    except OSError:
        return False


def models_present(base, key):
    try:
        if not regular(base):
            return False
        for model in GROUPS[key]:
            folder = base / model
            if not regular(folder):
                return False
            for name in REQUIRED[model]:
                file = folder / name
                if not regular(file) or not file.is_file() or file.stat().st_size <= 0:
                    return False
                if name.endswith(".gguf") and file.stat().st_size != 1_117_320_736:
                    return False
        return True
    except OSError:
        return False


def installed(folder, key):
    marker = folder / "installed.json"
    if not regular(folder) or not regular(marker):
        return False
    try:
        data = json.loads(marker.read_text("utf-8"))
        if data.get("pack") != key or not models_present(folder, key):
            return False
        for name, size in data["files"].items():
            path = Path(name)
            if path.anchor or ".." in path.parts or not regular(folder / path):
                return False
            if (folder / path).stat().st_size != size:
                return False
        return bool(data["files"])
    except (OSError, ValueError, AttributeError, KeyError, TypeError):
        return False


def reload_installed():
    global _locations
    for path in _paths:
        if path in sys.path:
            sys.path.remove(path)
    _paths.clear()
    locations = {}
    for key in GROUPS:
        if regular(BUNDLED.parent) and models_present(BUNDLED, key):
            locations[key] = BUNDLED
        elif (regular(PROFILE) and regular(STORE.parent) and regular(STORE)
              and installed(pack_folder(key), key)):
            locations[key] = pack_folder(key)
            if key in ("photos", "recordings"):
                # No pip, site initialization, .pth processing, or generated code.
                _paths.append(str(pack_folder(key) / "lib"))
    sys.path.extend(_paths)
    _locations = locations


def has_pack(key):
    return key in _locations


def model_dir(name):
    for key, names in GROUPS.items():
        if name in names:
            return _locations.get(key, BUNDLED) / name
    return BUNDLED / name


reload_installed()
