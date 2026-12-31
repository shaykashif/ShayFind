"""Export reviewed ShayFind sources only, independently of the enclosing Git checkout."""
import argparse
import hashlib
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[2]
SEARCH = """
assistant_local.py build.py catalog.py check_downloads.py check_package.py check_port.py
engine.py file_rank.json file_rank.py ingest.py install_packs.py media.py media_requirements.in
pack_models.json pack_sources.py pack_wheels.json package_posix.py package_windows.py packs.py
portable.py posix_deps.py posix_wheels.json prepare_assistant.py prepare_media.py prepare_text.py
privacy.py README.md relevance.py requirements-linux-x86_64.txt requirements-macos-arm64.txt
requirements.txt routing.py semantic.py server.py ShayFind.command test_assistant.py test_build.py
test_installer.py test_media.py test_pack_index.py test_privacy.py test_reader.py test_routing.py
test_search.py unix_local.py eval/test_relevance.py
""".split()
DESKTOP = """
Brand.png DesktopFrost.cs FilenamePreview.cs FrameworkSupport.cs Glass.xaml MainWindow.xaml
MainWindow.xaml.cs ModelsPanel.cs net48.manifest PackManager.cs PerformanceTest.cs Program.cs
RuntimeTerms.xaml RuntimeTerms.xaml.cs SearchClient.cs SelfTest.cs ShayFind.csproj ShayFind.ico
Theme.xaml TrayHost.cs WindowEffects.cs
""".split()
RELEASE = """
check_first_run.ps1 check_runtime.py collect.py inventory.json notices.py OPTIONAL-MODELS.txt
PORTABLE.txt PROJECT.md prepare_sandbox.ps1 smoke_guest.ps1 source.py tokenizer_notices.py WINDOWS-RUNTIME.txt
""".split()


def export(output, preview=False):
    import json
    inventory = json.loads((ROOT / "search/release/inventory.json").read_bytes())
    files = ["tools/prepare_llama.py"]
    if not preview:
        files.append("LICENSE")
    files.extend("search/" + item for item in SEARCH)
    files.extend("search/desktop/" + item for item in DESKTOP)
    files.extend("search/release/" + item for item in RELEASE)
    for name in inventory["texts"]:
        if Path(name).name != name or not name.endswith(".txt"):
            raise ValueError("Invalid notice filename")
        files.append("search/release/texts/" + name)
    content = {}
    if preview:
        content["LICENSE"] = b"REVIEW ONLY. This source preview has no distribution license yet. Do not publish.\n"
    for name in files:
        path = ROOT / name
        if path.resolve() != path or not path.is_file() or path.is_symlink():
            raise ValueError(f"Expected a local source file at {name}")
        data = path.read_bytes()
        if path.suffix not in (".ico", ".png"):
            data = data.replace(b"\r\n", b"\n")
            text = data.decode("utf-8")
            if any(fragment in text for fragment in (str(Path.home()), Path.home().as_posix(),
                                                     "-----BEGIN " + "PRIVATE KEY-----")):
                raise ValueError(f"Private information in {name}")
        if name == "search/README.md":
            data = data.replace(b"[measured results and gaps](eval/RESULTS.md)", b"the benchmark results in the development checkout")
            data = data.replace(b"[distribution review](release/REVIEW.md)", b"distribution review in the development checkout")
        content[name] = data
    content["README.md"] = content["search/release/PROJECT.md"]
    content[".gitignore"] = b"/runs/\n/models/\n/runtime/\n/.search-env/\n__pycache__/\nbin/\nobj/\n*.db*\n.env*\n*.p12\n*.pfx\n*.key\n*.p8\n"
    output.parent.mkdir(parents=True, exist_ok=True)
    with ZipFile(output, "x") as archive:
        for name, data in sorted(content.items()):
            entry = ZipInfo("ShayFind/" + name)
            entry.create_system = 3
            entry.external_attr = (0o100755 if name.endswith(".command") else 0o100644) << 16
            archive.writestr(entry, data, compress_type=ZIP_DEFLATED)
    digest = hashlib.sha256(output.read_bytes()).hexdigest()
    output.with_suffix(".zip.sha256").write_text(f"{digest}  {output.name}\n", "ascii", newline="\n")
    print(f"{len(content)} files, {output.stat().st_size} bytes, SHA-256 {digest}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--preview", action="store_true", help="Local review only, without a license grant")
    args = parser.parse_args()
    export(args.output, args.preview)
