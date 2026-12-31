"""Offline Linux/macOS service smoke test. Run python -I -B search/check_port.py."""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import select
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


@contextmanager
def service(home, key):
    """Use the same private stdin protocol as the desktop client."""
    require(len(key) == 32, "Unexpected session key length")
    child = subprocess.Popen(
        [sys.executable, "-I", "-B", "-u", str(HERE / "server.py")],
        cwd=home.parent, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    )
    seq = 0

    def call(op, *, reject=False, **args):
        nonlocal seq
        seq += 1
        command = dict(id=seq, op=op, **args)
        child.stdin.write(json.dumps(command).encode("ascii") + b"\n")
        child.stdin.flush()
        require(select.select([child.stdout], [], [], 50)[0], f"{op} timed out")
        line = child.stdout.readline()
        require(line, f"Service exited during {op}")
        reply = json.loads(line)
        require(reply.get("id") == seq, f"Unexpected response to {op}")
        if reject:
            require(reply.get("ok") is False, f"Forbidden {op} was accepted")
        else:
            require(reply.get("ok") is True, f"{op} failed: {reply.get('error')}")
        return reply

    try:
        child.stdin.write(key)
        child.stdin.flush()
        yield call
    finally:
        child.stdin.close()
        try:
            child.wait(timeout=20)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
            raise
        finally:
            child.stdout.close()
    require(child.returncode == 0, "Service did not close cleanly")


def indexed(call, expected):
    deadline = time.monotonic() + 100
    while time.monotonic() < deadline:
        state = call("status")
        if not state["busy"]:
            require(state["files"] == expected and state["passages"] == expected,
                    f"Unexpected index counts or excluded file indexed. {state['warning']}")
            return state
        time.sleep(0.2)
    raise TimeoutError("Indexing did not finish")


def check(root):
    home = root / "state"
    os.environ["SHAYFIND_TEST_HOME"] = str(home)
    os.environ.pop("SHAYFIND_STATIC_FIXTURE", None)
    from unix_local import unlock

    docs = root / "Field notes"
    docs.mkdir()
    note = docs / "Meadow 春.txt"
    text = "The redwood picnic begins at sunrise."
    note.write_text(text, encoding="utf-8")
    for directory in (docs / ".hidden", docs / "credentials", root / "Outside"):
        directory.mkdir()
        (directory / "Excluded.txt").write_text("Synthetic private fixture", encoding="utf-8")
    link = docs / "Link"
    link.symlink_to(root / "Outside", target_is_directory=True)
    password = secrets.token_hex(24)
    with service(home, unlock(home, password)) as call:
        require(not call("status")["folders"], "Expected an empty profile")
        for folder in (docs / ".hidden", docs / "credentials", link):
            call("add", path=str(folder), reject=True)
        call("add", path=str(docs))
        state = indexed(call, 1)
        require(state["folders"] == [str(docs)], "Unexpected search roots")
        require(not call("names", query="Excluded")["results"], "Excluded name was searchable")
        names = call("names", query="Meadow")["results"]
        require(names and names[0]["path"] == str(note), "Unicode filename search failed")
        (docs / "Calendar.txt").write_text("The harbor tour starts on Tuesday.", encoding="utf-8")
        call("rescan")
        indexed(call, 2)
        hits = call("search", query="redwood picnic")["results"]
        require(hits and hits[0]["path"] == str(note), "Content search failed")
        answer = call("answer", query="When does the redwood picnic begin?")["results"]
        require(answer and answer[0]["path"] == str(note) and "sunrise" in answer[0]["snippet"],
                "Answer did not cite the matching passage")
        call("idle")

    require(home.stat().st_mode & 0o077 == 0, "Library directory is accessible to other users")
    db = home / "catalog.db"
    require(db.stat().st_size > 0 and not db.read_bytes().startswith(b"SQLite format 3"),
            "Expected an encrypted catalog")
    for file in home.glob("catalog.db*"):
        data = file.read_bytes()
        require(not any(token.encode() in data for token in (password, str(note), text)),
                "Plaintext found in the test catalog")
    with service(home, unlock(home, password)) as call:
        require(call("status")["folders"] == [str(docs)], "Folder did not persist after unlock")
        indexed(call, 2)
        hits = call("search", query="harbor tour")["results"]
        require(hits and hits[0]["snippet"].find("Tuesday") >= 0, "Rescanned passage did not persist")
        call("remove", path=str(docs))
        require(not indexed(call, 0)["folders"], "Folder still registered after removal")
        require(not call("search", query="redwood picnic")["results"], "Removed passage still searchable")
        require(note.read_text(encoding="utf-8") == text, "Source file changed")
    print("Passed folder privacy, indexing, rescan, search, answers, encrypted restart and removal.")


if __name__ == "__main__":
    require(sys.platform in {"linux", "darwin"}, "Use Linux or macOS for this test")
    # macOS marks /private hidden. Exercise the same home-folder policy as a user.
    directory = Path.home() if sys.platform == "darwin" else "/tmp"
    with tempfile.TemporaryDirectory(prefix="ShayFind-check-", dir=directory) as temp:
        check(Path(temp))
