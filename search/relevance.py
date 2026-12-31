"""File-level evidence from retrieved passages and short, indexed name lookups.

Search picks the best passage per file for display. Other passages can still
establish what the file contains. Aggregate terms across those passages and
use source symbols, headings and the requested type of material to break ties.
"""

import math
import ntpath
import re
from collections import Counter
from itertools import pairwise

_DATA = {"csv", "tsv", "json", "jsonl", "xls", "xlsx", "parquet"}
_CONFIG = {"ini", "xml", "toml", "yaml", "yml", "cfg", "config", "gradle", "sln"}
_NATIVE = {"c", "cpp", "cc", "cxx", "h", "hpp", "rs"}
_TEST = re.compile(
    r"(?:^|[/\\_.-])(?:tests|specs|checks|testing)(?:$|[/\\_.-])|(?:tests?|checks?)\.|[/\\]test_",
    re.IGNORECASE,
)
_WORD = re.compile(r"[^\W\d_]+|\d+")
_HEADING = re.compile(r"(?m)^#{1,6} (.+)")
_SYMBOL = re.compile(
    r"\b(?:fn|def|function|class|struct|enum|interface|const|void|int|bool|float|string|mod|record)\s+(\w+)"
)
_DECLARATIONS = set(
    "fn def function class struct enum interface const void int bool float string mod record".split()
)
_LINK = re.compile(r"\[([^\]\n]{1,100})\]\(([^()\n]{1,180})\)")
_NUMBER = dict(
    zip(
        "zero one two three four five six seven eight nine ten eleven twelve".split(),
        map(str, range(13)),
    )
)
_ABBR = {
    "minimum": "min",
    "maximum": "max",
    "average": "avg",
    "number": "num",
    "configuration": "config",
    "arguments": "args",
    "initialize": "init",
    "modules": "mod",
    "function": "fn",
    "dependencies": "deps",
}
_DESCRIBE = set(
    "guide documentation instructions explanation walkthrough report article writeup procedure rules tutorial manual".split()
)
_IMPLEMENT = set(
    "class methods method function code implementation implements implemented symbols symbol native library script utility runner converter source algorithm kernel kernels parser modules constant parse intercepts rust python".split()
)
_LANG = {
    "python": "py",
    "rust": "rs",
    "c#": "cs",
    "c++": "cpp",
    "javascript": "js",
    "java": "java",
    "ruby": "rb",
    "kotlin": "kt",
    "typescript": "ts",
    "swift": "swift",
    "golang": "go",
}
_GENERIC = set(
    "test tests code script check checks python rust function method how use uses text class json file only just this existing another do into before after where that set list".split()
)
_TEST_NAME = re.compile(r"(?:^test[_-]|tests?\.|checks?\.|specs?\.)", re.IGNORECASE)
_TEST_DIR = re.compile(r"[/\\](?:tests|specs|testing)[/\\]", re.IGNORECASE)
_TOOL = re.compile(r"[/\\](?:bin|tools?|util(?:itie)?s?|commands?|scripts?|cli)[/\\]", re.IGNORECASE)
_REPORT = re.compile(
    r"[/\\](?:analys[ie]s|reports?|results?|benchmarks?|measurements?)[/\\]", re.IGNORECASE
)
_ACTION = {
    "generate",
    "rank",
    "compute",
    "intercept",
    "draw",
    "sort",
    "compile",
    "convert",
    "parse",
    "build",
    "render",
}
_SETUP = {"setup", "prepare", "install", "bootstrap", "download", "initialize", "init"}


def _variants(terms):
    """Map surface forms to their query term, counting each concept once."""
    out = {}
    for word in sorted(terms):
        if word in _NUMBER:
            out[_NUMBER[word]] = word
        if word in _ABBR:
            out[_ABBR[word]] = word
        if len(word) >= 4:
            out[word.removesuffix("s")] = word
            out[word + "s"] = word
            for suffix in ("ing", "ed", "es", "er"):
                if word.endswith(suffix):
                    root = word[: -len(suffix)]
                    if len(root) >= 3:
                        out[root] = out[root + "e"] = word
    out.update({w: w for w in terms})
    return out


def _purpose(q, terms):
    if "project" in terms and ("file" in q.split() or "test" in terms or q.startswith("which project")):
        return "project"
    if terms & {"dependencies", "manifest", "configuration", "features"}:
        return "config"
    if terms & {"test", "tests", "assertion", "regression", "unittest", "specs"} or q.startswith(
        "check that"
    ):
        return "test"
    if terms & {"json", "measurements", "dataset", "spreadsheet", "raw", "export", "results", "timings"}:
        return "data"
    if terms & _DESCRIBE or q.startswith(("how to ", "how do i ", "why ")) or "shortcut" in terms:
        return "guide"
    if (
        terms & _IMPLEMENT
        or q.partition(" ")[0] in _ACTION
        or q.startswith(
            ("where do ", "where is ", "where does ", "how does ", "how do we ", "how are ", "how is ")
        )
        or "_" in q
    ):
        return "source"
    return ""


