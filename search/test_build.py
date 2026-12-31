"""Exercise the build command without downloading assets or invoking the SDK."""

import json
import os
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace
import unittest
from unittest.mock import patch

if __package__:
    from . import build, prepare_media
else:
    import build, prepare_media


class BuildTests(unittest.TestCase):
    def test_photo_install_and_setup_match(self):
        manifest = Path(__file__).with_name("pack_models.json")
        files = json.loads(manifest.read_text("utf-8"))["photos"]
        name, repo, revision, artifacts = next(m for m in prepare_media.MODELS if m[0] == "clip-vit")
        self.assertEqual(repo, "Xenova/clip-vit-base-patch32")
        self.assertEqual(
            {(f["path"], f["url"], f["sha256"]) for f in files},
            {(f"{name}/{Path(path).name}",
              f"https://huggingface.co/{repo}/resolve/{revision}/{path}?download=true", sha)
             for path, sha in artifacts},
        )

    def setUp(self):
        self.commands = []
        self.test_flags = []
        self.helper = []
        self.available = False
        self.bad_asset = None

    def invoke(self, *flags):
        def execute(*cmd, env=None):
            self.commands.append(cmd)
            if "unittest" in cmd or cmd[0] == build.APP:
                self.test_flags.append((env or os.environ).get("SHAYFIND_TEST_ASSISTANT"))
            if len(cmd) > 2 and cmd[0] == build.PYTHON and Path(cmd[2]).name in (
                "prepare_llama.py", "prepare_assistant.py"
            ):
                self.helper.append((Path(cmd[2]).name, *cmd[3:]))
                if not self.available:
                    raise subprocess.CalledProcessError(1, cmd)

        text = SimpleNamespace(
            BASE=Path("assets"),
            MODELS={key: (None, None, "ok", "ok") for key in ("mini", "multi")},
            digest=lambda p: "bad" if p.parent.name == self.bad_asset else "ok",
        )
        media = SimpleNamespace(MODELS=[("clip", None, None, [("onnx/model.onnx", "ok")])])
        with (
            patch.object(build, "run", side_effect=execute),
            patch.object(Path, "is_file", return_value=True),
            patch.dict(sys.modules, prepare_text=text, prepare_media=media),
            patch.object(sys, "path", sys.path.copy()),
            patch.object(sys, "argv", ["build.py", *flags]),
            patch.dict(os.environ, SHAYFIND_TEST_ASSISTANT="0" if "--assistant" in flags else "1"),
            patch("builtins.print"),
        ):
            build.main()

    def test_default_install_and_tests_without_helper(self):
        self.invoke("--install", "--test")
        self.assertFalse(self.helper)
        self.assertEqual(self.test_flags, ["0"] * 4)
        self.assertIn((build.PYTHON, "-I", build.HERE / "prepare_media.py"), self.commands)

    def test_offline_default_tests_without_helper(self):
        self.invoke("--test")
        self.assertFalse(self.helper)
        self.assertEqual(self.test_flags, ["0"] * 4)
        self.assertFalse(any(cmd[0] == "uv" for cmd in self.commands))

    def test_explicit_install_prepares_both_and_enables_real_tests(self):
        self.available = True
        self.invoke("--assistant", "--install", "--test")
        self.assertEqual(self.helper, [
            ("prepare_llama.py",),
            ("prepare_assistant.py",),
            ("prepare_assistant.py", "--offline"),
        ])
        self.assertEqual(self.test_flags, ["1"] * 4)

    def test_explicit_offline_test_only_verifies(self):
        self.available = True
        self.invoke("--assistant", "--test")
        self.assertEqual(self.helper, [("prepare_assistant.py", "--offline")])
        self.assertEqual(self.test_flags, ["1"] * 4)

    def test_missing_requested_helper_stops_offline_build(self):
        with self.assertRaises(subprocess.CalledProcessError):
            self.invoke("--assistant")
        self.assertEqual(self.helper, [("prepare_assistant.py", "--offline")])
        self.assertFalse(any(cmd[0] == "dotnet" for cmd in self.commands))

    def test_required_models_still_checked(self):
        for asset in ("mini", "multi", "clip"):
            self.bad_asset = asset
            with self.subTest(asset=asset), self.assertRaisesRegex(SystemExit, f"checksum on {asset}/"):
                self.invoke()
