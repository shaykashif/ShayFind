"""Opt-in CI check of the packaged native service. Only the test driver uses Python.

Downloads all four optional packs into a new disposable profile.
The following native media test reuses the verified Recordings pack.
"""
import json
import os
from pathlib import Path
import secrets
import select
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def setup(service, env, pack, cancel=False):
    start = time.monotonic()
    with subprocess.Popen(
        [service, "--install-packs", pack], env=env, cwd=service.parent,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    ) as child:
        timer = threading.Timer(600, child.kill)
        timer.start()
        last = {}
        try:
            for line in child.stdout:
                last = json.loads(line)
                if cancel and "progress" in last and not child.stdin.closed:
                    child.stdin.close()
            status = child.wait(timeout=15)
        finally:
            timer.cancel()
            if child.poll() is None:
                child.kill()
        if cancel:
            require(status and "cancel" in last.get("error", "").lower(), "Cancel failed")
        else:
            require(not status and last.get("complete"), last.get("error", "Setup failed"))
    print("PASS", pack, "cancel" if cancel else "setup", f"{time.monotonic()-start:.1f}s", flush=True)
    return {item["id"] for item in last.get("packs", []) if item["installed"]}


def solid_png(color):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", 320, 240, 8, 2, 0, 0, 0)
    pixels = (b"\0" + bytes(color) * 320) * 240
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) +
            chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))


def search(child, folder, secret):
    for number, rgb in enumerate(((0, 0, 255), (255, 0, 0), (255, 255, 255))):
        (folder / f"frame{number}.png").write_bytes(solid_png(rgb))
    (folder / "info.txt").write_text(
        "El faro verde junto al puerto ofrece una vista del mar y los barcos de pesca.", encoding="utf-8")
    (folder / "travel.txt").write_text(
        "The cabin sits near a spruce tree and has a wood stove for freezing winters.", encoding="utf-8")

    child.stdin.write(struct.pack("<I", len(secret)) + secret)
    seq = 0

    def request(op, **args):
        nonlocal seq
        seq += 1
        child.stdin.write(json.dumps(dict(op=op, id=seq, **args)).encode() + b"\n")
        child.stdin.flush()
        require(select.select([child.stdout], [], [], 90)[0], f"{op} timeout")
        line = child.stdout.readline()
        require(line, f"Service exited during {op}")
        reply = json.loads(line)
        require(reply.get("id") == seq and reply.get("ok"), reply.get("error", f"{op} failed"))
        return reply

    def wait_idle(state, model):
        deadline = time.monotonic() + 120
        while state["busy"] and time.monotonic() < deadline:
            time.sleep(0.1)
            state = request("status")
        require(not state["busy"] and not state["warning"], state["warning"] or "Indexer timeout")
        require(state["model"] == model and state["files"] == 5, "Unexpected model or file count")

    def first(query, expected):
        results = request("search", query=query)["results"]
        names = [Path(item["path"]).name for item in results]
        require(names and names[0] == expected, f"Unexpected results for {query!r} {names}")
        print(f"PASS {query!r} -> {expected}", flush=True)

    state = request("status")
    require(state["photos"] and state["languages"] and state["recordings"], "Missing installed packs")
    wait_idle(request("add", path=str(folder)), "mini")
    first("photo red color", "frame1.png")
    first("photo blue color", "frame0.png")
    wait_idle(request("language", query="multi"), "multi")
    first("faro verde junto al puerto", "info.txt")
    first("lighthouse overlooking fishing boats", "info.txt")
    request("remove", path=str(folder))


def main(app, home):
    service = app.resolve(strict=True) / "ShayFindService"
    require(not home.exists() and not home.is_symlink(), "Use a new disposable profile")
    home = home.resolve()
    env = dict(HOME=str(home.parent), PATH="/nonexistent", SHAYFIND_TEST_HOME=str(home))
    require(not setup(service, env, "list") and not home.exists(), "Listing changed the profile")
    setup(service, env, "photos", cancel=True)
    require(not any(p.is_file() for p in home.rglob("*")), "Cancelled setup left files behind")
    packs = ("photos", "languages", "recordings", "assistant")
    for pack in packs:
        setup(service, env, pack)
    require(setup(service, env, "list") == set(packs), "Pack inventory mismatch")
    for p in home.rglob("*"):
        require(not p.is_symlink() and p.suffix not in {".py", ".pyc", ".pyd", ".whl", ".zip", ".pth"}
                and "cpython" not in p.name and "libpython" not in p.name, f"Unexpected file {p.name}")
    # Test the actual offline selector on a fresh English text, before
    # switching languages. Fallback alone would not prove Qwen loaded.
    from smoke import service as open_service, indexed
    secret = secrets.token_hex(16).encode()
    with tempfile.TemporaryDirectory(prefix="ShayFind-Assistant-", dir=Path.home().resolve()) as work:
        folder = Path(work)
        sentence = "The train to London departs at six every evening."
        (folder / "facts.txt").write_text(sentence + " The station closes at eight.", encoding="utf-8")
        with open_service(service, env, secret) as call:
            require(call("status")["assistant"], "Assistant is unavailable")
            call("add", path=str(folder))
            indexed(call, 1, 1)
            result = call("quote", query="When does the train to London depart?")
            require(not result["fallback"] and result["results"][0]["snippet"] == sentence,
                    "Assistant did not select the matching source quote")
            call("remove", path=str(folder))
            print("PASS Assistant selected the original sentence", flush=True)
    with tempfile.TemporaryDirectory(prefix="ShayFind-Examples-", dir=Path.home().resolve()) as folder:
        with subprocess.Popen(
            [service, "--unlock"], env=env, cwd=service.parent, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        ) as child:
            try:
                search(child, Path(folder), secret)
                child.stdin.close()
                require(child.wait(timeout=20) == 0, "Service did not exit cleanly")
            finally:
                if child.poll() is None:
                    child.kill()


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