def _affinity(goal, ext, kind, path, terms):
    project = ext.endswith("proj") or ext == "sln"
    config = project or ext in _CONFIG
    source = kind == "code" and not config and ext not in _DATA
    test = source and _TEST.search(path)
    explicit_test = bool(test and (_TEST_NAME.search(ntpath.basename(path)) or _TEST_DIR.search(path)))
    if goal == "project":
        return 1.24 - 0.32 * (bool(_TEST.search(path)) != ("test" in terms)) if project else 0
    if goal == "config":
        return 0.86 if config or ext == "json" else 0
    if goal == "guide":
        if kind != "document":
            return 0
        return 0.56 + 0.35 * bool(
            _REPORT.search(path)
            and terms & {"report", "procedure", "study", "results", "trials", "experiment"}
        )
    if goal == "test":
        return 0.55 + 0.24 * explicit_test if test else 0
    if goal == "data":
        return 1.07 if ext in _DATA else 0
    if goal == "source":
        if not source:
            return 0
        score = 0.68 + 0.29 * ("native" in terms and ext in _NATIVE)
        if test:
            score -= 0.48 if explicit_test else 0.03
        if terms & {"script", "utility", "runner", "tool", "converter", "cli"} and _TOOL.search(path):
            score += 0.42
        if "function" in terms and not _TOOL.search(path):
            score += 0.3
        return score
    if test and "tested" not in terms:
        return -0.2
    return 0


def _media(hit):
    return hit.visual or hit.row["kind"] in {"video", "audio", "image"}


def data_candidates(db, q, terms, hits, columns):
    """Find data exports by name and by an accompanying same-folder report.

    A table of numbers can be nearly meaningless to the text model. This pass
    only handles file searches without filters. It never provides answer text.
    """
    if _purpose(q, set(terms)) != "data":
        return []
    paths = {}
    for hit in hits:
        row = hit.row
        if row["kind"] == "document" and row["family"] and (hit.lexical or hit.semantic >= 0.4):
            folder = ntpath.normcase(ntpath.dirname(row["path"]))
            paths.setdefault(row["family"], set()).add(folder)
            if len(paths) >= 12:
                break
    candidates = []
    if paths:
        params = ",".join("?" * len(paths))
        for row in db.execute(
            f"SELECT {columns} FROM files f WHERE family IN ({params}) LIMIT 100", list(paths)
        ):
            if (
                row["ext"] in _DATA
                and ntpath.normcase(ntpath.dirname(row["path"])) in paths[row["family"]]
            ):
                candidates.append(row)
    words = [t for t in terms if len(t) > 2 and t not in _DATA]
    if words:
        match = "name:(" + " OR ".join('"' + t + '"' for t in words) + ")"
        candidates.extend(
            r
            for r in db.execute(
                f"SELECT {columns} FROM names CROSS JOIN files f ON f.id=names.rowid WHERE names MATCH ? LIMIT 50",
                (match,),
            )
            if r["ext"] in _DATA
        )
    return candidates


