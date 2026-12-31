"""Query parsing, retrieval, passage ranking and source-linked responses."""

import hashlib
import json
import math
import re
import unicodedata
from collections import OrderedDict
from dataclasses import dataclass
from datetime import date, datetime, timedelta
from pathlib import Path

import packs
from catalog import transaction
from privacy import allow
from semantic import DEFAULT, RERANK, Encoder, Neighbors, can_embed

STOP = set(
    """the a an and or of to for is did does do which were was has had have we are us me my
our you i this it that in at into by on from where how when why what who find show get about
file files please looking with like can could would as if there those some""".split()
)
TYPES = {
    "photo": "image",
    "picture": "image",
    "photos": "image",
    "pictures": "image",
    "images": "image",
    "clip": "video",
    "videos": "video",
    "movie": "video",
    "movies": "video",
    "slides": "presentation",
    "deck": "presentation",
    "presentations": "presentation",
    "documents": "document",
    "docs": "document",
    "music": "audio",
    "recording": "audio",
    "spreadsheets": "spreadsheet",
    "screenshot": "image",
    "screenshots": "image",
}
KINDS = {"document", "image", "video", "audio", "code", "spreadsheet", "presentation", "other"}
LANGS = {
    "python": "py",
    "rust": "rs",
    "c#": "cs",
    "c++": "cpp",
    "json": "json",
    "javascript": "js",
    "pdf": "pdf",
    "markdown": "md",
    "excel": "xlsx",
    "powerpoint": "pptx",
    "csv": "csv",
}
MONTHS = "january february march april may june july august september october november december".split()


def epoch(day):
    return int(datetime.combine(day, datetime.min.time()).timestamp()) * 1_000_000_000


def words(text):
    return re.findall(r"[^\W_]+", text.casefold(), re.UNICODE)


def expand(text):
    if not re.search("[a-z0-9][A-Z]|[A-Z]{2}[a-z]", text):
        return text.replace("_", " ")
    return re.sub(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])", " ", text).replace("_", " ")


def family(name):
    stem = Path(name).stem.casefold()
    stem = re.sub(
        r"(?:[\s_.-]+(?:copy|final|draft|edited|export|v(?:ersion)?\s*\d+)|\s*\(\d+\))+$", "", stem
    )
    return " ".join(words(stem))


def parse(raw, today=None):
    today = today or date.today()
    q = unicodedata.normalize("NFKC", raw[:500]).casefold().strip()
    filters = {}

    def take(m):
        k, v = m.groups()
        if k == "type":
            v = TYPES.get(v, v)
            filters["kind" if v in KINDS else "ext"] = v.lstrip(".")
        else:
            try:
                filters[k] = epoch(date.fromisoformat(v))
            except (ValueError, OverflowError, OSError):
                raise ValueError("Dates use YYYY-MM-DD.") from None
        return " "

    q = re.sub(r"\b(type|after|before):(\S+)", take, q)

    def month(m):
        relative, name, year = m.groups()
        number = MONTHS.index(name) + 1
        y = (
            int(year)
            if year
            else today.year
            - int(
                relative != "this"
                and (number > today.month or (relative == "last" and number == today.month))
            )
        )
        filters["after"] = epoch(date(y, number, 1))
        filters["before"] = epoch(date(y + int(number == 12), number % 12 + 1, 1))
        return " "

    q = re.sub(
        r"\b(?:(?:from|in|during)\s+)?(?:(last|this)\s+)?("
        + "|".join(MONTHS)
        + r")\b(?:\s+(19\d\d|20\d\d))?",
        lambda m: month(m) if m[1] or m[3] or m[0] != m[2] else m[0],
        q,
    )

    def period(m):
        days = {"yesterday": 1, "today": 0, "last week": 7, "last month": 30}[m[0]]
        filters["after"] = epoch(today - timedelta(days=days))
        filters["before"] = epoch(today + timedelta(days=int(not days)))
        return " "

    q = re.sub(r"\b(yesterday|today|last week|last month)\b", period, q)
    if "kind" not in filters and "ext" not in filters:
        m = re.search(
            r"^(?:(?:find|show)\s+)?(?:me\s+)?(?:(?:a|the|my)\s+)?(?:pitch\s+)?("
            + "|".join(TYPES.keys() | (KINDS - {"code", "other"}))
            + r")\b(?!\.)",
            q,
        )
        if m:
            filters["kind"] = TYPES.get(m[1], m[1])
            q = q[: m.start(1)] + q[m.end() :]
    q = " ".join(q.split())
    terms = list(dict.fromkeys(w for w in words(q) if w not in STOP))[:18]
    if not terms and not filters:
        terms = words(q)[:8]
    return q, terms, filters


