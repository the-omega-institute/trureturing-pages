"""Command adapter for the Rust release inventory provider."""
import json
from pathlib import Path
import subprocess


def _read(payload, *args):
    manifest = Path(__file__).resolve().parents[1] / "tools/publication-control/Cargo.toml"
    result = subprocess.run(
        ["cargo", "run", "--quiet", "--locked", "--manifest-path", str(manifest),
         "--bin", "pages-release-inventory", "--", *args],
        input=json.dumps(payload, separators=(",", ":")),
        text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=480,
    )
    if result.returncode:
        raise ValueError("Native GitHub release inventory failed: " + result.stderr.strip())
    return json.loads(result.stdout)


def release_inventory(repository, token):
    return _read({"repository": repository, "token": token})


def tip_exclusions(tip, facts):
    rows = [[older, newer, result] for (older, newer), result in facts.items()]
    return frozenset(map(tuple, _read(rows, "tip-exclusions", tip)))
