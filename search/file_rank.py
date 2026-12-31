"""File-level signals computed from the short list. No reading user files at search time."""

import json
import ntpath
import re
from collections import defaultdict
from functools import lru_cache
from itertools import pairwise
from pathlib import Path

from relevance import _CONFIG, _DATA, _LANG, _NUMBER, _REPORT, _TOOL, _media

_TEST = re.compile(
    r"(?:^|[\\/_\-.])(?:test|tests|testing|spec|specs)(?:[\\/_\-.]|$)|(?:tests?|checks?|specs?)\.\w+$",
    re.I,
)
_TEST_REQUEST = frozenset(
    "test tests testing tested unittest assert assertions regression fixture mock simulate checks verify verifies".split()
)
_CODE_REQUEST = frozenset(
    "implement implemented implementation code method function class routine algorithm module parser command worker wrapper library source lookup calculates parse format converts".split()
)
_GUIDE_REQUEST = frozenset(
    "guide instructions manual writeup notes article note explanation explain explains rationale documentation documented document procedure recommendation report tutorial overview".split()
)
_DATA_REQUEST = frozenset(
    "measurements timings dataset export spreadsheet json xlsx csv tsv raw entries totals rows".split()
)
_SCRIPT_REQUEST = frozenset(
    "script scripts utility tool runner generator installer converter setup cli command download downloads installs".split()
)
_BUILD = frozenset(
    "project manifest dependencies compiler build configuration settings compile packing packaging links features binary target executable runtime console targets version".split()
)
_NUMBERS = {
    **_NUMBER,
    **dict(
        zip(
            "thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty".split(),
            map(str, range(13, 21)),
        )
    ),
}


def roles(row):
    ext = row["ext"]
    path = row["path"]
    config = ext in _CONFIG or ext.endswith("proj")
    data = ext in _DATA or row["kind"] == "spreadsheet"
    source = row["kind"] == "code" and not config and not data
    test = bool(_TEST.search(path)) and (source or config)
    script = source and (bool(_TOOL.search(path)) or ext in {"bat", "ps1", "sh"})
    guide = row["kind"] == "document" and ext not in {"txt", "log", "srt"}
    prose = row["kind"] == "document" and not guide and not data
    return source, test, script, config, data, guide, prose


def describe(q, terms, ranked):
    """Query and file role interactions, shared by fitting and inference."""
    requested = set(terms)
    lang = next((_LANG[w] for w in q.split() if w in _LANG), None)
    code = bool(requested & _CODE_REQUEST or lang or "_" in q)
    test = bool(requested & _TEST_REQUEST)
    script = bool(requested & _SCRIPT_REQUEST)
    config = bool(requested & _BUILD)
    guide = bool(requested & _GUIDE_REQUEST or q.startswith(("how to ", "how do i ", "why did ")))
    data = bool(requested & _DATA_REQUEST or "machine readable" in q)
    technical = not q.startswith(_PERSONAL) and q.startswith(
        (
            "where do ",
            "where does ",
            "where are ",
            "where is ",
            "how does ",
            "why does ",
            "how are ",
            "how do we ",
            "what stops ",
            "how is ",
        )
    )
    personal = q.startswith(
        ("who ", "when ", "how many ", "how much ", "where was ", "what did ", "when did ", "where did ")
    ) or bool(requested & {"message", "letter", "email", "meeting", "tomorrow", "yesterday"})
    for h in ranked:
        source, is_test, is_script, _, _, is_guide, prose = roles(h.row)
        yield {
            "script": script and is_script,
            "source": code and source,
            "source_question": technical and source,
            "source_guide": technical and is_guide,
            "letter": personal and prose,
            "prose": not (technical or code or guide or data or test or script or config) and prose,
            "test_request": test and is_test,
            "guide": guide and is_guide,
        }


