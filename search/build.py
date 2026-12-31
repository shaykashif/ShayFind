"""Build or check ShayFind locally. Only --install may provision missing dependencies."""

import argparse
import os
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
PYTHON = ROOT / ".search-env/Scripts/python.exe"
PROJECT = HERE / "desktop/ShayFind.csproj"
APP = PROJECT.parent / "bin/Release/net10.0-windows/ShayFind.exe"


def run(*cmd, env=None):
    subprocess.run(cmd, cwd=ROOT, check=True, env=env)


def initialize(all_models, *, assistant=False):
    if not PYTHON.is_file():
        run("uv", "venv", "--python", "3.12", PYTHON.parents[1])
    run("uv", "pip", "install", "--python", PYTHON, "-r", HERE / "requirements.txt")
    run(PYTHON, "-I", HERE / "prepare_text.py", *([] if all_models else ["mini", "multi"]))
    run(PYTHON, "-I", HERE / "prepare_media.py")
    if assistant:
        run(PYTHON, "-I", ROOT / "tools/prepare_llama.py")
        run(PYTHON, "-I", HERE / "prepare_assistant.py")
    run("dotnet", "restore", PROJECT)


def verify(*, assistant=False):
    sys.path.insert(0, str(HERE))
    import prepare_media
    import prepare_text

    # The fitted correction ships as a local asset. Validate it in the app environment.
    run(PYTHON, "-I", "-c", "import sys; sys.path.insert(0,sys.argv[1]); import file_rank; file_rank.model()", HERE)

    for name in ("mini", "multi"):
        _, _, model, tok = prepare_text.MODELS[name]
        for file, sha in (("model_quantized.onnx", model), ("tokenizer.json", tok)):
            if prepare_text.digest(prepare_text.BASE / name / file) != sha:
                sys.exit(f"Unexpected checksum on {name}/{file}.")
    for name, _, _, files in prepare_media.MODELS:
        for file, sha in files:
            if prepare_text.digest(prepare_text.BASE / name / Path(file).name) != sha:
                sys.exit(f"Unexpected checksum on {name}/{file}.")
    if assistant:
        run(PYTHON, "-I", HERE / "prepare_assistant.py", "--offline")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--install", action="store_true", help="Online provisioning for a new checkout")
    parser.add_argument(
        "--assistant", action="store_true",
        help="Include the optional Qwen and llama.cpp helper. Use with --install to download it.",
    )
    parser.add_argument(
        "--comparison", action="store_true", help="Also install optional research checkpoints"
    )
    parser.add_argument(
        "--test", action="store_true", help="Test with the real models and disposable libraries"
    )
    args = parser.parse_args()
    os.environ["DOTNET_CLI_TELEMETRY_OPTOUT"] = "1"
    os.environ["DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE"] = "true"
    if args.install:
        initialize(args.comparison, assistant=args.assistant)
    if not PYTHON.is_file():
        sys.exit("Run python -I search/build.py --install first.")
    verify(assistant=args.assistant)
    run("dotnet", "build", PROJECT, "-c", "Release", "--no-restore")
    if args.test:
        # Never let an inherited test flag make optional assets mandatory.
        env = {**os.environ, "SHAYFIND_TEST_ASSISTANT": "1" if args.assistant else "0"}
        for suite in (HERE, HERE / "eval"):
            run(PYTHON, "-I", "-m", "unittest", "discover", "-s", suite, "-v", env=env)
        for mode in ("--self-test", "--test-service"):
            run(APP, mode, env=env)
            print(mode, "passed")
    print(f"Ready to open {APP}")


if __name__ == "__main__":
    main()