def rerank(q, terms, hits, ranked, db=None):
    """Adjust scores in place. Never add candidates or change source metadata."""
    if not terms or len(ranked) < 2 or any(_media(h) for h in ranked[:5]):
        return
    target = set(terms)
    goal = _purpose(q, target)
    subject = target - _GENERIC or target
    variants = _variants(subject)
    lang = next((_LANG[w] for w in q.split() if w in _LANG), None)
    identifiers = re.findall(r"\b\w+_\w+\b", q)
    numbered = {(w, _NUMBER.get(d, d)) for w, d in pairwise(terms) if d in _NUMBER or d.isdigit()}
    paths = {}
    docs = {}
    linked_artifacts = goal in {"data", "source", "test"}
    for h in ranked[:50]:
        row = h.row
        if _media(h) or h.body_terms is None:
            continue
        if linked_artifacts:
            paths[ntpath.normcase(row["path"])] = row["id"]
        docs[row["id"]] = []
    if not docs:
        return
    for h in hits:
        fid = h.row["id"]
        if fid in docs and h.body_terms is not None:
            docs[fid].append(h)
    # Use each file once for term rarity, regardless of its passage count.
    links = {}
    stats = {}
    df = Counter()
    for position, (fid, passages) in enumerate(docs.items()):
        union = set()
        peak = 0
        labels = set()
        semantic = lexical = 0.0
        symbol_hit = False
        numbered_heading = False
        entry_point = False
        procedural_heading = False
        for idx, h in enumerate(passages):
            semantic = max(semantic, h.semantic)
            lexical = max(lexical, h.lexical)
            body = h.row["body"]
            if goal == "source" and ("command line" in q or target & {"cli", "flag", "flags"}):
                entry_point |= bool(re.search(r"\bmain\s*\(|\b__main__\b", body, re.IGNORECASE))
            matched = {variants[w] for w in h.body_terms.intersection(variants)}
            union.update(matched)
            peak = max(peak, len(matched))
            if not matched:
                continue
            if identifiers and any(w in body.casefold() for w in identifiers):
                symbol_hit = True
            if linked_artifacts and h.row["ext"] == "md" and "](" in body:
                # Match only relative references to candidates already present
                # in the results. This never opens or follows a document link.
                for title, ref in dict.fromkeys(_LINK.findall(body)):
                    if ":" in ref or ntpath.isabs(ref):
                        continue
                    relative = ntpath.join(ntpath.dirname(h.row["path"]), ref.split("#", 1)[0])
                    linked = paths.get(ntpath.normcase(ntpath.normpath(relative)))
                    if linked:
                        anchors = {variants[w] for w in _WORD.findall(title.casefold()) if w in variants}
                        links[linked] = max(links.get(linked, 0), len(anchors))
            if h.row["ext"] == "md" and "#" in body:
                for heading in set(_HEADING.findall(body)):
                    parts = _WORD.findall(heading.casefold())
                    if goal == "guide" and target & {"instructions", "reproduce", "procedure", "steps"}:
                        procedural_heading |= bool(
                            {"reproduce", "procedure", "instructions", "steps", "reproduction"}
                            & set(parts)
                        )
                    labels.update(variants[w] for w in parts if w in variants)
                    if numbered and numbered.intersection(pairwise(parts)):
                        numbered_heading = True
            elif (
                position < 15
                and idx < 4
                and h.row["kind"] == "code"
                and goal != "data"
                and not _DECLARATIONS.isdisjoint(h.body_terms)
            ):
                # Bound declaration parsing in large sources. All passages
                # still contribute their already tokenized words above.
                for symbol in set(_SYMBOL.findall(body)):
                    labels.update(variants[w] for w in _WORD.findall(symbol.casefold()) if w in variants)
        df.update(union)
        stats[fid] = (
            union,
            peak,
            labels,
            semantic,
            lexical,
            symbol_hit,
            numbered_heading,
            entry_point,
            procedural_heading,
        )
    n = len(subject)
    for h in ranked[:50]:
        r = h.row
        fid = r["id"]
        if fid not in stats:
            continue
        (
            union,
            peak,
            labels,
            semantic,
            lexical,
            symbol_hit,
            numbered_heading,
            entry_point,
            procedural_heading,
        ) = stats[fid]
        ext = r["ext"]
        title = set(_WORD.findall(r["folded"].rsplit(".", 1)[0]))
        title.update(h.name_terms or ())
        title.discard(ext)
        overlap = {variants[w] for w in title if w in variants}
        rarity = sum(math.log((len(stats) + 1) / (df[w] + 1)) for w in union)
        score = _affinity(goal, ext, r["kind"], r["path"], target)
        if goal == "data" and ext in _DATA:
            score += 0.35 * bool(overlap)
            score += 0.55 * bool(
                title & {"baseline", "initial", "original"}
                and target & {"baseline", "first", "initial", "original"}
            )
            score += 0.55 * bool(numbered.intersection(pairwise(_WORD.findall(r["folded"]))))
        if entry_point:
            score += 0.45
        if procedural_heading:
            score += 0.4
        if title and title.issubset(variants):
            score += 0.17
        if numbered_heading:
            score += 0.9
        if title & _SETUP and target & _SETUP:
            score += 0.35
        if identifiers and any(
            re.search(r"\b" + re.escape(w) + r"\s*\(", r["body"], re.IGNORECASE) for w in identifiers
        ):
            score += 0.17
        score += 0.4 * (ext == lang) + 0.65 * symbol_hit
        score += 0.13 * len(union) / n + 0.23 * peak / n + 0.16 * rarity / n
        score += 0.33 * len(overlap) / math.sqrt(max(len(title), 1)) + 0.38 * len(labels) / math.sqrt(n)
        score += 0.30 * (semantic - h.semantic) + 0.18 * (lexical - h.lexical)
        if linked_artifacts:
            score += 0.46 * min(2, links.get(fid, 0))
        h.score += score
