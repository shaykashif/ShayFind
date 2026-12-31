"""Large libraries: encrypted, bounded leaves under a cosine HNSW routing layer.

A sequence of well separated planes partitions each 32K ingestion range into
balanced neighborhoods. Only a few of the best matching 8-bit leaves and the
original full vectors of their finalists need to be decrypted for a query.
"""

from collections import OrderedDict

from catalog import transaction

BUCKET = 32768
CELL = 128
THRESHOLD = 65536


def partitions(matrix):
    import numpy as np

    n = len(matrix)
    depth = max(0, (n // CELL).bit_length() - 1)
    if not depth:
        yield np.arange(n)
        return
    # Estimate directions of high variance from a bounded deterministic sample.
    sample = matrix[np.linspace(0, n - 1, min(n, 1024), dtype=int)]
    sample = sample - sample.mean(axis=0)
    rng = np.random.default_rng(43)
    directions = rng.standard_normal((matrix.shape[1], depth), dtype=np.float32)
    for _ in range(3):
        directions, _ = np.linalg.qr(sample.T @ (sample @ directions))
    proj = (matrix @ directions).T.copy()
    chunks = [np.arange(n)]
    for axis in proj:
        next_chunks = []
        for chunk in chunks:
            cut = len(chunk) // 2
            order = chunk[np.argpartition(axis[chunk], cut)]
            next_chunks.extend((order[:cut], order[cut:]))
        chunks = next_chunks
    yield from chunks


def pack(keys, matrix):
    import numpy as np

    for chunk in partitions(matrix):
        x = matrix[chunk]
        centroid = x.mean(axis=0)
        centroid /= max(1e-12, np.linalg.norm(centroid))
        codes = np.clip(np.rint(x * 255), -127, 127).astype(np.int8)
        yield centroid.tobytes(), keys[chunk].astype(np.int64).tobytes(), codes.tobytes()


def install(db, space, bucket, high, cells):
    # Called inside the same transaction as a bulk insert, or after checking
    # the generation of a snapshot. SQLCipher covers all tables and journals.
    db.execute("DELETE FROM cells WHERE space=? AND bucket=?", (space, bucket))
    db.execute("DELETE FROM graphs WHERE space=? AND bucket=?", (space, bucket))
    db.execute("DELETE FROM routers WHERE space=?", (space,))
    db.executemany(
        "INSERT INTO cells(space,bucket,high,center,members,codes) VALUES(?,?,?,?,?,?)",
        ((space, bucket, high, *c) for c in cells),
    )
    db.execute("UPDATE state SET generation=generation+1")


def router_index(dim):
    from usearch.index import Index

    return Index(
        ndim=dim, metric="cos", dtype="i8", connectivity=12, expansion_add=64, expansion_search=96
    )


def build_router(db, space, dim):
    import numpy as np

    index = router_index(dim)
    cursor = db.execute("SELECT id,center FROM cells WHERE space=? ORDER BY id", (space,))
    while rows := cursor.fetchmany(4096):
        ids = np.array([r[0] for r in rows], np.uint64)
        centers = np.frombuffer(b"".join(r[1] for r in rows), np.float32).reshape(len(rows), dim)
        index.add(ids, centers, threads=6)
    return index


def seal(db, space, dim):
    if db.execute("SELECT 1 FROM routers WHERE space=?", (space,)).fetchone():
        return
    generation = db.execute("SELECT generation FROM state").fetchone()[0]
    graph = build_router(db, space, dim)
    if len(graph):
        db.execute(
            "INSERT OR REPLACE INTO routers SELECT ?,? FROM state WHERE generation=?",
            (space, graph.save(), generation),
        )


def persist(db, space, dim):
    import numpy as np

    # Do not group BLOB values, nor read full vectors from unchanged buckets.
    for bucket, high in ranges(db, space):
        if db.execute(
            "SELECT 1 FROM cells WHERE space=? AND bucket=? AND high=?", (space, bucket, high)
        ).fetchone():
            continue
        gen = db.execute("SELECT generation FROM state").fetchone()[0]
        rows = db.execute(
            "SELECT part,vec FROM vectors WHERE space=? AND part BETWEEN ? AND ? ORDER BY part",
            (space, bucket * BUCKET, high),
        ).fetchall()
        if not rows:
            continue
        keys = np.array([r[0] for r in rows], np.int64)
        matrix = np.frombuffer(b"".join(r[1] for r in rows), np.float32).reshape(len(rows), dim)
        cells = list(pack(keys, matrix))
        with transaction(db):
            if db.execute("SELECT generation FROM state").fetchone()[0] == gen:
                install(db, space, bucket, high, cells)
    seal(db, space, dim)


def ranges(db, space):
    low = 0
    while row := db.execute(
        "SELECT part FROM vectors WHERE space=? AND part>=? ORDER BY part LIMIT 1", (space, low)
    ).fetchone():
        bucket = row[0] // BUCKET
        low = (bucket + 1) * BUCKET
        high = db.execute(
            "SELECT part FROM vectors WHERE space=? AND part<? ORDER BY part DESC LIMIT 1", (space, low)
        ).fetchone()
        if high:
            yield bucket, high[0]


class Router:
    def __init__(self, db, space, dim):
        self.db = db
        self.space = space
        self.dim = dim
        self.pending = {}
        self.graph = None
        self.revision = -1
        self.leaves = OrderedDict()

    def refresh(self):
        rev = self.db.execute("SELECT revision FROM state").fetchone()[0]
        if rev == self.revision:
            return
        self.revision = rev
        spans = dict(
            self.db.execute(
                "SELECT bucket,max(high) FROM cells WHERE space=? GROUP BY bucket", (self.space,)
            )
        )
        self.pending = {
            bucket: spans.get(bucket, bucket * BUCKET - 1)
            for bucket, high in ranges(self.db, self.space)
            if high > spans.get(bucket, -1)
        }
        if spans and not self.graph:
            row = self.db.execute("SELECT graph FROM routers WHERE space=?", (self.space,)).fetchone()
            if row:
                self.graph = router_index(self.dim)
                self.graph.load(row[0])
            else:
                self.graph = build_router(self.db, self.space, self.dim)

    def nearest(self, vector, n):
        import numpy as np

        self.refresh()
        if not self.graph:
            return []
        cells = self.graph.search(vector, count=12, threads=1).keys
        ids = [int(i) for i in cells]
        missing = [i for i in ids if i not in self.leaves]
        if missing:
            mark = ",".join("?" * len(missing))
            for i, keys, codes in self.db.execute(
                f"SELECT id,members,codes FROM cells WHERE id IN ({mark})", missing
            ):
                self.leaves[i] = (
                    np.frombuffer(keys, np.int64),
                    np.frombuffer(codes, np.int8).reshape(-1, self.dim),
                )
        results = []
        for i in ids:
            keys, codes = self.leaves[i]
            sims = codes.astype(np.float32) @ vector
            results.append((keys, sims))
            self.leaves.move_to_end(i)
        while len(self.leaves) > 256:
            self.leaves.popitem(last=False)
        keys = np.concatenate([k for k, s in results])
        sims = np.concatenate([s for k, s in results])
        keep = np.argpartition(-sims, min(n, len(keys)) - 1)[:n]
        return list(zip(keys[keep].tolist(), (1 - sims[keep] / 255).tolist()))
