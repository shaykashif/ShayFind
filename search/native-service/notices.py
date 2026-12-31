"""Build-only notices for the native packages. No network lookups beyond Cargo."""
import json
from pathlib import Path
import re
import shutil
import subprocess

HERE = Path(__file__).resolve().parent

# Missing from the published crate tarballs. Revisions are from .cargo_vcs_info.json.
# emilk/egui af96e0373c18477b77236e2bfc89735af007b1c2 LICENSE-MIT
# njaard/libavif-rs 18304417e422120835c358cdd0721ee43e4c6d7c LICENSE
# madsmtm/objc2 4fc083f1c6d6784577e38b0ee8dbd344481e2fd2 LICENSE.txt
# madsmtm/objc2 8d214f5477365ffcbcbb7de058c86ed9a518efb7 LICENSE.md
# aom-decode e140120ebfd3f72d0f2eba0e3c5daf39adb4d16d declares BSD-2-Clause
# in Cargo.toml with no separate license file. Include the author and terms.
SUPPLEMENTS = {
    "aom-decode": ("aom-decode.txt",),
    "libaom-sys": ("libaom-sys.txt",),
    "egui": ("egui-MIT.txt",),
    "objc2": ("objc2-MIT.txt", "objc2-SDK.txt"),
    "dispatch": ("objc2-MIT.txt",),  # Same author and MIT terms, Steven Sheldon.
}


def license_files(root, name):
    folders = [root]
    if name == "libaom-sys":
        folders += [root / "vendor", *(root / "vendor/third_party").iterdir()]
    elif name == "aws-lc-sys":
        folders += [root / "aws-lc", root / "aws-lc/third_party/fiat"]
    elif name == "sqlcipher-src":
        folders.append(root / "sqlcipher")
    elif name == "epaint_default_fonts":
        for notice in ("Hack-Regular.txt", "OFL.txt", "UFL.txt", "emoji-icon-font-mit-license.txt"):
            yield root / "fonts" / notice
    for folder in folders:
        if folder.is_dir() and not folder.is_symlink():
            for file in folder.iterdir():
                if file.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "PATENTS")):
                    if file.is_file() and not file.is_symlink():
                        yield file


def collect(resources: Path, *, desktop=False):
    """Include the locked host dependencies. desktop=True adds the egui frontend."""
    output = resources / "licenses/rust"
    output.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(HERE / "NATIVE-NOTICES.txt", resources / "THIRD-PARTY-NOTICES.txt")
    shutil.copyfile(HERE / "OPTIONAL-MODELS.txt", resources / "OPTIONAL-MODELS.txt")
    shutil.copyfile(HERE / "notices/mini.txt", resources / "licenses/mini.txt")
    compiler = subprocess.check_output(["rustc", "-vV"], text=True)
    host = re.search(r"host: (.*)", compiler).group(1)
    revision = re.search(r"commit-hash: (.*)", compiler).group(1)
    sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip())
    copyright_file = sysroot / "share/doc/rust/COPYRIGHT-library.html"
    if copyright_file.is_file():
        shutil.copyfile(copyright_file, output / copyright_file.name)
    projects = [HERE, HERE / "desktop"] if desktop else [HERE]
    index = {}
    for project in projects:
        meta = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host], cwd=project))
        for item in meta["packages"]:
            if not item["source"]:
                continue
            name, version = item["name"], item["version"]
            key = f"{name}-{version}"
            if key in index:
                continue
            source = f"https://crates.io/api/v1/crates/{name}/{version}/download"
            index[key] = f"{key}   {item['license'] or 'See upstream terms'}   {source}"
            root = Path(item["manifest_path"]).parent
            for file in license_files(root, name):
                path = output / key / file.relative_to(root)
                path.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(file, path)
            extra = SUPPLEMENTS.get(name, ())
            if name.startswith("objc2-") or name in {"block2", "objc-sys"}:
                extra = ("objc2-MIT.txt",)
            for file in extra:
                (output / key).mkdir(exist_ok=True)
                shutil.copyfile(HERE / "notices" / file, output / key / file)
    (output / "components.txt").write_text(
        f"Cargo packages for {host}, including build and development dependencies.\n"
        f"Rust standard library source at https://github.com/rust-lang/rust/tree/{revision}/library\n"
        "Package, declared license and exact upstream source archive\n\n"
        + "\n".join(sorted(index.values())) + "\n", encoding="utf-8")
