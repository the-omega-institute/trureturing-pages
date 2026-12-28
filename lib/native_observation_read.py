"""Command adapter for bounded diagnostic reads owned by Rust."""
import json
import os
from pathlib import Path
import subprocess
from urllib.error import HTTPError


def _read(payload, *args):
    manifest = Path(__file__).resolve().parents[1] / "tools/publication-control/Cargo.toml"
    try:
        result = subprocess.run(
            ["cargo", "run", "--quiet", "--locked", "--manifest-path", str(manifest),
             "--bin", "pages-observation-read", *args],
            input=json.dumps(payload, separators=(",", ":"), ensure_ascii=False),
            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180,
        )
    except subprocess.TimeoutExpired as error:
        raise ValueError("Native observation read timed out") from error
    if result.returncode:
        raise ValueError("Native observation read failed: " + result.stderr.strip())
    return json.loads(result.stdout)


def recover_served_pair(history, receipts):
    """Ask the public reader to confirm the same receipt against a fresh index."""
    response = _read({"history": history, "receipts": receipts}, "--", "--recover-served-pair")
    return response["history"], response["receipts"]


class ObservationReader:
    def __init__(self, repository):
        self.repository = repository

    def get_json(self, path):
        response = _read({"repository": self.repository, "path": path, "token": os.environ.get("GH_TOKEN", "")})
        if response["status"] == 404:
            raise HTTPError(path, 404, "Not Found", {}, None)
        if response["status"] != 200:
            raise ValueError("Unexpected native observation read status")
        return response["value"]
