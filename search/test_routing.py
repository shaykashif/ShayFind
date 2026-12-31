"""Cover the large-library path with a small real SQLCipher database."""

import unittest
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import catalog
import numpy as np
import routing
from semantic import Neighbors, persist_graphs


class RoutedSearch(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(TemporaryDirectory()))
        self.db = self.enterContext(closing(catalog.connect(self.home, initialize=True)))
        self.enterContext(patch.object(routing, "THRESHOLD", 32))
        self.db.execute("INSERT INTO folders VALUES(1,'test-root')")
        for fid in (1, 2):
            self.db.execute(
                """INSERT INTO files VALUES(?,1,?,'test','test','document','md',0,0,NULL,'',1)""",
                (fid, str(fid)),
            )
        self.ann = Neighbors(self.db)
        rng = np.random.default_rng(19023)
        matrix = rng.standard_normal((530, 32), dtype=np.float32)
        self.matrix = matrix / np.linalg.norm(matrix, axis=1, keepdims=True)

    def insert(self, start, end, file=1):
        with catalog.transaction(self.db):
            for i in range(start, end):
                self.db.execute("INSERT INTO parts(id,file,body) VALUES(?,?,'entry')", (i, file))
                self.db.execute(
                    "INSERT INTO vectors VALUES(?,'text',?)", (i, self.matrix[i % 530].tobytes())
                )

    def find(self, i, ann=None):
        hits = (ann or self.ann).search("text", self.matrix[i % 530], 5)
        self.assertEqual(next(iter(hits)), i)
        self.assertAlmostEqual(hits[i], 1.0, places=5)

    def test_migrate_reopen_append_and_backfill(self):
        self.insert(1, 25)
        persist_graphs(self.db)
        self.find(4)
        self.insert(26, 515)
        persist_graphs(self.db)
        self.assertFalse(self.db.execute("SELECT 1 FROM graphs").fetchone())
        self.assertEqual(self.db.execute("SELECT sum(length(members)/8) FROM cells").fetchone()[0], 513)
        self.find(133)
        self.assertFalse(self.ann.cache)
        with closing(catalog.connect(self.home)) as reopened:
            self.find(160, Neighbors(reopened))
        self.insert(515, 517)
        self.find(516)
        self.insert(25, 26)
        self.assertFalse(self.db.execute("SELECT 1 FROM routers").fetchone())
        self.find(25)
        persist_graphs(self.db)
        self.find(516)
        self.assertFalse(self.ann.cache)
        self.assertEqual(self.db.execute("SELECT sum(length(members)/8) FROM cells").fetchone()[0], 516)

    def test_sparse_ranges_and_forgetting(self):
        self.insert(1, 90)
        i = 3 * routing.BUCKET + 1
        self.insert(i, i + 50, file=2)
        persist_graphs(self.db)
        self.find(i)
        self.find(41)
        self.db.execute("DELETE FROM files WHERE id=2")
        self.assertFalse(self.db.execute("SELECT 1 FROM cells WHERE bucket=3").fetchone())
        self.assertFalse(self.db.execute("SELECT 1 FROM routers").fetchone())
        self.assertNotIn(i, self.ann.search("text", self.matrix[i % 530], 5))
        self.find(41)
        persist_graphs(self.db)
        catalog.remove(self.db, "test-root")
        self.assertFalse(self.ann.search("text", self.matrix[41], 5))
        for table in ("vectors", "graphs", "routers", "cells"):
            self.assertFalse(self.db.execute(f"SELECT 1 FROM {table}").fetchone(), table)

    def test_model_switch_retains_visual_vectors(self):
        self.insert(1, 120)
        self.db.execute("INSERT INTO vectors SELECT part,'visual',vec FROM vectors WHERE space='text'")
        persist_graphs(self.db)
        self.find(40)
        catalog.switch_model(self.db, "multi")
        self.assertFalse(self.ann.search("text", self.matrix[40], 5))
        self.assertEqual(next(iter(self.ann.search("visual", self.matrix[40], 5))), 40)
        self.assertEqual(self.db.execute("SELECT space FROM routers").fetchone()[0], "visual")
