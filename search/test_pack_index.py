"""Optional media and language transitions in disposable encrypted libraries."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import numpy as np
from PIL import Image

import catalog
import engine
import ingest
import media
import packs


class PackIndex(unittest.TestCase):
    def setUp(self):
        base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.home = base / "profile"
        self.folder = base / "library"
        self.folder.mkdir()
        self.installed = set()
        self.enterContext(patch.object(packs, "has_pack", self.installed.__contains__))
        self.enterContext(patch.object(media, "_ocr", return_value="pineapple"))
        self.enterContext(patch.object(ingest.Indexer, "encode",
                                       side_effect=lambda texts: np.ones((len(texts), 3), np.float32)))
        self.db = catalog.connect(self.home, initialize=True)
        self.addCleanup(lambda: self.db.close())
        catalog.add(self.db, self.folder)
        self.fid, self.folder = next(iter(catalog.roots(self.db).items()))

    def restart(self):
        self.db.close()
        self.db = catalog.connect(self.home, initialize=True)

    def pending(self):
        return {r[0] for r in self.db.execute("SELECT name FROM files WHERE ready<>1")}

    def scan(self):
        ingest.register(self.db, self.fid, ingest.walk(self.folder))
        worker = ingest.Indexer(self.db, self.db.execute("SELECT model FROM state").fetchone()[0])
        for row in self.db.execute("SELECT * FROM files WHERE ready<>1").fetchall():
            worker.index(row)
        self.assertFalse(self.pending())

    def vectors(self, space):
        return dict(self.db.execute("""SELECT name, p.id FROM files f JOIN parts p ON p.file=f.id
                    JOIN vectors v ON v.part=p.id WHERE v.space=?""", (space,)))

    def picture(self):
        path = self.folder / "fruit.jpg"
        Image.new("RGB", (80, 40), "gold").save(path)
        return path

    def test_core_omits_optional_imports_and_preserves_ocr(self):
        picture = self.picture()
        for suffix in ("dng", "heic", "mp3", "mp4"):
            (self.folder / f"item.{suffix}").write_bytes(b"no decoder")
        imports = ("av", "exifread", "rawpy", "pi_heif", "faster_whisper", "kaldi_native_fbank")
        with patch.dict(sys.modules, {key: None for key in imports}), patch.object(
            media, "_session", side_effect=AssertionError("unexpected optional model")
        ):
            self.scan()
            with self.assertRaisesRegex(ValueError, "Photos"):
                media.embed_example(picture)
            self.assertEqual(self.db.execute("SELECT count(*) FROM files").fetchone()[0], 5)
            self.assertFalse(self.vectors("visual"))
            self.assertEqual(set(self.vectors("text")), {picture.name})
            self.assertEqual(self.db.execute("SELECT count(*) FROM previews").fetchone()[0], 1)
            self.assertEqual(engine.Search(self.db, model=None).search("pineapple")[0]["path"], str(picture))
        catalog.remove(self.db, self.folder)
        self.assertIsNone(self.db.execute("SELECT 1 FROM pending_packs").fetchone())

    def recording_fixtures(self):
        (self.folder / "film.mp4").write_bytes(b"movie")
        (self.folder / "song.wav").write_bytes(b"audio")
        self.picture()
        (self.folder / "notes.txt").write_text("unrelated")
        self.enterContext(patch.object(media, "_speech",
                                       return_value=[media.MediaPart("meeting", 0, 3)]))
        frame = Image.new("RGB", (80, 40), "red")
        self.enterContext(patch.object(media, "_frames", return_value=[(0, frame)]))
        self.enterContext(patch.object(media, "_metadata", return_value=""))
        self.enterContext(patch.object(media, "_image_vector", return_value=np.ones(3, np.float32)))
        self.scan()

    def test_recordings_then_photos_and_core_downgrade(self):
        self.recording_fixtures()
        original = self.vectors("text")["notes.txt"]
        self.installed.add("recordings")
        self.restart()
        self.assertEqual(self.pending(), {"song.wav", "film.mp4"})
        self.scan()
        self.assertFalse(self.vectors("visual"))
        audio = self.vectors("text")["song.wav"]
        self.assertEqual(self.db.execute("SELECT count(*) FROM parts WHERE start IS NOT NULL").fetchone()[0], 3)
        self.installed.add("photos")
        self.assertEqual(catalog.refresh_packs(self.db), 2)
        self.assertEqual(self.pending(), {"fruit.jpg", "film.mp4"})
        self.scan()
        visual, text = self.vectors("visual"), self.vectors("text")
        self.assertEqual(set(visual), {"fruit.jpg", "film.mp4"})
        self.assertEqual((text["notes.txt"], text["song.wav"]), (original, audio))
        self.installed.clear()
        self.restart()
        self.assertFalse(self.pending())
        self.scan()
        self.assertEqual(self.vectors("text"), text)
        self.assertEqual(self.vectors("visual"), visual)
        with patch.object(media, "embed_query", side_effect=AssertionError("disabled vision model")):
            query = engine.Search(self.db, rerank=None)
            with patch.object(engine, "Encoder") as encoder:
                encoder.return_value.embed.return_value = np.ones((1, 3), np.float32)
                self.assertTrue(query.search("pineapple"))

    def test_legacy_visual_upgrade_preserves_other_data(self):
        self.installed.update(("photos", "recordings"))
        self.recording_fixtures()
        self.assertTrue(self.vectors("visual"))
        text = self.vectors("text")
        self.db.execute("DROP TABLE encoders")
        self.installed.remove("photos")
        self.restart()
        self.assertFalse(self.vectors("visual"))
        self.assertEqual(self.vectors("text"), text)
        self.assertFalse(self.pending())
        self.installed.add("photos")
        self.assertEqual(catalog.refresh_packs(self.db), 2)
        self.scan()
        fresh = self.vectors("visual")
        self.assertEqual(set(fresh), {"fruit.jpg", "film.mp4"})
        self.restart()
        self.assertEqual(self.vectors("visual"), fresh)
        self.assertFalse(self.pending())

    def test_photos_then_recordings(self):
        self.recording_fixtures()
        self.installed.add("photos")
        self.assertEqual(catalog.refresh_packs(self.db), 1)
        self.assertEqual(self.pending(), {"fruit.jpg"})
        self.scan()
        with self.assertRaisesRegex(ValueError, "Recordings"):
            media.embed_example(self.folder / "film.mp4")
        self.installed.add("recordings")
        self.restart()
        self.assertEqual(self.pending(), {"song.wav", "film.mp4"})
        self.scan()
        self.assertEqual(set(self.vectors("visual")), {"fruit.jpg", "film.mp4"})
        self.assertEqual(catalog.refresh_packs(self.db), 0)

    def test_legacy_media_recovery_and_retry(self):
        self.picture()
        self.scan()
        original = self.vectors("text")
        self.db.execute("DROP TABLE pending_packs")  # Emulate a pre-pack library.
        self.installed.add("photos")
        self.restart()
        self.assertEqual(self.pending(), {"fruit.jpg"})
        worker = ingest.Indexer(self.db)
        for _ in range(2):
            row = self.db.execute("SELECT * FROM files").fetchone()
            with patch.object(ingest, "read", side_effect=ValueError("decode failed")):
                with self.assertRaises(ValueError):
                    worker.index(row)
            worker.failed(row)
            self.assertEqual(self.vectors("text"), original)
            self.assertEqual(self.db.execute("SELECT count(*) FROM previews").fetchone()[0], 1)
        with patch.object(media, "_image_vector", return_value=np.ones(3)), patch.object(
            media, "_metadata", return_value=""
        ):
            self.scan()
        self.assertEqual(set(self.vectors("visual")), {"fruit.jpg"})
        self.assertEqual(catalog.refresh_packs(self.db), 0)

    def test_missing_languages_preserves_previous_model_and_defers_new_text(self):
        self.installed.add("languages")
        catalog.switch_model(self.db, "multi")
        (self.folder / "first.txt").write_text("one")
        self.scan()
        first = self.vectors("text")["first.txt"]
        self.installed.clear()
        self.restart()
        self.assertEqual(self.db.execute("SELECT model FROM state").fetchone()[0], "multi")
        (self.folder / "new.txt").write_text("kiwi")
        self.scan()
        self.assertEqual(self.vectors("text"), {"first.txt": first})
        with patch.object(engine, "Encoder", side_effect=AssertionError("disabled language model")):
            self.assertTrue(engine.Search(self.db, model="multi").search("kiwi"))
        self.installed.add("languages")
        self.assertEqual(catalog.refresh_packs(self.db), 1)
        self.assertEqual(self.pending(), {"new.txt"})
        with patch.object(ingest, "read", side_effect=AssertionError("unneeded reread")):
            self.scan()
        text = self.vectors("text")
        self.assertEqual(set(text), {"first.txt", "new.txt"})
        self.assertEqual(text["first.txt"], first)
