"""Run from the repo root on Windows with ShayFind dependencies and pywin32.
Pass a fresh empty directory in an indexed location. Creates 500 sample files."""

from pathlib import Path
from tempfile import TemporaryDirectory
import sys, random, time, statistics

sys.path.insert(0, str(Path("search").resolve()))
import win32com.client
import catalog
from ingest import register, walk
from engine import Search

root = Path(sys.argv[1]).resolve()
if not root.is_dir() or "'" in str(root):
    raise ValueError("Choose an existing directory without apostrophes")


def name(i):
    return f"quartz{i:04d} minutes.txt"


samples = {name(i) for i in range(1, 501)}
if not any(root.iterdir()):
    for n in samples:
        with (root / n).open("x") as file:
            file.write("Meeting notes")
    print("Created sample files. Wait for Windows indexing and run again.")
    sys.exit(0)
if {p.name for p in root.iterdir()} != samples:
    raise ValueError("Use an empty directory or the original fixture")
c = win32com.client.Dispatch("ADODB.Connection")
c.Open("Provider=Search.CollatorDSO;Extended Properties='Application=Windows';")


def windows(prefix, indexed=True):
    sql = f"SELECT TOP 5 System.FileName FROM SYSTEMINDEX WHERE SCOPE='file:{root.as_posix()}' AND System.FileName LIKE '{prefix}%'"
    if indexed:
        sql = (
            sql.split(" AND System.FileName")[0]
            + f""" AND CONTAINS(System.FileName, '"{prefix}*"')"""
        )
    rows = c.Execute(sql)[0]
    result = []
    while not rows.EOF:
        result.append(rows.Fields.Item(0).Value)
        rows.MoveNext()
    rows.Close()
    return result


with TemporaryDirectory() as home:
    db = catalog.connect(Path(home) / "state", initialize=True)
    catalog.add(db, root)
    folder = next(iter(catalog.roots(db)))
    register(db, folder, walk(root))
    s = Search(db, model=None, rerank=None)

    def shayfind(prefix):
        return [Path(x["path"]).name for x in s.search(prefix, names=True, limit=5)]

    def wildcard(prefix):
        return windows(prefix, False)

    ids = random.Random(317).sample(range(1, 501), 220)

    def measure():
        timings = [[], [], []]
        for k, i in enumerate(ids):
            prefix = name(i).split()[0]
            for ix in [(k + j) % 3 for j in range(3)]:
                start = time.perf_counter_ns()
                result = (windows, shayfind, wildcard)[ix](prefix)
                ms = (time.perf_counter_ns() - start) / 1e6
                assert result == [name(i)], (ix, i, result)
                if k >= 20:
                    timings[ix].append(ms)
        for label, t in zip(
            ("Windows Search CONTAINS", "ShayFind", "Windows Search LIKE"), timings
        ):
            print(label, len(t), "median", statistics.median(t), "p95", sorted(t)[189])

    try:
        measure()
    finally:
        db.close()
        c.Close()
