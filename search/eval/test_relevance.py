"""Small artificial cases independent of the retrieval evaluation library."""

import re
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from relevance import rerank


def hit(fid, name, body="", kind="code", visual=0):
    def tokens(s):
        return set(re.findall(r"[^\W_]+", s.lower()))

    return SimpleNamespace(
        row={
            "id": fid,
            "path": "C:\\Sample\\" + name,
            "kind": kind,
            "body": body,
            "ext": name.split(".")[-1].lower(),
            "folded": name.split("\\")[-1].lower(),
        },
        score=1.0,
        lexical=0.5,
        semantic=0.5,
        visual=visual,
        name_terms=tokens(name.split("\\")[-1]),
        body_terms=tokens(body),
    )


class EvidenceTests(unittest.TestCase):
    def test_implementation_outweighs_an_incidental_reference(self):
        ranked = [hit(1, "a.py", "foo = locate(pos)"), hit(2, "b.py", "def locate(pos):")]
        rerank("locate function", ["locate", "function"], ranked, ranked)
        self.assertGreater(ranked[1].score, ranked[0].score)

    def test_aggregate_does_not_replace_snippet_or_reward_repeated_boilerplate(self):
        a = hit(1, "a.md", "Carrot", "document")
        b = hit(2, "b.md", "Carrot", "document")
        other = hit(2, "b.md", "Ginger", "document")
        rerank("carrot ginger", ["carrot", "ginger"], [a] * 15 + [b, other], [a, b])
        self.assertGreater(b.score, a.score)
        self.assertEqual(b.row["body"], "Carrot")

    def test_explicit_test_request(self):
        a, b = hit(1, "writer.ts"), hit(2, "tests\\writer.ts")
        rerank("writer tests", ["writer", "tests"], [a, b], [a, b])
        self.assertGreater(b.score, a.score)

    def test_numbered_headings(self):
        a = hit(1, "a.md", "# Chapter 2", "document")
        b = hit(2, "b.md", "# Chapter 3", "document")
        rerank("chapter three", ["chapter", "three"], [a, b], [a, b])
        self.assertGreater(b.score, a.score)

    def test_link_credit_only_for_matching_relative_target(self):
        docs = hit(
            1,
            "docs\\page.md",
            "[wages](../a/records.csv) [wages](https://storage/records.csv)",
            "document",
        )
        a, b = hit(2, "a\\records.csv"), hit(3, "b\\records.csv")
        ranked = [docs, a, b]
        rerank("wages dataset", ["wages", "dataset"], ranked, ranked)
        self.assertGreater(a.score, b.score)
        self.assertEqual(len(ranked), 3)

    def test_unassigned_passage_is_ignored(self):
        a, b = hit(1, "first.py"), hit(2, "second.py")
        extra = hit(2, "second.py", "def compare_prices():")
        extra.body_terms = None
        rerank("compare_prices function", ["compare", "prices", "function"], [a, b, extra], [a, b])
        self.assertEqual(a.score, b.score)

    def test_preserve_media_order(self):
        for kind in ("image", "video", "audio"):
            a, b = hit(1, "a.bin", kind=kind), hit(2, "shoes.py", "shoes")
            rerank("shoes", ["shoes"], [a, b], [a, b])
            self.assertEqual([a.score, b.score], [1, 1])


if __name__ == "__main__":
    unittest.main()
