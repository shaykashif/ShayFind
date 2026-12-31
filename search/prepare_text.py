"""Online setup only. Fetch exact, checksum-verified ONNX/tokenizer assets."""

import argparse
import time
from concurrent.futures import ThreadPoolExecutor
from hashlib import file_digest
from pathlib import Path
from shutil import copyfileobj
from urllib.request import urlopen

BASE = Path(__file__).resolve().parents[1] / "models/search"
BERT = "d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66"
MODELS = {
    "mini": (
        "Xenova/all-MiniLM-L6-v2",
        "751bff37182d3f1213fa05d7196b954e230abad9",
        "afdb6f1a0e45b715d0bb9b11772f032c399babd23bfc31fed1c170afc848bdb1",
        "da0e79933b9ed51798a3ae27893d3c5fa4a201126cef75586296df9b4d2c62a0",
    ),
    "multi": (
        "Xenova/paraphrase-multilingual-MiniLM-L12-v2",
        "2c4055b12046f11709e9df2c122e59ffbdc2f900",
        "66fc00f5f29afcaff34092e1bdd20008ca3918265a82fb9695a551e510cc4ebc",
        "b60b6b43406a48bf3638526314f3d232d97058bc93472ff2de930d43686fa441",
    ),
    "nomic": (
        "nomic-ai/nomic-embed-text-v1.5",
        "e9b6763023c676ca8431644204f50c2b100d9aab",
        "b4342336debaea79de872370664b0aaeb67dea4605513d00ee236ea871a81f27",
        BERT,
    ),
    "tiny": (
        "Xenova/ms-marco-TinyBERT-L-2-v2",
        "b76bb5e1fefd66aa36cd108622d768e86c015ff1",
        "026c2ec3257cd351696e45bbd6040bb83cf818ba89059b4344bd6350138b62ce",
        BERT,
    ),
    "rank": (
        "Xenova/ms-marco-MiniLM-L-6-v2",
        "a09144355adeed5f58c8ed011d209bf8ee5a1fec",
        "e9d8ebf845c413e981c175bfe49a3bfa9b3dcce2a3ba54875ee5df5a58639fbe",
        BERT,
    ),
}


def digest(path):
    with path.open("rb") as f:
        return file_digest(f, "sha256").hexdigest()


def setup(name):
    repo, revision, model, tokenizer = MODELS[name]
    fetch(name, repo, revision, [("tokenizer.json", tokenizer), ("onnx/model_quantized.onnx", model)])


def fetch(name, repo, revision, files):
    directory = BASE / name
    directory.mkdir(parents=True, exist_ok=True)
    for remote, sha in files:
        target = directory / Path(remote).name
        if target.exists():
            if digest(target) != sha:
                raise ValueError(f"Unexpected existing file at {target}")
            continue
        temp = target.with_suffix(".download")
        for attempt in range(3):
            try:
                url = f"https://huggingface.co/{repo}/resolve/{revision}/{remote}?download=true"
                with urlopen(url, timeout=120) as response, temp.open("wb") as out:
                    copyfileobj(response, out)
                if digest(temp) != sha:
                    raise ValueError(f"Bad checksum on download of {target}")
                temp.replace(target)
                break
            except (OSError, ValueError):
                if attempt == 2:
                    raise
                time.sleep(2**attempt)
    print("Verified", name, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("names", nargs="*", help="mini multi nomic tiny rank (default all)")
    args = parser.parse_args()
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(setup, args.names or MODELS))
