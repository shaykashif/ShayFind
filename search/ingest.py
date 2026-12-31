"""Read local opted-in files. Publish a file's new passages and vectors atomically."""

import json
import re
from hashlib import file_digest
from pathlib import Path

import numpy as np
import packs
from catalog import transaction
from engine import expand, family
from media import AUDIO, DOCS, IMAGES, VIDEOS, MediaPart, extract
from privacy import allow
from semantic import DEFAULT, Encoder, can_embed

CODE = set(
    """.rs .py .pyw .pyi .cpp .cc .h .hpp .c .cxx .cs .csproj .js .jsx .ts .tsx .java .kt .swift
    .go .php .rb .lua .scala .json .jsonl .xml .toml .ini .cfg .conf .yml .yaml .bat .ps1 .sh .sql .htm
    .html .css .scss .svg .r .mjs .vue .dart .pl .vb .cjs .ipynb .fs .gradle .svelte
    .xaml .axaml .razor .cshtml .sln .fsproj .vbproj .vcxproj .props .targets""".split()
)
TEXT = CODE | set(""".md .markdown .txt .rst .org .tex .log .csv .tsv .srt .vtt .ass""".split())
BOUNDARY = re.compile(
    r"^\s*(?:#{1,6}\s|(?:pub |public |private |static |async |export )*(?:class|def|fn|function|struct|impl|enum|interface|trait)\s|\w+[ \t]+\w+\([^;]*\)\s*\{?\s*$)"
)
SLOW = ("video", "audio", "image")


def kind(path):
    ext = path.suffix.lower()
    if ext in CODE:
        return "code"
    if ext in IMAGES:
        return "image"
    if ext in VIDEOS:
        return "video"
    if ext in AUDIO:
        return "audio"
    if ext in {".pptx", ".ppt", ".odp", ".keynote"}:
        return "presentation"
    if ext in {".xlsx", ".xls", ".ods", ".csv", ".tsv"}:
        return "spreadsheet"
    if ext in TEXT | DOCS | {".doc", ".odt", ".rtf"} or path.name.lower() in {
        "readme",
        "makefile",
        "license",
        "dockerfile",
    }:
        return "document"
    return "other"