_PROJECT_TERMS = {
    "executable",
    "compiler",
    "compile",
    "build",
    "desktop",
    "net",
    "dll",
    "project",
    "solution",
}
_PROJECT_SETTINGS = {
    "settings",
    "console",
    "windowed",
    "links",
    "warnings",
    "harness",
    "copies",
    "targets",
    "targeting",
    "references",
}
_MANIFEST_TERMS = {
    "enabling",
    "optional",
    "dependencies",
    "requires",
    "features",
    "manifest",
    "dependency",
    "package",
}
_MANIFEST_SETTINGS = {
    "apis",
    "compiler",
    "package",
    "libraries",
    "build",
    "dependency",
    "modules",
    "packages",
    "dependencies",
}
_GUIDES = {
    "explain",
    "explains",
    "explanation",
    "writeup",
    "documentation",
    "guide",
    "interpretation",
    "instructions",
}
_MEASURES = {
    "results",
    "impact",
    "score",
    "percent",
    "changed",
    "worse",
    "better",
    "deadline",
    "goal",
    "performance",
    "minimum",
}
_VALUES = {
    "data",
    "measured",
    "measurements",
    "timings",
    "json",
    "raw",
    "times",
    "csv",
    "dataset",
    "spreadsheet",
    "tsv",
}
_NARRATIVE = {"md", "rst", "adoc", "docx", "pdf", "odt"}
_UNIT = re.compile(r"\b(\w+)\s+(milliseconds|seconds|minutes|hours|days|bytes|kilobytes|megabytes)\b")
_COMPOUND = re.compile(r"\b\w+_\w+\b")
_QUOTE = re.compile(r"""(?:^|[\s(])['"\x60]([^'"\x60\n]{4,72})['"\x60](?!\w)""")
_CAMEL = re.compile(r"\b\w*[a-z]\w*[a-z][A-Z]\w+\b")
_SWITCH = re.compile(r"(?<!\w)--[a-z][a-z0-9-]*\b")
_USAGE = {"usage", "manual", "instructions", "tutorial", "walkthrough", "install", "installation"}
_SERIES = re.compile(r"^(.+?)[ ._-]*v?(\d+)(?:[ ._-].*)?\.[a-z0-9]+$")


def series_ends(ranked, keys):
    """Resolve 'first' and 'latest' within a numbered series in one directory."""
    first = bool(keys & {"original", "initial", "first", "earliest", "oldest"})
    last = bool(keys & {"latest", "last", "newest", "recent", "final"})
    if first == last or not (
        keys & (_VALUES | {"version", "versions", "release", "draft", "results", "revision", "export"})
    ):
        return set()
    series = defaultdict(dict)
    for h in ranked:
        r = h.row
        match = _SERIES.fullmatch(r["folded"])
        if match:
            group = ntpath.normcase(ntpath.dirname(r["path"])), match[1], r["ext"]
            series[group][r["id"]] = int(match[2])
    ends = set()
    for files in series.values():
        if len(set(files.values())) > 1:
            wanted = (min if first else max)(files.values())
            ends.update(fid for fid, number in files.items() if number == wanted)
    return ends


