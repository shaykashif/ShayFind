"""Windows-only checks. File actions are intercepted, including the shell."""

import os
import stat
import sys
import unittest
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

if __package__:
    from . import privacy as p
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import privacy as p


class PrivacyChecks(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.root = Path(stack.enter_context(TemporaryDirectory()))
        self.file = self.root / "notes.txt"
        self.file.write_text("search me", encoding="utf-8")
        self.launch = stack.enter_context(patch.object(p.subprocess, "Popen"))
        self.open = stack.enter_context(patch.object(os, "startfile"))
        self.reveal = stack.enter_context(patch.object(p, "_reveal"))

    def test_root_requires_existing_absolute_local_folder(self):
        self.assertEqual(p.safe_root(self.root), self.root.resolve())
        self.assertTrue(p.allow(self.file))
        for path in (
            self.file,
            Path(self.root.anchor),
            Path("notes.txt"),
            self.root / "missing",
            self.root / ".." / self.root.name,
            self.root.parent,
            Path(os.environ["LOCALAPPDATA"]),
        ):
            with self.subTest(path=path), self.assertRaises(ValueError):
                p.safe_root(path)

    def test_remote_and_non_file_names_are_rejected_before_probing_them(self):
        with patch.object(p, "_attributes", side_effect=AssertionError("unexpected file lookup")):
            for path in (
                r"\\server\share\plan.txt",
                r"\\?\C:\plan.txt",
                r"\\.\pipe\search",
                "C:relative.txt",
                "file:///shell",
            ):
                with self.subTest(path=path):
                    self.assertFalse(p.allow(Path(path)))
            with patch.object(p, "_drive_type", return_value=4):
                self.assertFalse(p.allow(self.file))
            with patch.object(p, "_device", return_value=0):
                self.assertFalse(p.allow(self.file))

    def test_invalid_parts_and_alternate_data_streams(self):
        for name in (
            "con.txt",
            "LPT1",
            "NUL",
            "notes.txt.",
            "notes.txt ",
            "notes.txt:secret",
            'notes".md',
            "notes\0.txt",
            "a\u202etxt.exe",
        ):
            with self.subTest(name=name):
                self.assertFalse(p.allow(self.root / name))

    def test_protected_folder_and_file_names(self):
        for name in (
            "node_modules",
            ".git",
            ".ssh",
            ".aws",
            ".search-env",
            "venv",
            "target",
            "bin",
            "obj",
            "Program Files",
            "Windows",
        ):
            folder = self.root / name
            folder.mkdir()
            file = folder / "notes.md"
            file.touch()
            with self.subTest(folder=name):
                self.assertFalse(p.allow(file))
                with self.assertRaises(ValueError):
                    p.safe_root(folder)
        for name in (
            "id_ed25519",
            "server.PEM",
            "secret.json",
            "client_secret_123.json",
            "api-key.txt",
            "passwords.csv",
            "credentials.ini",
            ".env.local",
            "database.kdbx",
            "accessToken.txt",
            "key.dpapi",
            "ssh.ppk",
        ):
            file = self.root / name
            file.touch()
            with self.subTest(file=name):
                self.assertFalse(p.allow(file))

    def test_no_lookup_below_an_unsafe_parent(self):
        attributes = p._attributes
        for flag in (
            stat.FILE_ATTRIBUTE_OFFLINE,
            stat.FILE_ATTRIBUTE_REPARSE_POINT,
            stat.FILE_ATTRIBUTE_SYSTEM,
            0x40000,
            0x400000,
        ):

            def mark_parent(path):
                self.assertNotEqual(Path(path), self.file)
                return attributes(path) | (flag if Path(path) == self.root else 0)

            with self.subTest(flag=flag), patch.object(p, "_attributes", mark_parent):
                self.assertFalse(p.allow(self.file))
                with self.assertRaises(ValueError):
                    p.open_file(self.file)

    def test_recheck_before_every_open(self):
        self.assertTrue(p.allow(self.file))
        self.file.unlink()
        with self.assertRaises(ValueError):
            p.open_file(self.file)
        self.launch.assert_not_called()
        self.open.assert_not_called()

    def test_code_and_markup_open_as_plain_text_without_a_shell(self):
        for ext in (".py", ".js", ".cmd", ".html", ".svg", ".ps1", ".txt"):
            path = self.root / ("a & b , 123" + ext)
            path.touch()
            p.open_file(path)
            (command,) = self.launch.call_args.args
            self.assertEqual(Path(command[0]).name.lower(), "notepad.exe")
            self.assertTrue(Path(command[0]).is_absolute())
            self.assertEqual(command[1:], [str(path.resolve())])
            self.assertFalse(self.launch.call_args.kwargs.get("shell", False))
        self.open.assert_not_called()

    def test_executables_shortcuts_and_unrecognized_types_never_run(self):
        for name in (
            "report.pdf.exe",
            "docs.lnk",
            "offer.url",
            "app.msi",
            "more.website",
            "plainfile",
            "unknown.dat",
        ):
            path = self.root / name
            path.touch()
            with self.subTest(name=name), self.assertRaises(ValueError):
                p.open_file(path)
        self.launch.assert_not_called()
        self.open.assert_not_called()
        p.open_file(path, reveal=True)
        self.reveal.assert_called_once_with(path.resolve())

    def test_media_seek_and_local_viewer_fallback(self):
        path = self.root / "recording.mp4"
        path.touch()
        player = Path("C:/Program Files/VideoLAN/VLC/vlc.exe")
        with patch.object(p, "_vlc", return_value=player):
            p.open_file(path, start=32.125)
            (command,) = self.launch.call_args.args
            self.assertEqual(command[0], str(player))
            self.assertIn("--start-time=32.125", command)
            self.assertEqual(command[-1], str(path.resolve()))
            for start in (-1, float("inf"), float("nan")):
                with self.assertRaises(ValueError):
                    p.open_file(path, start=start)
            self.launch.assert_called_once()
        with patch.object(p, "_vlc", return_value=None):
            p.open_file(path, start=32.125)
            self.open.assert_called_once_with(str(path.resolve()), "open")

    def test_dpapi_binary_roundtrip_and_invalid_input(self):
        for plaintext in (b"", bytes(range(256)), os.urandom(32)):
            protected = p.protect(plaintext)
            self.assertNotEqual(plaintext, protected)
            self.assertEqual(p.unprotect(protected), plaintext)
        with self.assertRaises(OSError):
            p.unprotect(b"not an encrypted key")


if __name__ == "__main__":
    unittest.main()
