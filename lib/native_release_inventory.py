"""Command adapter for the Rust release inventory provider."""
import json
from pathlib import Path
import subprocess


def release_inventory(repository, token):
    manifest = Path(__file__).resolve().parents[1] / "tools/publication-control/Cargo.toml"
    result = subprocess.run(
        ["cargo", "run", "--quiet", "--locked", "--manifest-path", str(manifest),
         "--bin", "pages-release-inventory"],
        input=json.dumps({"repository": repository, "token": token}),
        text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=480,
    )
    if result.returncode:
        raise ValueError("Native GitHub release inventory failed: " + result.stderr.strip())
    return json.loads(result.stdout)
