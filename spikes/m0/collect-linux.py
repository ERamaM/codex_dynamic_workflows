"""Copy only Linux source evidence back to the shared review checkout."""
import io
import json
from pathlib import Path
import subprocess
import tarfile

archive = subprocess.run(["wsl.exe", "-d", "Ubuntu", "-e", "bash", "-lc", "cd ~/code/dynamic_workflow && tar -cf - crates/wf-codex/tests/fixtures/linux spikes/m0/private/capture-summary.json"], capture_output=True, check=True).stdout
with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
    for entry in tar.getmembers():
        if entry.isfile() and entry.name.startswith("crates/wf-codex/tests/fixtures/linux/"):
            if ".." in Path(entry.name).parts:
                raise ValueError("Invalid source evidence path")
            destination = Path(entry.name)
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(tar.extractfile(entry).read())
        elif entry.name == "spikes/m0/private/capture-summary.json":
            data = json.load(tar.extractfile(entry))
            Path("spikes/m0/linux-evidence.json").write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
