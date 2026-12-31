"""Launch a staged native service against a disposable library.

Python is only the external test driver. Start the app with an empty PATH,
no inherited credentials or library paths and an isolated home directory.
"""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import queue
import secrets
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
from time import monotonic, sleep


PACKS = {"photos", "languages", "recordings", "assistant"}


def check(ok, message):
    if not ok:
        raise AssertionError(message)


def unlock_frame(password):
    return len(password).to_bytes(4, "little") + password


def verify_exit(proc):
    """The reader and indexer should be reaped when their parent exits."""
    if os.name == "nt":
        proc.stdin.close()
        try:
            check(proc.wait(timeout=20) == 0, "Service returned an error on shutdown")
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise
        return
    try:
        proc.stdin.close()
        proc.wait(timeout=10)
        for _ in range(50):
            try:
                os.killpg(proc.pid, 0)
            except ProcessLookupError:
                check(proc.returncode == 0, "Service returned an error on shutdown")
                return
            sleep(0.1)
        raise AssertionError("Worker survived service shutdown")
    except BaseException:
        try:
            # Only our private session, including any orphaned reader.
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.wait(timeout=5)
        raise


@contextmanager
def service(binary, env, password):
    with subprocess.Popen(
        [binary] if os.name == "nt" else [binary, "--unlock"], env=env, cwd=binary.parent,
        start_new_session=os.name != "nt",
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    ) as proc:
        replies = queue.Queue()
        seq = 0

        def receive():
            for line in proc.stdout:
                replies.put(line)
            replies.put(None)

        def call(op, *, reject=False, **params):
            nonlocal seq
            seq += 1
            data = json.dumps({"op": op, "id": seq, **params})
            proc.stdin.write(data.encode() + b"\n")
            proc.stdin.flush()
            line = replies.get(timeout=90)
            check(line, f"Service exited during {op}")
            reply = json.loads(line)
            check(reply["id"] == seq, f"Wrong response ID for {op}")
            check(reply["ok"] is not reject and not reply.get("warning"),
                  f"Unexpected {op} response {reply.get('warning') or reply.get('error')}")
            return reply

        reader = threading.Thread(target=receive, daemon=True)
        reader.start()
        try:
            if os.name != "nt":
                proc.stdin.write(unlock_frame(password))
            yield call
        finally:
            verify_exit(proc)
            reader.join(timeout=5)
            check(not reader.is_alive(), "Worker retained the service pipe")


def indexed(call, files, passages, since=-1):
    deadline = monotonic() + 60
    while True:
        state = call("status")
        actual = state["files"], state["passages"]
        if not state["busy"] and state["revision"] > since and actual == (files, passages):
            return state["revision"]
        if monotonic() >= deadline:
            raise TimeoutError(f"Expected {(files, passages)} files/passages, got {actual}, "
                               f"revision {state['revision']}, busy={state['busy']}")
        sleep(0.1)


def make_pdf():
    # A single searchable page exercises the packaged PDFium library.
    text = "Jupiter observatory opens to all visitors on the first Saturday of May."
    stream = f"BT /F1 12 Tf 30 100 Td ({text}) Tj ET"
    objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] /MediaBox [0 0 600 200] >>",
        "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        f"<< /Length {len(stream)} >>\nstream\n{stream}\nendstream",
    ]
    data = "%PDF-1.4\n"
    xref = "xref\n0 6\n0000000000 65535 f \n"
    for index, obj in enumerate(objects, start=1):
        xref += f"{len(data):010} 00000 n \n"
        data += f"{index} 0 obj\n{obj}\nendobj\n"
    tail = f"trailer\n<< /Root 1 0 R /Size 6 >>\nstartxref\n{len(data)}\n%%EOF\n"
    return (data + xref + tail).encode("ascii")


