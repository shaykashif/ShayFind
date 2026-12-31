#!/bin/sh
# Per-user setup. Subsequent launches use the private runtime offline.
set -eu
umask 077
cd -P "$(dirname "$0")"
if [ -f ./portable.py ]; then cd ..; fi
case "$(uname -s)-$(uname -m)" in
    Darwin-arm64)
        base="$HOME/Library/Application Support/ShayFind"
        target=macos-arm64
        arch=aarch64-apple-darwin
        digest=608715a9847420a9928bdf8d2fb8138b85fdd688880a5f957c25513160597255
        checksum() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
        ;;
    Linux-x86_64)
        base="$HOME/.local/share/ShayFind"
        target=linux-x86_64
        arch=x86_64-unknown-linux-gnu
        digest=482ab7e324d42b0701f9ae88a8a86e9591b84a9a89d69e91d760796474609aad
        checksum() { sha256sum "$1" | cut -d ' ' -f 1; }
        ;;
    *) echo "ShayFind requires Apple Silicon macOS 14+ or Linux x86-64 with glibc." >&2; exit 1 ;;
esac
case "$#" in
    0) mode=run ;;
    1) case "$1" in --check|--setup) mode="$1" ;; *) exit 2 ;; esac ;;
    *) exit 2 ;;
esac
lock=$(checksum "search/requirements-$target.txt")
runtime="$base/runtime-$target-$lock"
py="$runtime/env/bin/python"
if [ ! -f "$runtime/ready" ] || [ ! -x "$py" ]; then
    echo "Setting up a private ShayFind runtime. First launch retrieves dependencies from PyPI and Python from GitHub if needed."
    if [ -L "$base" ] || [ -L "$runtime" ]; then echo "A local profile directory is required." >&2; exit 1; fi
    mkdir -p "$runtime"
    if [ ! -x "$py" ]; then
        python="$base/cpython-3.12.16-$arch/bin/python3.12"
        if command -v python3.12 >/dev/null 2>&1 && python3.12 -I -B -c \
            'import sys, ensurepip, tkinter, ssl, venv, hashlib; assert sys.version_info[:2] == (3, 12) and hasattr(hashlib, "scrypt")' 2>/dev/null; then
            python=python3.12
        elif [ ! -x "$python" ]; then
            tmp=$(mktemp -d "$runtime/setup.XXXXXXXX")
            trap 'rm -f "$tmp/python.tar.gz"' EXIT
            curl --fail --silent --show-error --retry 2 --proto '=https' --proto-redir '=https' --location \
                "https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.12.16%2B20261215-$arch-install_only_stripped.tar.gz" -o "$tmp/python.tar.gz"
            if [ "$(checksum "$tmp/python.tar.gz")" != "$digest" ]; then
                echo "Setup checksum mismatch. Nothing was installed." >&2
                exit 1
            fi
            tar -xzf "$tmp/python.tar.gz" -C "$tmp"
            if [ ! -e "$base/cpython-3.12.16-$arch" ]; then
                mv "$tmp/python" "$base/cpython-3.12.16-$arch"
            fi
            rm -f "$tmp/python.tar.gz"
            rmdir "$tmp"
            trap - EXIT
        fi
        "$python" -I -B -m venv "$runtime/env"
    fi
    requirements=$("$py" -I -B search/posix_deps.py)
    "$py" -I -B -m pip --isolated --disable-pip-version-check install --no-compile --quiet \
        --no-index --no-cache-dir --no-deps --require-hashes --only-binary :all: -r "$requirements"
    "$py" -I -B -c 'import tkinter, PIL.ImageTk, onnxruntime, pypdfium2, sqlcipher3, tokenizers, numpy, usearch.index, watchdog, certifi'
    touch "$runtime/ready"
fi
case "$mode" in
    --check)
        "$py" -I -B search/check_port.py
        exec "$py" -I -B search/portable.py --self-test ;;
    --setup) echo "ShayFind is ready." ;;
    *) exec "$py" -I -B search/portable.py ;;
esac
