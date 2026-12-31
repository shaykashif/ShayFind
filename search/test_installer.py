"""Pack installation tests use disposable storage and no network."""
import io
from pathlib import Path
import tempfile
import threading
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import install_packs as setup
import packs


class Downloads(unittest.TestCase):
    def setUp(self):
        profile = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.store = profile / "packs" / "trial"
        self.enterContext(patch.multiple(packs, PROFILE=profile, STORE=self.store, _locations={}))
        self.stop = threading.Event()

    def test_no_network_for_discovery(self):
        with patch("install_packs.build_opener", side_effect=AssertionError("unexpected network")):
            options = setup.plan()
            self.assertEqual(set(options), set(packs.GROUPS))
            for items in options.values():
                for item in items:
                    self.assertEqual(item["url"], setup.check_url(item["url"]))
                    self.assertEqual(len(bytes.fromhex(item["sha256"])), 32)
                    self.assertGreater(item["size"], 0)
        for url in ["file:///C:/test", "http://github.com/example", "https://github.com.example.org/a"]:
            with self.assertRaises(setup.SetupError):
                setup.check_url(url)

    def test_bad_checksum_does_not_publish(self):
        data = b"unexpected bytes"
        item = setup.plan()["languages"][0]
        item["size"] = len(data)
        reply = io.BytesIO(data)
        reply.status = 200
        reply.url = item["url"]
        with (patch.object(setup, "plan", return_value={"languages": [item]}),
              patch.object(setup, "build_opener") as opener):
            opener.return_value.open.return_value = reply
            with self.assertRaisesRegex(setup.SetupError, "Checksum"):
                setup.install("languages", lambda *_: None, self.stop)
        self.assertEqual(list(self.store.iterdir()), [])

    def test_cancel_retry_and_already_installed(self):
        def write(item, path, update, check):
            path.write_bytes(b"test")
            update(item["size"])
            check()

        self.stop.set()
        with patch.object(setup, "fetch", side_effect=write) as download:
            with self.assertRaisesRegex(setup.SetupError, "cancelled"):
                setup.install("languages", lambda *_: None, self.stop)
            self.assertEqual(list(self.store.iterdir()), [])
            self.stop.clear()
            setup.install("languages", lambda *_: None, self.stop)
            count = download.call_count
            folder = self.store / "languages"
            self.assertTrue(packs.installed(folder, "languages"))
            with patch.object(packs, "has_pack", return_value=True):
                setup.install("languages", lambda *_: None, self.stop)
            self.assertEqual(download.call_count, count)
            (folder / "multi/tokenizer.json").unlink()
            self.assertFalse(packs.installed(folder, "languages"))

    def test_unsafe_wheel_never_escapes_stage(self):
        archive = self.store.parent.parent / "wheel.zip"
        with ZipFile(archive, "w") as z:
            z.writestr("../escape.py", b"unexpected")
        with self.assertRaises(setup.SetupError):
            setup.unpack(archive, self.store, False, lambda: None)
        self.assertFalse((self.store.parent / "escape.py").exists())
