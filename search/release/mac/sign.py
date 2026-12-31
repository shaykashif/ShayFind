"""Sign nested code first. Only the isolated worker loads native optional pack libraries."""
from pathlib import Path
import os
import plistlib
import subprocess
import sys
import tempfile

app = Path(sys.argv[1]).resolve()
identity = sys.argv[2] if len(sys.argv) > 2 else "-"
if app.name != "ShayFind.app" or not (app / "Contents/Info.plist").is_file():
    raise ValueError("Expected a built application bundle")
args = ["codesign", "--force", "--options", "runtime", "--sign", identity,
        "--timestamp=none" if identity == "-" else "--timestamp"]
for file in sorted((app / "Contents/Resources").rglob("*")):
    if file.is_symlink():
        raise ValueError(f"Unexpected symlink {file.name}")
    if not file.is_file():
        continue
    with file.open("rb") as handle:
        header = handle.read(4)
    if header in (bytes.fromhex("cffaedfe"), bytes.fromhex("cafebabe"), bytes.fromhex("cafebabf")):
        subprocess.run([*args, file], check=True, capture_output=True)
with tempfile.TemporaryDirectory() as tmp:
    entitlements = Path(tmp) / "worker.plist"
    entitlements.write_bytes(plistlib.dumps({"com.apple.security.cs.disable-library-validation": True}))
    subprocess.run([*args, "--entitlements", entitlements, app / "Contents/MacOS/ShayFindWorker"], check=True)
subprocess.run([*args, app], check=True)
subprocess.run(["codesign", "--verify", "--strict", "--deep", "--verbose=2", app], check=True)
