#!/usr/bin/env bash
# Build on the target OS. The caller supplies an empty output directory.
set -euo pipefail
cd "$(dirname "$0")/.."
output=${1:?pass an absolute output directory}
[[ "$output" == /* && ! -e "$output/stage" ]]
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$PWD/target"}
export CMAKE_TOOLCHAIN_FILE="$PWD/aom.cmake"
unset OPENSSL_DIR OPENSSL_LIB_DIR OPENSSL_INCLUDE_DIR
if [[ $(uname) == Darwin ]]; then export MACOSX_DEPLOYMENT_TARGET=14.0; fi
cargo build --release --locked
cargo build --release --locked --manifest-path desktop/Cargo.toml
python3 posix/stage.py "$output/stage"
if [[ $(uname) == Darwin ]]; then
    bundle="$output/stage/ShayFind.app"
    app="$bundle/Contents/MacOS"
    icons="$output/ShayFind.iconset"
    mkdir "$icons"
    for px in 16 32 128 256 512; do
        sips -z "$px" "$px" ../desktop/Brand.png --out "$icons/icon_${px}x${px}.png" >/dev/null
        sips -z "$((px*2))" "$((px*2))" ../desktop/Brand.png --out "$icons/icon_${px}x${px}@2x.png" >/dev/null
    done
    iconutil -c icns "$icons" -o "$bundle/Contents/Resources/ShayFind.icns"
    cp posix/Info.plist "$bundle/Contents/Info.plist"
    plutil -lint "$bundle/Contents/Info.plist"
    for file in "$app"/*.dylib "$app/ShayFindService"; do
        codesign --force --sign - "$file"
        otool -L "$file"
    done
    codesign --force --sign - "$bundle"
    codesign --verify --deep --strict "$bundle"
    cd "$output"
    archive=ShayFind-native-macos-arm64.zip
    ditto -c -k --norsrc --keepParent "$bundle" "$archive"
else
    cd "$output"
    archive=ShayFind-native-linux-x86_64.tar.gz
    ldd stage/ShayFind/ShayFindService
    tar -C stage -czf "$archive" ShayFind
fi
shasum -a 256 "$archive" | tee "$archive.sha256"
test "$(wc -c < "$archive")" -lt 100000000
