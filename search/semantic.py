"""Offline ONNX inference, bounded HNSW segments and exact cosine refinement."""

import os
from collections import OrderedDict
from pathlib import Path

import packs

os.environ["TOKENIZERS_PARALLELISM"] = "false"
os.environ["HF_HUB_OFFLINE"] = "1"
os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"
os.environ["OPENBLAS_NUM_THREADS"] = "1"

ASSETS = Path(__file__).resolve().parents[1] / "models/search"
BUCKET = 32768  # also in catalog.vector_removed
DEFAULT = "mini"
RERANK = "context"


def can_embed(model):
    return bool(model) and (model != "multi" or packs.has_pack("languages"))


class Encoder:
    def __init__(self, name):
        import onnxruntime as ort
        from tokenizers import Tokenizer

        ort.disable_telemetry_events()
        self.name = name
        base = packs.model_dir(name) if name in ("mini", "multi") else ASSETS / name
        self.tokenizer = Tokenizer.from_file(str(base / "tokenizer.json"))
        self.tokenizer.enable_padding(pad_id=int(name == "multi"))
        self.tokenizer.enable_truncation(max_length=96 if name in ("tiny", "rank") else 160)
        options = ort.SessionOptions()
        options.intra_op_num_threads = 5
        options.inter_op_num_threads = 1
        options.add_session_config_entry("session.intra_op.allow_spinning", "0")
        options.enable_cpu_mem_arena = False
        self.session = ort.InferenceSession(
            str(base / "model_quantized.onnx"), options, providers=["CPUExecutionProvider"]
        )

    def batch(self, inputs):
        import numpy as np

        batch = self.tokenizer.encode_batch(inputs)
        args = {
            "input_ids": np.array([x.ids for x in batch], np.int64),
            "attention_mask": np.array([x.attention_mask for x in batch], np.int64),
            "token_type_ids": np.array([x.type_ids for x in batch], np.int64),
        }
        y = self.session.run(None, args)[0]
        if y.ndim == 2:
            return y[:, 0]
        mask = args["attention_mask"][:, :, None].astype(np.float32)
        vec = (y * mask).sum(axis=1) / mask.sum(axis=1)
        if self.name == "nomic":
            vec -= vec.mean(axis=1, keepdims=True)
        vec /= np.maximum(1e-10, np.linalg.norm(vec, axis=1, keepdims=True))
        return vec

    def embed(self, texts, query=False):
        import numpy as np

        if self.name == "nomic":
            prefix = "search_query: " if query else "search_document: "
            texts = [prefix + t for t in texts]
        return np.concatenate([self.batch(texts[i : i + 12]) for i in range(0, len(texts), 12)])

    def predict(self, query, texts):
        import numpy as np

        return np.concatenate(
            [self.batch([(query, t) for t in texts[i : i + 16]]) for i in range(0, len(texts), 16)]
        )


def graph_for(db, space, bucket, dim, cached=None):
    import numpy as np
    from usearch.index import Index

    high = bucket * BUCKET - 1
    index = Index(
        ndim=dim, metric="cos", dtype="i8", connectivity=12, expansion_add=64, expansion_search=96
    )
    if cached is not None:
        high, index = cached
    else:
        row = db.execute(
            "SELECT high,graph FROM graphs WHERE space=? AND bucket=?", (space, bucket)
        ).fetchone()
        if row:
            high = row[0]
            index.load(row[1])
    cursor = db.execute(
        "SELECT part,vec FROM vectors WHERE space=? AND part>? AND part<? ORDER BY part",
        (space, high, (bucket + 1) * BUCKET),
    )
    while rows := cursor.fetchmany(2048):
        keys = np.array([r[0] for r in rows], np.uint64)
        data = np.frombuffer(b"".join(r[1] for r in rows), np.float32).reshape(len(rows), dim)
        index.add(keys, data, threads=4)
        high = rows[-1][0]
    return high, index


def persist_graphs(db):
    """Checkpoint graphs through SQLCipher, never to a plaintext sidecar."""
    import routing

    for space in ("text", "visual"):
        row = db.execute("SELECT length(vec)/4 FROM vectors WHERE space=? LIMIT 1", (space,)).fetchone()
        if not row:
            continue
        if (
            db.execute("SELECT 1 FROM cells WHERE space=? LIMIT 1", (space,)).fetchone()
            or db.execute(
                "SELECT 1 FROM vectors WHERE space=? LIMIT 1 OFFSET ?", (space, routing.THRESHOLD - 1)
            ).fetchone()
        ):
            routing.persist(db, space, row[0])
        else:
            persist_small(db, space, row[0])


def persist_small(db, space, dim):
    import routing

    for bucket, high in routing.ranges(db, space):
        if db.execute(
            "SELECT 1 FROM graphs WHERE space=? AND bucket=? AND high=?", (space, bucket, high)
        ).fetchone():
            continue
        gen = db.execute("SELECT generation FROM state").fetchone()[0]
        end, index = graph_for(db, space, bucket, dim)
        if len(index):
            db.execute(
                """INSERT OR REPLACE INTO graphs SELECT ?,?,?,? FROM state
                          WHERE generation=?""",
                (space, bucket, end, index.save(), gen),
            )


class Neighbors:
    def __init__(self, db):
        self.db = db
        self.cache = OrderedDict()
        self.generation = None
        self.routers = {}

    def search(self, space, vector, count=80):
        import numpy as np

        gen = self.db.execute("SELECT generation FROM state").fetchone()[0]
        if gen != self.generation:
            self.cache.clear()
            self.routers.clear()
            self.generation = gen
        if space not in self.routers:
            from routing import Router

            self.routers[space] = Router(self.db, space, len(vector))
        router = self.routers[space]
        scores = router.nearest(vector, count * 2)
        # Keep immediate coverage of newly added passages before the next seal.
        for bucket, after in router.pending.items():
            key = (space, bucket)
            cached = self.cache.pop(key, None)
            if cached is None and after >= bucket * BUCKET:
                from routing import router_index

                cached = after, router_index(len(vector))
            high, index = graph_for(self.db, space, bucket, len(vector), cached)
            self.cache[key] = high, index
            if len(self.cache) > 6:
                self.cache.popitem(last=False)
            if len(index):
                scores.extend(index.search(vector, count=count * 2, threads=1).to_list())
        if not scores:
            return {}
        # Leaf candidates were already rescored against the query with int8
        # dot products. Keep a smaller margin for full-precision refinement.
        keep = count + count // 2 if router.graph and not router.pending else count * 2
        ids = [int(i) for i, _ in sorted(scores, key=lambda p: p[1])[:keep]]
        params = ",".join("?" for _ in ids)
        candidates = [
            (i, float(np.frombuffer(v, np.float32) @ vector))
            for i, v in self.db.execute(
                f"SELECT part,vec FROM vectors WHERE space=? AND part IN ({params})", [space, *ids]
            )
        ]
        return dict(sorted(candidates, key=lambda p: -p[1])[:count])