def structure(raw, q, terms, hits, ranked):
    """Recognize the requested artifact and support it with local evidence.

    Relative names are compared as strings. Only already retrieved results can
    receive credit. The text of a nearby report never becomes a table's quote.
    """
    keys = set(terms)
    project = bool(keys & _PROJECT_TERMS and keys & _PROJECT_SETTINGS)
    manifest = bool(keys & _MANIFEST_TERMS and keys & _MANIFEST_SETTINGS)
    guide = bool(
        keys & (_GUIDES | (_USAGE - {"manual"}))
        or q.endswith(" manual")
        or q.startswith("manual ")
        or (q.startswith("why ") or keys & {"note", "notes", "report"})
        and keys & _MEASURES
    )
    values = bool(
        keys & _VALUES
        or "machine readable" in q
        or "did we record" in q
        or "_" in q
        and "values" in keys
        or keys & {"results", "percentiles", "run", "replay"}
        and keys & {"minutes", "seconds", "trials", "original", "thread"}
    )
    if guide and not keys & {"data", "json", "raw", "csv"}:
        values = False
    want_test = bool(keys & {"tests", "testing", "test", "checks", "check", "harness"})
    # Retain the original casing of identifiers as a signal, including for
    # code queries where splitting camel case would lose the exact match.
    compounds = set(_COMPOUND.findall(q))
    case = {token.casefold() for token in _CAMEL.findall(raw[:500])}
    quotes = set(_QUOTE.findall(q))
    switches = set(_SWITCH.findall(q))
    ends = series_ends(ranked, keys)
    if not (project or manifest or guide or values or compounds or case or quotes or switches or ends):
        return
    reports = {}
    by_id = defaultdict(list)
    for h in hits:
        by_id[h.row["id"]].append(h.row["body"])
    for h in ranked:
        r = h.row
        if r["ext"] in _NARRATIVE:
            reports[ntpath.normcase(ntpath.dirname(r["path"])), r["family"]] = h.score
    pieces = q.replace("-", " ").split()
    phrases = {a + " " + b for a, b in pairwise(pieces) if len(a) + len(b) > 7}
    for h in ranked:
        r = h.row
        ext = r["ext"]
        text = "\n".join(by_id[r["id"]]).casefold()
        add = 0.85 if r["id"] in ends else 0.0
        if project and ext.endswith("proj"):
            add += 2.0 + 1.2 * (want_test == bool(_TEST.search(r["path"])))
        elif manifest and ext in _CONFIG:
            add += 1.5 + min(sum(word in text for word in terms) * 0.3, 1.4)
        elif guide and ext in _NARRATIVE:
            add += 0.95
            if keys & _USAGE and not keys & _MEASURES:
                add += 0.65 * bool(
                    {"readme", "usage", "guide", "manual", "install"} & set(r["family"].split())
                )
            elif _REPORT.search(r["path"]):
                add += 0.55
            if "percent" in keys:
                add += 0.4 * bool(re.search(r"\b\d+\.\d+\s+percentage", text))
        elif values and ext in _DATA:
            add += 0.85
            sibling = reports.get((ntpath.normcase(ntpath.dirname(r["path"])), r["family"]))
            if sibling and "json" not in keys:
                add += 0.35 * min(sibling, 3.5)
            if any(f'"{word}"' in text for word in compounds):
                add += 1.4
            for num, unit in _UNIT.findall(q):
                value = _NUMBERS.get(num, num)
                if value.isdecimal() and re.search(r"\b\w*" + unit + r'"\s*:\s*' + value + r"\b", text):
                    add += 1.65
            if keys & {"data", "json", "record"}:
                normalized = text.replace("-", " ").replace("_", " ")
                add += 0.8 * min(2, sum(pair in normalized for pair in phrases))
            for word in terms:
                if word.isdigit() and len(word) >= 3 and re.search(r"\b" + word + r"\b", text):
                    add += 1.25
        if quotes and any(phrase in text for phrase in quotes):
            add += 1.5
        if switches and switches.intersection(_SWITCH.findall(text)):
            add += 1.0
        if case or compounds:
            literal = sum(word in text for word in case | compounds)
            add += min(1.4, literal * 0.7)
        h.score += add


_TECH = (
    "how does ",
    "where do ",
    "where does ",
    "where are ",
    "where is ",
    "how do we ",
    "why does ",
    "how is ",
    "how are ",
    "why is ",
    "why are ",
    "why do ",
)
_PERSONAL = (
    "who ",
    "when ",
    "how many ",
    "how much ",
    "how did ",
    "what did ",
    "where did ",
    "where is my ",
    "where are my ",
)
_INLINE = re.compile(r"#\[test\]|\[fact\]|@test|def test_|\bassert[!( _]|\bexpect\(")
_VALIDATION = re.compile(r"\bassert(?:[!.( _]|ion)|\b(?:throw|raise)\s+|\b(?:ensure|bail|panic)!")
_EXPORT = re.compile(r"\bmod\s+\w+;|\bexport\s+(?:\*|\{|default)|\b__all__\s*=")
_SCRIPTS = {"py", "sh", "ps1", "bat", "rb", "js"}
_CODE_TERMS = set(
    """token tokens digits model models callback cache timeout keyboard runtime memory app window install buffer entry table worker process thread request server client api database class object array module package function compiler input output key error flag""".split()
)
_CATEGORIES = ("config", "data", "document", "script", "source")
FEATURES = (
    "script",
    "source",
    "source_question",
    "source_guide",
    "letter",
    "prose",
    "test_request",
    "guide",
)
PROJECTION_SCALE = 0.5
FINAL_SHARE = 0.25


def category(row):
    ext = row["ext"]
    if ext in _CONFIG or ext.endswith("proj"):
        return "config"
    if ext in _DATA or row["kind"] == "spreadsheet":
        return "data"
    if row["kind"] == "document" or ext in {"html", "htm"}:
        return "document"
    if row["kind"] == "code":
        return "script" if ext in _SCRIPTS else "source"
    return None


