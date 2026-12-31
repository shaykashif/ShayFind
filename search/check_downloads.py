"""Exercise the packaged download process in the check_package.py sandbox."""

import json
import os
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path.cwd().resolve()
PYTHON = ROOT / "python/python.exe" if os.name == "nt" else Path(sys.executable)
SETUP = ROOT / "search/install_packs.py"
HOME = Path(os.environ["SHAYFIND_TEST_HOME"])
FLAGS = getattr(subprocess, "CREATE_NO_WINDOW", 0)


def launch(script, *args):
    return subprocess.Popen(
        [PYTHON, "-I", "-B", "-u", script, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        creationflags=FLAGS, encoding="utf8"
    )


def cached_setup(key):
    # Reuse local model bytes without changing any verification or extraction
    # steps. Wheels still come from the actual pinned URLs in this mode.
    from types import SimpleNamespace
    sys.path.insert(0, str(ROOT / "search"))
    import install_packs as setup

    developer = Path(__file__).resolve().parents[1]
    assets = json.loads((ROOT / "search/pack_models.json").read_text())
    sources = {item["url"]: developer / "models/search" / item["path"] for item in assets[key]}
    if key == "assistant":
        for url in sources:
            if url.endswith(".zip"):
                sources[url] = developer / "runtime" / url.split("/")[-1]
    original = setup.build_opener

    def build(*args):
        real = original(*args)

        def open_request(req, **kwargs):
            if req.full_url not in sources:
                return real.open(req, **kwargs)
            stream = sources[req.full_url].open("rb")
            stream.url = req.full_url
            stream.status = 200
            return stream

        return SimpleNamespace(open=open_request)

    setup.build_opener = build
    sys.argv = [str(SETUP), key]
    sys.exit(setup.main())


def check_download(key, cancel=False):
    print("Cancelling" if cancel else "Installing", key, flush=True)
    command = [__file__, "--cached-setup", key] if "--cached-models" in sys.argv else [SETUP, key]
    with launch(*command) as child:
        seen = False
        for line in child.stdout:
            msg = json.loads(line)
            if "progress" in msg:
                seen = True
                if cancel and msg["progress"]["received"]:
                    child.stdin.close()
        status = child.wait(timeout=30)
    assert seen
    if cancel:
        assert status and "cancelled" in msg["error"], msg
    else:
        assert not status and msg["complete"], msg
    assert not list(HOME.rglob("setup-*"))


def check():
    assert HOME.resolve().parent == ROOT.parent and not (HOME / "catalog.db").exists()
    sys.path.insert(0, str(ROOT / "search"))
    import packs
    from PIL import Image

    docs = ROOT.parent / "Test documents"
    docs.mkdir()
    Image.new("RGB", (200, 200), "blue").save(docs / "42.png")
    reference = ROOT.parent / "example.png"
    reference.write_bytes((docs / "42.png").read_bytes())
    (docs / "memo.txt").write_text("The Redwood picnic starts at sunrise.")
    with launch(ROOT / "search/server.py") as server:
        if os.name != "nt":
            import secrets
            from unix_local import unlock
            server.stdin.buffer.write(unlock(HOME, secrets.token_hex(24)))
            server.stdin.buffer.flush()

        def send(op, **fields):
            server.stdin.write(json.dumps(dict(op=op, id=1, **fields)) + "\n")
            server.stdin.flush()
            result = json.loads(server.stdout.readline())
            assert result["ok"], result
            return result

        def wait():
            deadline = time.monotonic() + 80
            while send("status")["busy"]:
                assert time.monotonic() < deadline
                time.sleep(0.2)

        try:
            before = send("status")
            assert not any(before[key] for key in packs.GROUPS)
            send("add", path=str(docs))
            wait()
            assert send("answer", query="When is the Redwood picnic?")["results"]
            check_download("photos", cancel=True)
            assert not send("reload_packs")["photos"]
            for key in packs.GROUPS:
                check_download(key)
                assert send("reload_packs")[key]
                wait()
                if key == "photos":
                    results = send("example", path=str(reference))["results"]
                    assert results and Path(results[0]["path"]) == docs / "42.png", results
                if key == "recordings":
                    packs.reload_installed()
                    import av, ctranslate2, faster_whisper, kaldi_native_fbank
                    import pi_heif, rawpy
                    print("Optional decoder imports passed", flush=True)
                if key == "languages":
                    assert send("language", query="multi")["model"] == "multi"
                    wait()
                    assert send("search", query="Redwood picnic")["results"]
                if key == "assistant":
                    result = send("quote", query="When is the Redwood picnic?")
                    assert "sunrise" in result["results"][0]["snippet"], result
                print("Activated without restarting", key, flush=True)
        finally:
            server.stdin.close()
            server.wait(timeout=15)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--cached-setup"]:
        cached_setup(sys.argv[2])
    check()
