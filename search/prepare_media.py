"""Online setup only. Verify all pinned media assets before local use."""

import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

if __package__:
    from .prepare_text import fetch
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    from prepare_text import fetch


MODELS = [
    (
        "clip-vit",
        "Xenova/clip-vit-base-patch32",
        "6b7c523703ae26e39be4b03774966f8571c7f523",
        [
            ("tokenizer.json", "f7f3b7af117d467b58374797691a6438d3e6b9e9cef800dfd5dced7f697a90cd"),
            (
                "onnx/text_model_quantized.onnx",
                "73baab855d406190da9faa498cfedf65f15cf309f4cc7385b7b032e6d08e5c3a",
            ),
            (
                "onnx/vision_model_quantized.onnx",
                "583fd1110a514667812fee7d684952aaf82a99b959760c8d7dca7e0ab9839299",
            ),
        ],
    ),
    (
        "whisper-base",
        "Systran/faster-whisper-base",
        "ebe41f70d5b6dfa9166e2c581c45c9c0cfc57b66",
        [
            ("config.json", "56a6d8110d311f19c8f0471e562832c7527f146b567275bfca59fcf7c184da9a"),
            ("tokenizer.json", "fb7b63191e9bb045082c79fd742a3106a12c99513ab30df4a0d47fa6cb6fd0ab"),
            ("vocabulary.txt", "34ce3fe1c5041027b3f8d42912270993f986dbc4bb34cf27f951e34a1e453913"),
            ("model.bin", "d01c3014881c9c6f3133c182f3d2887eb6ca1c789a7538c5c007196857a0a6a9"),
        ],
    ),
    (
        "speaker",
        "onnx-community/wespeaker-voxceleb-resnet34-LM",
        "6a61a1833ff2583aabeba044f5c8221f00b67ceb",
        [
            ("onnx/model.onnx", "3955447b0499dc9e0a4541a895df08b03c69098eba4e56c02b5603e9f7f4fcbb"),
        ],
    ),
]


def setup():
    with ThreadPoolExecutor(3) as pool:
        jobs = [pool.submit(fetch, *assets) for assets in MODELS]
        for job in jobs:
            job.result()


if __name__ == "__main__":
    setup()