def split(body, limit=720):
    group = ""
    for line in body.splitlines(keepends=True):
        if group and (len(group) + len(line) > limit or len(group) > 150 and BOUNDARY.match(line)):
            if group.strip():
                yield group.strip()
            group = ""
        while len(line) > limit:
            i = line.rfind(" ", limit // 2, limit)
            if i < 0:
                i = limit
            yield line[:i]
            line = line[i:]
        group += line
    if group.strip():
        yield group.strip()


def read(path):
    ext = path.suffix.lower()
    if ext in DOCS | IMAGES | VIDEOS | AUDIO:
        yield from extract(path)
    elif ext in TEXT or path.name.lower() in {"readme", "makefile", "license", "dockerfile"}:
        with path.open("rb") as f:
            data = f.read(8 * 1024 * 1024)
        if data.startswith((b"\xff\xfe", b"\xfe\xff")):
            body = data.decode("utf-16", "replace")
        elif b"\0" in data:
            return
        else:
            body = data.decode("utf-8-sig", "replace")
        for chunk in split(body):
            yield MediaPart(chunk)


def walk(folder):
    stack = [folder]
    while stack:
        directory = stack.pop()
        if not allow(directory):
            continue
        try:
            for path in directory.iterdir():
                if not allow(path):
                    continue
                if path.is_dir():
                    stack.append(path)
                elif path.is_file():
                    yield path
        except OSError:
            continue


def info(path):
    stat = path.stat()
    return stat.st_size, stat.st_mtime_ns


def file_values(folder, path, size, modified):
    return (
        folder,
        str(path),
        size,
        modified,
        path.name,
        path.name.casefold(),
        path.suffix[1:].casefold(),
        kind(path),
        family(path.name),
    )


UPSERT = """INSERT INTO files(folder,path,size,modified,name,folded,ext,kind,family)
          VALUES (?,?,?,?,?,?,?,?,?) ON CONFLICT(path) DO UPDATE SET size=excluded.size,
          modified=excluded.modified,ready=0,kind=excluded.kind,
          digest=CASE WHEN files.kind=excluded.kind THEN files.digest END"""

# A matching digest covers the extracted passages, not their embedding model.
MISSING_TEXT = """SELECT id,body FROM parts p WHERE p.file=? AND p.body<>''
                  AND NOT EXISTS (SELECT 1 FROM vectors v WHERE v.space='text' AND v.part=p.id)"""


def register(db, folder, paths, report=lambda *_: None):
    """Insert names in batches before doing expensive reads. Only prune after a complete pass."""
    known = {
        r[0]: tuple(r[1:])
        for r in db.execute("SELECT path,size,modified,id,kind='other' FROM files WHERE folder=?", (folder,))
    }
    batch = []
    count = 0

    def flush():
        with transaction(db):
            if not db.execute("SELECT 1 FROM folders WHERE id=?", (folder,)).fetchone():
                return False
            db.executemany(UPSERT, batch)
            batch.clear()
        return True

    for path in paths:
        try:
            size, modified = info(path)
        except OSError:
            continue
        previous = known.pop(str(path), None)
        count += 1
        if previous and previous[:2] == (size, modified):
            # Files recognized by a newly added text reader can already have a
            # matching digest from a names-only scan. Refresh only those rows.
            if not previous[3] or path.suffix.lower() not in TEXT:
                continue
        batch.append(file_values(folder, path, size, modified))
        if len(batch) >= 200:
            report(count)
            if not flush():
                return
    if batch and not flush():
        return
    if known:
        with transaction(db):
            db.executemany("DELETE FROM files WHERE id=?", ((x[2],) for x in known.values()))


def document_text(path, part):
    hint = {"py": "Python", "cs": "C#", "rs": "Rust", "cpp": "C++", "js": "JavaScript", "md": "Markdown"}
    return f"{hint.get(path.suffix[1:], '')} {expand(path.name)}\n{expand(part.text)}"


def _media_gap(kind):
    # Video scene embeddings need both the decoder and vision model. Record
    # only the next missing component, so either installation order works.
    if kind in ("audio", "video") and not packs.has_pack("recordings"):
        return "recordings"
    if kind in ("image", "video") and not packs.has_pack("photos"):
        return "photos"
    return None


class Indexer:
    def __init__(self, db, model=DEFAULT):
        self.db, self.model, self.encoder = db, model, None

    def encode(self, texts):
        if not self.encoder:
            self.encoder = Encoder(self.model)
        return self.encoder.embed(texts)

    def reembed(self, row):
        path = Path(row["path"])
        parts = self.db.execute(MISSING_TEXT, (row["id"],)).fetchall()
        texts = [document_text(path, MediaPart(p["body"])) for p in parts]
        deferred = bool(texts and not can_embed(self.model))
        vectors = self.encode(texts) if texts and not deferred else []
        with transaction(self.db):
            if self.db.execute(
                """UPDATE files SET ready=1 WHERE id=? AND ready=3 AND size=? AND modified=?
                   AND digest=? AND (SELECT model FROM state)=?""",
                (row["id"], row["size"], row["modified"], row["digest"], self.model),
            ).rowcount:
                self.db.executemany(
                    "INSERT INTO vectors VALUES (?,'text',?)",
                    ((p["id"], v.tobytes()) for p, v in zip(parts, vectors)),
                )
                if deferred:
                    self.db.execute("INSERT OR IGNORE INTO pending_packs VALUES (?,'languages')", (row["id"],))
                else:
                    self.db.execute("DELETE FROM pending_packs WHERE file=? AND pack='languages'", (row["id"],))
                self.db.execute("UPDATE state SET revision=revision+1")

    def _upgrade_media(self, row):
        if row["kind"] not in SLOW:
            return False
        pending = self.db.execute(
            "SELECT pack FROM pending_packs WHERE file=? AND pack<>'languages'", (row["id"],)
        ).fetchone()
        if not pending or not packs.has_pack(pending[0]):
            return False
        if row["kind"] == "video" and not packs.has_pack("recordings"):
            return False
        # A metadata change or a failed upgrade can reset ready before the
        # worker runs. Restore the upgrade marker for non-destructive retries.
        if row["ready"] != 4:
            self.db.execute("""UPDATE files SET ready=4 WHERE id=? AND ready=?
                            AND digest=? AND size=? AND modified=?""",
                            (row["id"], row["ready"], row["digest"], row["size"], row["modified"]))
        return True

    def index(self, row, early=False):
        path = Path(row["path"])
        if not allow(path):
            self.db.execute("DELETE FROM files WHERE id=?", (row["id"],))
            return
        if row["ready"] == 3:
            self.reembed(row)
            return
        with path.open("rb") as f:
            digest = file_digest(f, "sha256").digest()
        if digest == row["digest"] and not self._upgrade_media(row):
            # An unchanged file can have a pending language change, an early
            # keyword-only result, or a previous failed embedding. Keep its
            # existing passage IDs, OCR, transcript, thumbnails and images.
            with transaction(self.db):
                missing = (self.model or early) and self.db.execute(
                    MISSING_TEXT + " LIMIT 1", (row["id"],)
                ).fetchone()
                updated = self.db.execute(
                    """UPDATE files SET ready=? WHERE id=? AND modified=? AND size=?
                       AND digest=? AND ready=?""",
                    (
                        3 if missing else 1,
                        row["id"],
                        row["modified"],
                        row["size"],
                        row["digest"],
                        row["ready"],
                    ),
                ).rowcount
            if updated and missing and not early:
                self.reembed(row)
            return
        parts = list(read(path))
        vectors = {}
        ids = [i for i, p in enumerate(parts) if p.text.strip()]
        deferred = bool(self.model and ids and not can_embed(self.model))
        if self.model and ids and not deferred:
            vectors = dict(zip(ids, self.encode([document_text(path, parts[i]) for i in ids])))
        gap = _media_gap(row["kind"])
        if not allow(path) or info(path) != (row["size"], row["modified"]):
            return
        with transaction(self.db):
            published = self.db.execute(
                """UPDATE files SET digest=?,ready=?
                       WHERE id=? AND size=? AND modified=? AND ready<>1""",
                (digest, 2 if early else 1, row["id"], row["size"], row["modified"]),
            ).rowcount
            if not published:
                return
            fid = row["id"]
            if row["digest"] is not None:
                self.db.execute("DELETE FROM pending_packs WHERE file=?", (fid,))
            if gap:
                self.db.execute("INSERT INTO pending_packs VALUES (?,?)", (fid, gap))
            if deferred:
                self.db.execute("INSERT INTO pending_packs VALUES (?,'languages')", (fid,))
            self.db.execute("DELETE FROM parts WHERE file=?", (row["id"],))
            for i, p in enumerate(parts):
                pid = self.db.execute(
                    """INSERT INTO parts(file,body,start,finish,page,words)
                           VALUES(?,?,?,?,?,?)""",
                    (
                        row["id"],
                        p.text,
                        p.start,
                        p.end,
                        p.page,
                        json.dumps(p.words, ensure_ascii=False) if p.words else None,
                    ),
                ).lastrowid
                extra = " ".join(re.findall(r"\b[A-Za-z]*[a-z][A-Z]\w*", p.text))
                self.db.execute(
                    "INSERT INTO passages(rowid,body) VALUES(?,?)", (pid, p.text + " " + expand(extra))
                )
                if p.preview:
                    self.db.execute("INSERT INTO previews VALUES(?,?)", (pid, p.preview))
                for space, vec in [("text", vectors.get(i)), ("visual", p.visual)]:
                    if vec is not None:
                        self.db.execute(
                            "INSERT INTO vectors VALUES (?,?,?)",
                            (pid, space, np.asarray(vec, dtype=np.float32).tobytes()),
                        )
            self.db.execute("UPDATE state SET revision=revision+1")

    def failed(self, row):
        with transaction(self.db):
            # A vector backfill or decoder upgrade failed on unchanged content.
            # Keep its digest for retry and leave the previous passages usable.
            if self.db.execute(
                """UPDATE files SET ready=-1 WHERE id=? AND modified=? AND size=?
                   AND digest=? AND ready IN (3,4)""",
                (row["id"], row["modified"], row["size"], row["digest"]),
            ).rowcount:
                return
            # Never serve the last successful text for a changed, unreadable file.
            # A later successful update supersedes a stale worker failure.
            if self.db.execute(
                """UPDATE files SET ready=-1,digest=NULL WHERE id=? AND modified=?
                                  AND size=? AND ready=?""",
                (row["id"], row["modified"], row["size"], row["ready"]),
            ).rowcount:
                self.db.execute("DELETE FROM pending_packs WHERE file=?", (row["id"],))
                self.db.execute("DELETE FROM parts WHERE file=?", (row["id"],))


def changed(db, paths):
    """Publish small edits immediately, then let the model worker fill in vectors."""
    from catalog import roots

    folders = roots(db)
    for path in paths:
        folder = next((key for key, root in folders.items() if root in path.parents), None)
        if folder is None:
            continue
        if not allow(path) or not path.is_file():
            db.execute("DELETE FROM files WHERE folder=? AND path=?", (folder, str(path)))
            continue
        try:
            size, modified = info(path)
            with transaction(db):
                row = db.execute("SELECT * FROM files WHERE path=?", (str(path),)).fetchone()
                if row and (row["size"], row["modified"]) == (size, modified) and row["ready"] != 0:
                    continue
                if folder not in roots(db):
                    continue
                db.execute(UPSERT, file_values(folder, path, size, modified))
                row = db.execute("SELECT * FROM files WHERE path=?", (str(path),)).fetchone()
            if size < 512 * 1024 and path.suffix.lower() in TEXT:
                Indexer(db, None).index(row, early=True)
        except OSError:
            # An open writer can deny reads briefly. The ordinary worker retries.
            continue