def test(binary, root):
    profile = root / "Profile"
    env = {"HOME": str(root), "SHAYFIND_TEST_HOME": str(profile), "PATH": "", "TMPDIR": str(root)}
    listing = subprocess.check_output(
        [binary, "--install-packs", "list"], cwd=binary.parent, env=env,
        stdin=subprocess.DEVNULL, timeout=20,
    )
    packs = json.loads(listing)
    check(packs["complete"] and {p["id"] for p in packs["packs"]} == PACKS,
          "Incorrect offline model list")
    check(all(not p["installed"] and p["bytes"] > 0 for p in packs["packs"]),
          "Invalid empty profile pack status")
    check(not profile.exists(), "Listing packs created a library")
    print("PASS  Offline pack list", flush=True)

    folder = root / "Sample Files"
    folder.mkdir()
    first = folder / "Cedar Report.md"
    second = folder / "Coral.txt"
    renamed = folder / "Σίγμα.txt"
    pdf = folder / "Events.pdf"
    marker = "synthetic_lighthouse_4821"
    first.write_text(marker, encoding="utf-8")
    for name in (".hidden.txt", "api_key.txt", "client-secret.txt", "private.pem",
                 "secrets/report.md", "Example.app/notes.md", "launcher.desktop"):
        path = folder / name
        path.parent.mkdir(exist_ok=True)
        path.write_text("excluded material", encoding="utf-8")
    outside = root / "Outside"
    outside.mkdir()
    (outside / "hidden.txt").write_text("outside material", encoding="utf-8")
    (folder / "alias").symlink_to(outside, target_is_directory=True)
    (folder / "alias.txt").symlink_to(outside / "hidden.txt")

    password = secrets.token_urlsafe(24).encode()
    with service(binary, env, password) as call:
        indexed(call, 0, 0)
        for path in (profile, folder / "secrets", folder / "alias", root):
            call("add", path=str(path), reject=True)
        for op in ("open", "reveal"):
            call(op, file=987654321, path=str(first), reject=True)
        call("language", query="multi", reject=True)
        call("add", path=str(folder))
        rev = indexed(call, 1, 1)
        call("add", path=str(folder), reject=True)
        check(call("names", query="cedar type:md")["results"][0]["path"] == str(first),
              "Filename search failed")
        for q in ("secret", "alias", "api_key", "hidden", "cedar type:txt"):
            check(not call("names", query=q)["results"], "Exclusions or type filters failed")
        print("PASS  Folder and launch restrictions, name search, filters", flush=True)

        hit = call("search", query="lighthouse")["results"][0]
        check(hit["path"] == str(first) and "lighthouse" in hit["snippet"], "Wrong text hit")
        check(call("answer", query="lighthouse")["results"] == [hit], "Wrong answer source")
        check(call("quote", query="lighthouse")["fallback"], "Missing offline quote fallback")
        check(call("related", file=hit["file"])["suggestion"], "Missing related file suggestion")
        check(call("suggest", file=hit["file"])["suggestion"].endswith(".md"), "Invalid title")
        call("idle")

        second.write_text("The veterinary surgeon treated a puppy.", encoding="utf-8")
        rev = indexed(call, 2, 2, rev)
        check(call("search", query="sick dog doctor")["results"][0]["path"] == str(second),
              "Semantic-only query missed the new document")
        second.write_text("A" * 730, encoding="utf-8")
        rev = indexed(call, 2, 3, rev)
        second.rename(renamed)
        rev = indexed(call, 2, 3, rev)
        check(not call("names", query="coral")["results"], "Stale name after rename")
        check(call("names", query="σίγμα")["results"][0]["path"] == str(renamed),
              "Unicode filename missing")
        pdf.write_bytes(make_pdf())
        indexed(call, 3, 4, rev)
        page = call("search", query="type:pdf observatory")["results"][0]
        check(page["path"] == str(pdf) and "observatory" in page["snippet"],
              "PDF text extraction failed")
        call("rescan")
        indexed(call, 3, 4)
        print("PASS  Live edits, rename, semantic search, answers, related, titles, PDF, rescan", flush=True)

    db = (profile / "catalog.db").read_bytes()
    check(len(db) >= 4096 and not db.startswith(b"SQLite format 3") and marker.encode() not in db,
          "Plaintext or empty catalog")
    check((profile.stat().st_mode & 0o777) == 0o700 and (profile / "library.salt").stat().st_size == 32,
          "Profile permissions or salt length invalid")
    wrong = subprocess.run(
        [binary, "--unlock"], env=env, cwd=binary.parent, timeout=20, capture_output=True,
        input=unlock_frame(b"wrong passphrase") + b'{"op":"status","id":1}\n',
    )
    check(wrong.returncode > 0 and not wrong.stdout, "Wrong passphrase accepted")
    with service(binary, env, password) as call:
        indexed(call, 3, 4)
        check(call("search", query="lighthouse")["results"][0]["path"] == str(first),
              "Search failed after unlocking the existing library")
        flags = call("reload_packs")
        check(not any(flags[k] for k in PACKS), "Unexpected installed model")
        rev = indexed(call, 3, 4)
        renamed.unlink()
        indexed(call, 2, 2, rev)
        call("remove", path=str(folder))
        indexed(call, 0, 0)
        check(not call("status")["folders"] and first.is_file(), "Unsafe folder removal")
        check(not call("search", query="lighthouse")["results"], "Search retained removed data")
    print("PASS  Encrypted restart, wrong passphrase rejection, delete, folder removal, child cleanup")


if __name__ == "__main__":
    app = Path(sys.argv[1]).resolve(strict=True)
    check(not any(f.suffix.lower() in {".py", ".pyc", ".whl", ".pyd"} or
                  "libpython" in f.name.lower() for f in app.rglob("*")),
          "Unexpected Python component in app")
    with TemporaryDirectory(prefix="ShayFindSmoke-", dir=Path.home()) as temp:
        test(app / "ShayFindService", Path(temp))
