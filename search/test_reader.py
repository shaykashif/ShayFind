"""Exercise the reader process boundary with temporary profiles and local pipes."""

import os
from pathlib import Path
import queue
import subprocess
import sys
from tempfile import TemporaryDirectory
import threading
import unittest
from unittest.mock import patch

import catalog
import server


class ReaderRecovery(unittest.TestCase):
    def setUp(self):
        self.home = Path(self.enterContext(TemporaryDirectory())) / "library"
        self.enterContext(patch.dict(os.environ, SHAYFIND_TEST_HOME=str(self.home)))
        self.enterContext(patch.object(server, "HOME", self.home))
        self.replies = queue.Queue()
        self.enterContext(patch.object(server, "send", self.replies.put))

    def start(self, names=False):
        self.lane = server.Lane(True) if names else server.ModelLane()
        self.addCleanup(self.stop)

    def stop(self):
        self.lane.submit(None)
        self.lane.thread.join(8)
        self.assertFalse(self.lane.thread.is_alive())

    def request(self, rid):
        self.lane.submit(dict(id=rid, op="search", query="coast"))
        reply = self.replies.get(timeout=12)
        self.assertEqual(reply["id"], rid)
        return reply

    def test_reader_exits_on_bad_profile_and_recovers(self):
        self.start()
        # A fresh connection without a schema makes the initial state read fail.
        self.assertFalse(self.request(1)["ok"])
        catalog.connect(self.home, initialize=True).close()
        self.assertTrue(self.request(2)["ok"])

    def test_names_lane_reopens_after_connection_failure(self):
        catalog.connect(self.home, initialize=True).close()
        self.start(names=True)
        with patch.object(server, "connect", side_effect=OSError("library unavailable")):
            self.assertFalse(self.request(1)["ok"])
        self.assertTrue(self.request(2)["ok"])

    def test_unresponsive_reader_is_reaped_and_replaced(self):
        catalog.connect(self.home, initialize=True).close()
        self.start()
        child = subprocess.Popen(
            [sys.executable, "-I", "-u", "-c", "import sys; sys.stdin.readline(); sys.stdin.read()"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        self.addCleanup(server.ModelLane.close_reader, child)
        with (
            patch.object(self.lane, "start_reader", return_value=child),
            patch.object(self.lane, "REQUEST_TIMEOUT", 0.25),
        ):
            self.assertFalse(self.request(1)["ok"])
        self.assertIsNotNone(child.poll())
        self.assertTrue(self.request(2)["ok"])
        ready = threading.Event()
        self.lane.latest = None
        self.lane.queue.put(ready)
        self.assertTrue(ready.wait(timeout=6))
        self.assertTrue(self.request(3)["ok"])


if __name__ == "__main__":
    unittest.main()
