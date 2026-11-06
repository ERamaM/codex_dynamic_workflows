"""Install fixed official Linux development tools in the user-local bin."""
import hashlib
import json
from pathlib import Path
import shutil
import tarfile
import tempfile
import urllib.request

for repo, tag, suffix, executable in [
    ("openai/codex", "rust-v0.166.0", "codex-x86_64-unknown-linux-musl.tar.gz", "codex"),
    ("EmbarkStudios/cargo-deny", "0.20.2", "x86_64-unknown-linux-musl.tar.gz", "cargo-deny"),
]:
    request = urllib.request.Request(f"https://api.github.com/repos/{repo}/releases/tags/{tag}", headers={"User-Agent": "codex-wf-development"})
    release = json.load(urllib.request.urlopen(request, timeout=30))
    asset = next(item for item in release["assets"] if item["name"].endswith(suffix))
    with tempfile.TemporaryDirectory(prefix="codex-wf-install-") as scratch:
        archive = Path(scratch)/"tool.tar.gz"
        urllib.request.urlretrieve(asset["browser_download_url"], archive)
        digest = "sha256:" + hashlib.file_digest(archive.open("rb"), "sha256").hexdigest()
        if not asset.get("digest") or digest != asset["digest"]:
            raise RuntimeError("Missing or mismatched official asset digest: " + asset["name"])
        with tarfile.open(archive) as tar:
            tar.extractall(scratch, filter="data")
        candidates = [p for p in Path(scratch).rglob("*") if p.is_file() and (p.name == executable or p.name == suffix.removesuffix(".tar.gz"))]
        if len(candidates) != 1:
            raise RuntimeError("Unexpected archive layout")
        destination = Path.home()/".local/bin"/executable
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(candidates[0], destination)
        destination.chmod(0o755)
        print(repo, tag, digest, flush=True)
