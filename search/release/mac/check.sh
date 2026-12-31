#!/bin/bash
set -euo pipefail
app="$1"
exe="$app/Contents/MacOS/ShayFind"
test -x "$exe"
test -x "$app/Contents/MacOS/ShayFindWorker"
test -s "$app/Contents/Resources/ShayFind.icns"
codesign --verify --deep --strict "$app"
export HOME="$(mktemp -d "$RUNNER_TEMP/ShayFind user.XXXXXXXX")"
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
cd "$HOME"
"$exe" --check-service
"$exe" --self-test
codesign --verify --deep --strict "$app"
