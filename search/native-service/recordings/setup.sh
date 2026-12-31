#!/usr/bin/env bash
# Build a C adapter using the same CTranslate2 headers as setup.ps1.
# The optional runtime is loaded by absolute path before this library.
set -euo pipefail
app=${1:?"Usage: bash recordings/setup.sh APP_DIR"}
source_dir=$(cd "$(dirname "$0")" && pwd)
commit=9682411cc1fe1251617838ea02e70fa91112159b
sha=3befd566aa4117cb71bed56bb9c0f80783bf673564989920da544ef66d95d038
case "$(uname -s)-$(uname -m)" in
    Darwin-arm64)
        checksum=(shasum -a 256)
        # Resolve the C++ symbols against the already-loaded optional pack.
        flags=(-dynamiclib -Wl,-undefined,dynamic_lookup -Wl,-install_name,@rpath/libShayFindWhisper.dylib)
        licenses="$app/../Resources/licenses"
        suffix=dylib ;;
    Linux-x86_64)
        checksum=(sha256sum)
        flags=(-shared -Wl,-z,now -Wl,-z,relro)
        licenses="$app/licenses"
        suffix=so ;;
    *) echo "Unsupported host" >&2; exit 1 ;;
esac
work=$(mktemp -d "${TMPDIR:-/tmp}/shayfind-whisper.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
curl --fail --silent --show-error --location --retry 3 --proto '=https' \
    "https://codeload.github.com/OpenNMT/CTranslate2/zip/$commit" -o "$work/headers.zip"
(cd "$work" && printf '%s  headers.zip\n' "$sha" | "${checksum[@]}" -c -)
unzip -q "$work/headers.zip" "CTranslate2-$commit/include/*" "CTranslate2-$commit/LICENSE" -d "$work"
mkdir -p "$app" "$licenses"
cp "$work/CTranslate2-$commit/LICENSE" "$licenses/ctranslate2.txt"
"${CXX:-c++}" -std=c++17 -O2 -DNDEBUG -fPIC -fvisibility=hidden "${flags[@]}" \
    -I"$work/CTranslate2-$commit/include" "$source_dir/adapter.cpp" \
    -o "$app/libShayFindWhisper.$suffix"