def source_evidence(q, terms, hits, ranked):
    """Bounded tie-breakers for implementation searches, including tests inside a source file."""
    keys = set(terms)
    kinds = {_LANG[w] for w in q.split() if w in _LANG}
    script = bool(
        keys & {"script", "scripts", "generator", "utility", "installer", "converter", "runner"}
    )
    test = bool(keys & _TEST_REQUEST)
    tech = q.startswith(_TECH)
    report = bool(
        keys
        & (
            _GUIDES
            | {"language", "manual", "results", "raw", "times", "timings", "spreadsheet", "measurements"}
        )
    )
    explicit = bool(
        keys
        & (_CODE_REQUEST | {"formatted", "print", "calculate", "check", "checks", "assert", "verify"})
        or "_" in q
    )
    verify = bool(
        keys
        & {
            "verify",
            "assert",
            "assertion",
            "fails",
            "fail",
            "failure",
            "checks",
            "check",
            "simulate",
            "regression",
            "error",
        }
    )
    build = bool(keys & {"module", "modules", "library"} and kinds)
    output = bool(
        tech
        and keys
        & {
            "output",
            "formatted",
            "print",
            "writes",
            "generated",
            "generates",
            "calculates",
            "generator",
            "dataset",
        }
        or "_" in q
        and not q.startswith(("json", "raw"))
        and keys & {"includes", "writes", "outputs", "generates", "creates", "populates"}
    )
    source = bool((tech and not report) or script or explicit or kinds and not report)
    if not (source or test or output) or not (
        explicit or script or test or verify or kinds or output or keys & _CODE_TERMS
    ):
        return
    if q.startswith(_PERSONAL) or keys & {
        "project",
        "manifest",
        "dependencies",
        "compiler",
        "executable",
        "command",
        "configuration",
        "console",
        "instructions",
    }:
        return
    if not any(roles(h.row)[0] for h in ranked):
        return
    records = defaultdict(list)
    for h in hits:
        records[h.row["id"]].append(h.row["body"])
    units = set()
    for number, unit in re.findall(r"\b(\w+)[- ](second|minute|day|hour|millisecond|byte)s?\b", q):
        val = _NUMBERS.get(number, number)
        if val.isdecimal():
            units.add(val)
            if unit == "second":
                units.add(str(int(val) * 1000))
    numbers = set(re.findall(r"\b\d{2,}\b", q))
    # Numeric separators are allowed in literals such as 30_000.
    constants = [
        (re.compile(r"\b" + r"_?".join(val) + r"\b"), 1.9 if val in units else 0.8)
        for val in sorted(numbers | units)
    ]
    compounds = _COMPOUND.findall(q)
    for h in ranked:
        r = h.row
        code, is_test, is_script, *_ = roles(r)
        if not code:
            # Questions about how a dataset is generated often mention the export's format.
            if (output or script) and r["ext"] in _DATA and keys & _VALUES:
                h.score -= 1.75
            continue
        body = "\n".join(records[r["id"]]).casefold()
        add = 0.0
        if output:
            if not compounds:
                add += 1.35
            elif any(w in body for w in compounds):
                add += 3.85
        if source:
            add += 1.05 if tech and not report else 0
            if len(kinds) == 1 and r["ext"] in kinds and not report:
                add += 0.75
            if script and is_script:
                add += 1.5
            if script and r["ext"] in _SCRIPTS:
                add += 0.75
            if script and "__main__" in body:
                add += 0.4
            add += max((value for pattern, value in constants if pattern.search(body)), default=0)
        if verify and not script and _VALIDATION.search(body):
            add += 0.45
        if build and _EXPORT.search(body):
            add += 1.0
        if test and not script:
            if _INLINE.search(body):
                add += 0.98
            elif is_test:
                add += 0.5
            if is_test and not kinds and keys & {"verify", "simulate", "checks", "regression"}:
                add += 1.25
        elif source and not script and is_test:
            add -= 0.25
        h.score += add


def eligible(q, ranked):
    return (
        len(ranked) > 1
        and not any(_media(h) for h in ranked[:5])
        and not any(h.row["folded"] == q for h in ranked[:50])
    )


