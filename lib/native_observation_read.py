"""Command adapter for bounded diagnostic reads owned by Rust."""
import json
import os
from pathlib import Path
import subprocess
from urllib.error import HTTPError


class ObservationReader:
    def __init__(self, repository):
        self.repository = repository

    def get_json(self, path):
        manifest = Path(__file__).resolve().parents[1] / "tools/publication-control/Cargo.toml"
        result = subprocess.run(
            ["cargo", "run", "--quiet", "--locked", "--manifest-path", str(manifest),
             "--bin", "pages-observation-read"],
            input=json.dumps({"repository": self.repository, "path": path,
                              "token": os.environ.get("GH_TOKEN", "")}),
            text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=180,
        )
        if result.returncode:
            raise ValueError("Native observation read failed: " + result.stderr.strip())
        response = json.loads(result.stdout)
        if response["status"] == 404:
            raise HTTPError(path, 404, "Not Found", {}, None)
        if response["status"] != 200:
            raise ValueError("Unexpected native observation read status")
        return response["value"]