def conditions(filters):
    return "".join(
        " AND f." + {"after": "modified>=?", "before": "modified<?", "kind": "kind=?", "ext": "ext=?"}[k]
        for k in filters
    ), list(filters.values())


def brief(body, terms):
    text = re.sub(r"\s+", " ", body).strip()
    if len(text) <= 300:
        return text
    hits = [text.lower().find(t) for t in terms]
    hits = [x for x in hits if x >= 0]
    best = max(hits, key=lambda x: sum(x <= h < x + 220 for h in hits), default=0)
    start = max(0, best - 55)
    return (
        ("…" if start else "")
        + text[start : start + 290].strip()
        + ("…" if start + 290 < len(text) else "")
    )


def result(row, terms):
    start = row["start"]
    if row["words"]:
        for item in json.loads(row["words"]):
            if set(words(item["word"])).intersection(terms):
                start = item["start"]
                break
    return dict(
        file=row["id"],
        path=row["path"],
        snippet=brief(row["body"], terms),
        kind=row["kind"],
        start=start,
        page=row["page"],
    )


EMPTY = "f.*,NULL start,NULL page,NULL words,'' body,0 part"
PART = "f.*,p.start,p.page,p.words,p.body,p.id part"


def identity(query):
    return hashlib.sha256(" ".join(words(query)).encode()).digest()


def intent(q, terms):
    """Soft preferences only. Explicit type: filters remain mandatory."""
    if terms & {"test", "tests", "check", "checks", "assertion"}:
        return "test"
    if terms & {"raw", "measurements", "dataset", "export", "json", "spreadsheet"}:
        return "data"
    if terms & {
        "native",
        "function",
        "functionality",
        "class",
        "method",
        "implementation",
        "implemented",
        "converter",
    }:
        return "source"
    if terms & {"script", "runner", "utility"}:
        return "script"
    if terms & {"reproduce", "guide", "explanation", "article", "documentation", "tutorial"}:
        return "guide"
    return ""


def preference(goal, row):
    ext = row["ext"]
    if goal == "test" and row["kind"] == "code":
        return 0.45 if re.search(r"test|check|spec", row["path"], re.I) else 0
    if goal == "data" and ext in {"json", "csv", "xls", "xlsx", "tsv", "jsonl"}:
        return 0.58
    if goal == "source" and row["kind"] == "code" and ext not in {"json", "xml", "ini", "toml"}:
        return 0.4
    if goal == "script" and ext in {"py", "ps1", "bat", "sh", "js", "rb"}:
        return 0.35
    if goal == "guide" and row["kind"] == "document":
        return 0.35
    return 0


@dataclass
class Hit:
    row: object
    lexical: float = 0
    semantic: float = 0
    visual: float = 0
    score: float = 0
    features: tuple = ()
    name_terms: set | None = None
    body_terms: set | None = None