def signals(raw, q, terms, hits, shortlist):
    """Keep display passages intact and measure the contribution of source intent separately."""
    structure(raw, q, terms, hits, shortlist)
    before = [h.score for h in shortlist]
    source_evidence(q, terms, hits, shortlist)
    for h, prior, features in zip(shortlist, before, describe(q, terms, shortlist)):
        yield h, h.score - prior, features, category(h.row)


@lru_cache(maxsize=1)
def model():
    """Only aggregate vectors and role weights are deployed. No queries, passages or filenames."""
    import numpy as np

    data = json.loads(Path(__file__).with_name("file_rank.json").read_text(encoding="utf-8"))
    weights = data["weights"]
    mean = np.asarray(data["mean"], dtype=np.float32)
    projection = np.asarray([data["roles"][key] for key in _CATEGORIES], dtype=np.float32)
    if (
        data["version"] != 1
        or set(weights) != set(FEATURES)
        or mean.shape != (384,)
        or projection.shape != (len(_CATEGORIES), 384)
        or not np.isfinite(mean).all()
        or not np.isfinite(projection).all()
        or not np.isfinite(list(weights.values())).all()
    ):
        raise ValueError("Invalid MiniLM file ranker")
    return weights, mean, projection


def rerank(raw, q, terms, hits, ranked, vector):
    weights, mean, projection = model()
    affinities = {}
    if vector is not None:
        affinity = projection @ (vector - mean)
        affinities = {
            key: PROJECTION_SCALE * max(0.0, float(v)) for key, v in zip(_CATEGORIES, affinity)
        }
    discounts = {}
    for h, source, features, role in signals(raw, q, terms, hits, ranked[:50]):
        h.score += sum(weights[key] for key, v in features.items() if v) + affinities.get(role, 0.0)
        discounts[h.row["id"]] = (1 - FINAL_SHARE) * source
    ranked.sort(key=lambda h: -h.score)
    # Use broad artifact cues for recall, then emphasize direct textual support within the shortlist.
    ranked[:5] = sorted(ranked[:5], key=lambda h: discounts.get(h.row["id"], 0.0) - h.score)
    return discounts


PASSAGES = 128
CACHE_FILES = 96


def context_vectors(db, cache, fid, dim):
    """Per-searcher LRU, invalidated at each catalog revision. At most 18 MiB for MiniLM."""
    import numpy as np

    if fid in cache:
        cache.move_to_end(fid)
        return cache[fid]
    rows = db.execute(
        """
        SELECT v.vec FROM parts p CROSS JOIN vectors v ON v.part=p.id
        WHERE p.file=? AND v.space='text' ORDER BY p.id LIMIT ?
        """,
        (fid, PASSAGES),
    )
    data = b"".join(blob for (blob,) in rows if len(blob) == 4 * dim)
    matrix = np.frombuffer(data, np.float32).reshape(-1, dim)
    cache[fid] = matrix
    if len(cache) > CACHE_FILES:
        cache.popitem(last=False)
    return matrix


def refine(db, cache, ranked, vector, discounts):
    """Compare the best passage and broader file context when code leads the results.

    With one language across the shortlist, use the mean of passage scores to reward
    repeated support. With mixed file types, normalize the mean embedding to reduce
    the effect of file length and give more weight to the earlier role evidence.
    """
    if len(ranked) < 5 or not all(roles(h.row)[0] for h in ranked[:5]):
        return
    import numpy as np

    group = ranked[:20]
    same_type = all(roles(h.row)[0] and h.row["ext"] == group[0].row["ext"] for h in group)
    for h in group:
        if not roles(h.row)[0]:
            continue
        matrix = context_vectors(db, cache, h.row["id"], len(vector))
        if not len(matrix):
            continue
        sims = matrix @ vector
        if same_type:
            h.score += 3.0 * float(sims.max() + sims.mean())
        else:
            center = matrix.mean(axis=0)
            similarity = float(center @ vector) / max(1e-8, float(np.linalg.norm(center)))
            h.score += 1.5 * (float(sims.max()) + similarity)
    group.sort(key=lambda h: -h.score)
    group[:5] = sorted(group[:5], key=lambda h: discounts.get(h.row["id"], 0.0) - h.score)
    ranked[: len(group)] = group