class Search:
    def __init__(self, db, model=DEFAULT, rerank=RERANK):
        self.db, self.model, self.rerank = db, model, rerank
        self.encoder = self.ranker = None
        self.ann = Neighbors(db)
        self.cache = OrderedDict()
        self.token_cache = OrderedDict()
        self.context_cache = OrderedDict()
        self.rev = -1
        self.large = False
        self.wide_cache = False
        self.adapter = None
        self.weights = None
        self.observe = None
        if rerank == "learned" and model == "mini":
            trained = json.loads((Path(__file__).parent / "eval" / "tuned.json").read_text())
            self.weights = trained["weights"]

    def names(self, q, terms, filters, limit):
        cond, args = conditions(filters)
        if not terms:
            return self.db.execute(
                f"SELECT {EMPTY} FROM files f WHERE 1 {cond} ORDER BY f.modified DESC LIMIT ?",
                [*args, limit],
            ).fetchall()
        rows = {}

        def push(sql, params):
            for row in self.db.execute(sql, params):
                rows.setdefault(row["id"], row)

        push(
            f"""SELECT {EMPTY} FROM files f WHERE folded>=? AND folded<? {cond}
                 ORDER BY folded LIMIT ?""",
            [q, q + "\U0010ffff", *args, limit],
        )
        if self.large and len(rows) < limit:
            # Exact words use the token dictionary. Only the last word is a
            # prefix while typing. Avoid costly intersections of many trigrams.
            match = " AND ".join('"' + w + '"' for w in terms)
            push(
                f"""SELECT {EMPTY} FROM names CROSS JOIN files f ON f.id=names.rowid
                  WHERE names MATCH ? {cond} LIMIT ?""",
                [match, *args, limit],
            )
            if not rows:
                push(
                    f"""SELECT {EMPTY} FROM names CROSS JOIN files f ON f.id=names.rowid
                      WHERE names MATCH ? {cond} LIMIT ?""",
                    [match + "*", *args, limit],
                )
        if len(rows) < limit and len(q) >= 3 and (not self.large or len(terms) == 1 and not rows):
            push(
                f"""SELECT {EMPTY} FROM substrings JOIN files f ON f.id=substrings.rowid
                     WHERE substrings MATCH ? {cond} LIMIT ?""",
                ['"' + q.replace('"', '""') + '"', *args, limit],
            )
        if len(rows) < limit and not self.large:
            match = " AND ".join('"' + w + '"*' for w in terms)
            push(
                f"""SELECT {EMPTY} FROM names JOIN files f ON f.id=names.rowid
                     WHERE names MATCH ? {cond} LIMIT ?""",
                [match, *args, limit],
            )
        return list(rows.values())[:limit]

    def search(self, query, names=False, answer=False, limit=20):
        revision, size, files = self.db.execute("SELECT revision,passages,files FROM state").fetchone()
        self.large = size >= 65536 or files >= 65536
        if self.rev != revision:
            self.cache.clear()
            self.token_cache.clear()
            self.context_cache.clear()
            self.rev = revision
        if not names and self.large and not self.wide_cache:
            # Only a model reader benefits from the larger decrypted page cache.
            self.db.execute("PRAGMA cache_size=-98304")
            self.wide_cache = True
        key = query, names, answer, limit, date.today()
        if key in self.cache:
            return self.cache[key]
        if not query.strip():
            return []
        q, terms, filters = parse(query)
        with transaction(self.db, False):
            if terms and not names and "kind" in filters and "type:" not in query.casefold():
                # A reference to a picture can itself be in a letter. Relax an
                # inferred type only if the library has no files in that category.
                if not self.db.execute(
                    "SELECT 1 FROM files WHERE kind=? LIMIT 1", (filters["kind"],)
                ).fetchone():
                    filters.pop("kind")
            if self.large and filters:
                cond, args = conditions(filters)
                # A missing category or disjoint date range must not force an
                # exhaustive join of every posting for a common word.
                if not self.db.execute(f"SELECT 1 FROM files f WHERE 1 {cond} LIMIT 1", args).fetchone():
                    return []
            if names or not terms:
                rows = self.names(q, terms, filters, limit)
                output = [] if answer else [result(r, terms) for r in rows]
            else:
                output = self.full(q, terms, filters, answer, limit, query)
        self.cache[key] = output
        if len(self.cache) > 96:
            self.cache.popitem(last=False)
        return output

    def semantic_hits(self, hits, space, vector, filters):
        cond, args = conditions(filters)
        count = (96 if filters else 32) if self.large else (180 if filters else 90)
        scores = self.ann.search(space, vector, count)
        if not scores:
            return
        where = ",".join("?" for _ in scores)
        for row in self.db.execute(
            f"""SELECT {PART} FROM parts p JOIN files f ON p.file=f.id
                 WHERE p.id IN ({where}) {cond}""",
            [*scores, *args],
        ):
            pid = row["part"]
            hit = hits.setdefault(pid, Hit(row))
            if space == "visual":
                hit.visual = scores[pid]
            else:
                hit.semantic = scores[pid]

    def full(self, q, terms, filters, answer, limit, raw):
        cond, args = conditions(filters)
        hits = {}
        match = " OR ".join('"' + term + '"' for term in terms)
        if self.large:
            rows = self.lexical_window(terms, cond, args)
        else:
            rows = self.db.execute(
                f"""SELECT {PART},rank FROM passages JOIN parts p ON passages.rowid=p.id
            JOIN files f ON p.file=f.id WHERE passages MATCH ? {cond} ORDER BY rank LIMIT 150""",
                [match, *args],
            ).fetchall()
        for i, r in enumerate(rows):
            hits[r["part"]] = Hit(
                r, lexical=0.6 / (1 + i / 14) + 0.4 * r["rank"] / min(-0.00001, rows[0]["rank"])
            )
        query_vec = None
        if can_embed(self.model) and self.db.execute("SELECT 1 FROM vectors WHERE space='text' LIMIT 1").fetchone():
            if self.encoder is None:
                self.encoder = Encoder(self.model)
            query_vec = self.encoder.embed([q], True)[0]
            if self.adapter is not None:
                import numpy as np

                query_vec = query_vec * self.adapter
                query_vec /= np.linalg.norm(query_vec)
            self.semantic_hits(hits, "text", query_vec, filters)
        if (
            self.model
            and packs.has_pack("photos")
            and self.db.execute("SELECT 1 FROM vectors WHERE space='visual' LIMIT 1").fetchone()
        ):
            import media

            self.semantic_hits(hits, "visual", media.embed_query(q), filters)
        direct = {r["id"]: r for r in self.names(q, terms, filters, 24 if self.large else 40)}
        if not answer:
            if self.model == "mini" and self.rerank in {"evidence", "files", "context"} and not filters:
                from relevance import data_candidates

                for row in data_candidates(self.db, q, terms, hits.values(), EMPTY):
                    direct.setdefault(row["id"], row)
            for fid, row in direct.items():
                hits[-fid] = Hit(row)
        votes = dict(self.db.execute("SELECT file,votes FROM feedback WHERE query=?", (identity(raw),)))
        lang = next((ext for lang, ext in LANGS.items() if lang in q.split()), None)
        best = {}
        token_set = set(terms)
        goal = intent(q, token_set)
        counts = {}
        for hit in hits.values():
            if hit.lexical:
                fid = hit.row["id"]
                counts[fid] = counts.get(fid, 0) + 1
        for hit in hits.values():
            r = hit.row
            name = r["folded"]
            name_terms = self.tokens(-r["id"], r["name"])
            coverage = len(token_set.intersection(name_terms)) / len(terms)
            hit.body_terms = self.tokens(r["part"], r["body"])
            hit.name_terms = name_terms
            overlap = len(token_set.intersection(hit.body_terms)) / len(terms)
            fid = r["id"]
            if answer and (not r["body"] or not overlap and hit.semantic < 0.48):
                continue
            if (
                not hit.lexical
                and fid not in direct
                and not overlap
                and hit.semantic < (0.43 if len(terms) == 1 else 0.35)
                and hit.visual < 0.225
            ):
                continue
            hit.score = (
                hit.lexical * 0.59
                + max(0, hit.semantic - 0.19) * 2.1
                + overlap * 0.49
                + (max(0, hit.visual - 0.17) * 8.0 if hit.visual else 0)
                + coverage * 0.68
                + 0.35 * (r["ext"] == lang)
                + 0.21 * (fid in direct)
                + 0.78 * (q in name)
                + 0.9 * (q == name)
                + min(0.85, votes.get(fid, 0) * 0.24)
            )
            hit.score += preference(goal, r)
            if self.weights is not None or self.observe is not None:
                hit.features = (
                    hit.lexical,
                    hit.semantic,
                    overlap,
                    coverage,
                    float(r["ext"] == lang),
                    float(fid in direct),
                    math.log1p(counts.get(fid, 0)) / 4,
                    float(
                        "test" in r["path"].casefold() and bool(token_set & {"check", "test", "tests"})
                    ),
                    float(
                        r["kind"] == "code"
                        and bool(token_set & {"code", "function", "class", "script", "method"})
                    ),
                    float(
                        r["kind"] == "document"
                        and bool(token_set & {"report", "notes", "instructions", "guide"})
                    ),
                    len(set(words(r["path"])) & token_set) / len(terms),
                    float(r["ext"] in token_set),
                    float(q in name),
                    float(q in r["body"].casefold()),
                    float(hit.semantic > 0 and hit.lexical > 0),
                )
            if fid not in best or hit.score > best[fid].score:
                best[fid] = hit
        ranked = sorted(best.values(), key=lambda h: -h.score)
        if self.observe is not None:
            self.observe(ranked[:50])
        if self.weights is not None and ranked:
            for h in ranked[:50]:
                h.score += sum(w * x for w, x in zip(self.weights, h.features))
            ranked.sort(key=lambda h: -h.score)
        elif self.rerank in {"tiny", "rank"} and ranked:
            if self.ranker is None:
                self.ranker = Encoder(self.rerank)
            docs = [expand(h.row["name"]) + " " + brief(h.row["body"], terms) for h in ranked[:50]]
            for h, v in zip(ranked, self.ranker.predict(q, docs)):
                h.score += 1.1 / (1 + math.exp(-float(v) * 0.6))
            ranked.sort(key=lambda h: -h.score)
        elif self.rerank in {"evidence", "files", "context"} and self.model == "mini" and ranked:
            from relevance import rerank

            rerank(q, terms, hits.values(), ranked, self.db)
            ranked.sort(key=lambda h: -h.score)
            if self.rerank in {"files", "context"} and not answer and not filters:
                import file_rank

                if file_rank.eligible(q, ranked):
                    discounts = file_rank.rerank(raw, q, terms, hits.values(), ranked, query_vec)
                    if self.rerank == "context" and query_vec is not None:
                        file_rank.refine(self.db, self.context_cache, ranked, query_vec, discounts)
        return [result(h.row, terms) for h in ranked[: 3 if answer else limit]]

    def tokens(self, key, text):
        if not text:
            return set()
        if key in self.token_cache:
            self.token_cache.move_to_end(key)
            return self.token_cache[key]
        terms = set(words(expand(text)))
        self.token_cache[key] = terms
        if len(self.token_cache) > 4096:
            self.token_cache.popitem(last=False)
        return terms

    def lexical_window(self, terms, cond, args):
        # Broad queries cannot afford to sort millions of FTS hits. Score a
        # bounded conjunctive window first, then collect partial matches.
        quoted = ['"' + term + '"' for term in terms]
        found = {}
        for glue, score in ((" AND ", -1.0), (" OR ", -0.5)):
            rows = self.db.execute(
                f"""SELECT {PART},? rank FROM passages
                CROSS JOIN parts p ON p.id=passages.rowid CROSS JOIN files f ON f.id=p.file
                WHERE passages MATCH ? {cond} LIMIT ?""",
                [score, glue.join(quoted), *args, 120],
            )
            for r in rows:
                found.setdefault(r["part"], r)
                if len(found) == 120:
                    break
            if len(found) >= 90 or len(terms) == 1:
                break
        return list(found.values())

    def example(self, path):
        if not allow(path) or not path.is_file():
            raise ValueError("Select a local photo or video that is available on this computer.")
        import media

        if path.suffix.lower() not in media.IMAGES | media.VIDEOS:
            raise ValueError("Select a supported photo or video.")
        vec = media.embed_example(path)
        hits = {}
        with transaction(self.db, False):
            self.semantic_hits(hits, "visual", vec, {})
        by_file = {}
        for h in sorted(hits.values(), key=lambda h: -h.visual):
            if Path(h.row["path"]) != path:
                by_file.setdefault(h.row["id"], result(h.row, []))
        return list(by_file.values())[:20]

    def related(self, fid):
        with transaction(self.db, False):
            return self._related(fid)

    def _related(self, fid):
        import numpy as np

        src = self.db.execute("SELECT * FROM files WHERE id=?", (fid,)).fetchone()
        if not src:
            raise ValueError("This file is no longer indexed.")
        output = {}
        for r in self.db.execute(
            f"""SELECT {EMPTY} FROM files f WHERE f.id<>? AND
               (f.digest=? OR (f.family=? AND f.family<>'')) ORDER BY f.digest=? DESC LIMIT 20""",
            (fid, src["digest"], src["family"], src["digest"]),
        ):
            hit = result(r, [])
            hit["snippet"] = (
                "Identical content"
                if r["digest"] and r["digest"] == src["digest"]
                else "Similar filename"
            )
            output[r["id"]] = hit
        parts = self.db.execute(
            "SELECT id,body FROM parts WHERE file=? ORDER BY id LIMIT 12", (fid,)
        ).fetchall()
        if parts:
            for space in ("visual", "text"):
                vecs = [
                    np.frombuffer(v[0], np.float32)
                    for v in self.db.execute(
                        "SELECT vec FROM vectors WHERE space=? AND part IN (SELECT id FROM parts WHERE file=? LIMIT 12)",
                        (space, fid),
                    )
                ]
                if vecs:
                    mean = np.mean(vecs, axis=0)
                    hits = {}
                    self.semantic_hits(hits, space, mean / max(1e-9, np.linalg.norm(mean)), {})
                    for h in sorted(hits.values(), key=lambda h: -max(h.visual, h.semantic)):
                        if h.row["id"] != fid and max(h.visual, h.semantic) > 0.57:
                            output.setdefault(h.row["id"], result(h.row, []))
        text = next((p["body"] for p in parts if p["body"].strip()), src["family"])
        label = " ".join(re.findall(r"[\w-]+", text)[:8])[:72].strip()
        return list(output.values())[:20], (label or "Untitled") + Path(src["path"]).suffix
