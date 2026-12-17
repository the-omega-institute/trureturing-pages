"""Truth-release acquisition, verification, projection, and deploy-state helpers."""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import tarfile
from collections import Counter
from pathlib import Path, PurePosixPath
from typing import Any


ROOT = Path(__file__).resolve().parents[1]
KERNEL_AXIOMS = frozenset({"propext", "Classical.choice", "Quot.sound"})
TOPOLOGY_VERSION = "0.2.0-alpha.1"
TOPOLOGY_PRODUCER_COMMIT = "dbd407d52806b4a87bb3c129f810a10d438a2b53"
ALGORITHM_PROFILE = ROOT / "config" / "algorithm-profile.v1.json"
ARTIFACT_PROFILES = {
    "pages-report-projection.v1": {
        "source_snapshot": "source-snapshot.v1.json",
        "truth_graph": "truth-graph.v1.json",
        "raw_lean_report": "raw-lean-report.json",
        "truth_export": "truth-export.v1.json",
        "report_provenance": "report-provenance.v1.json",
    },
    "truth-release": {
        "source_snapshot": "source-snapshot.v1.json",
        "truth_graph": "truth-graph.v1.json",
        "raw_lean_report": "raw-lean-report.json",
        "truth_export": "truth-export.v1.json",
        "blueprint_index": "blueprint-index.v1.json",
    },
    "truth-release.v1": {
        "source_snapshot": "source-snapshot.v1.json",
        "truth_graph": "truth-graph.v1.json",
        "raw_lean_report": "raw-lean-report.json",
        "truth_export": "truth-export.v1.json",
        "blueprint_index": "blueprint-index.v1.json",
        "frozen_ledger_head": "frozen-ledger-head.json",
        "residual_frontier": "echo-residual-summary.md",
    },
    "truth-release.v2": {
        "source_snapshot": "source-snapshot.v1.json",
        "truth_graph": "truth-graph.v1.json",
        "raw_lean_report": "raw-lean-report.json",
        "truth_export": "truth-export.v1.json",
        "blueprint_index": "blueprint-index.v1.json",
        "frozen_ledger_head": "frozen-ledger-head.json",
    },
}
# The published scheduled writer uses the same state-table files and snapshot
# dialect. Accept its explicit producer marker with the complete existing checks.
ARTIFACT_PROFILES["truth-release-scheduled"] = dict(ARTIFACT_PROFILES["truth-release"])
SNAPSHOT_SCHEMAS = {
    "pages-report-projection.v1": "pages-source-snapshot.v1",
    "truth-release": "source-snapshot",
    "truth-release-scheduled": "source-snapshot",
    "truth-release.v1": "source-snapshot.v1",
    "truth-release.v2": "source-snapshot.v2",
}
ADMIN_NAMES = {
    "SHA256SUMS",
    "release-manifest.v1.json",
    "truth-release-publication.v1.json",
}
MAX_ARCHIVE_BYTES = 512 * 1024 * 1024
# Only the two declaration inventories have larger per-file budgets. All
# members still share the expanded bundle limit.
MAX_RAW_REPORT_BYTES = 3 * 1024 * 1024 * 1024
MAX_TRUTH_EXPORT_BYTES = 1024 * 1024 * 1024
MAX_BUNDLE_BYTES = MAX_RAW_REPORT_BYTES + 1024 * 1024 * 1024
MAX_FILE_BYTES = 512 * 1024 * 1024
MAX_BUNDLE_FILES = 16
MAX_GRAPH_NODES = 100_000
MAX_GRAPH_EDGES = 500_000
MAX_BLUEPRINT_NODES = 100_000
MAX_BLUEPRINT_EDGES = 500_000
MAX_ANCHORS = 500_000
_DIGEST = re.compile(r"sha256:[0-9a-f]{64}\Z")
_HEX40 = re.compile(r"[0-9a-f]{40}\Z")
_SAFE_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,127}\Z")
_STATES = {"closed", "open", "tail", "semantic"}
_STATUS = {state: state.title() for state in _STATES}


class ReleaseContractError(ValueError):
    pass


def _reject_duplicate(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    value: dict[str, Any] = {}
    for key, child in pairs:
        if key in value:
            raise ReleaseContractError(f"duplicate JSON property: {key}")
        value[key] = child
    return value


def _reject_float(value: str) -> None:
    raise ReleaseContractError(f"floating-point values are forbidden: {value}")


def _read_json(path: Path) -> dict[str, Any]:
    try:
        value = json.loads(
            path.read_text(encoding="utf-8"),
            object_pairs_hook=_reject_duplicate,
            parse_float=_reject_float,
            parse_constant=_reject_float,
        )
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        raise ReleaseContractError(f"cannot read {path.name}: {exc}") from exc
    if not isinstance(value, dict):
        raise ReleaseContractError(f"{path.name} must contain a JSON object")
    return value


def _read_deployment_json(path: Path) -> dict[str, Any]:
    """Read Pages-owned JSON, where measured seconds may legitimately be decimal."""
    try:
        value = json.loads(
            path.read_text(encoding="utf-8"),
            object_pairs_hook=_reject_duplicate,
            parse_constant=_reject_float,
        )
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        raise ReleaseContractError(f"cannot read {path.name}: {exc}") from exc
    if not isinstance(value, dict):
        raise ReleaseContractError(f"{path.name} must contain a JSON object")
    return value


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return f"sha256:{digest.hexdigest()}"


def _require_keys(value: dict[str, Any], expected: set[str], label: str) -> None:
    if set(value) != expected:
        missing = sorted(expected - set(value))
        extra = sorted(set(value) - expected)
        raise ReleaseContractError(f"{label} field set mismatch (missing={missing}, extra={extra})")


def _require_digest(value: Any, label: str) -> str:
    if not isinstance(value, str) or _DIGEST.fullmatch(value) is None:
        raise ReleaseContractError(f"{label} must be a lowercase sha256 digest")
    return value


def _require_oid(value: Any, label: str) -> str:
    if not isinstance(value, str) or _HEX40.fullmatch(value) is None:
        raise ReleaseContractError(f"{label} must be a lowercase 40-character Git object id")
    return value


def _require_safe_name(value: Any, label: str) -> str:
    if not isinstance(value, str) or _SAFE_NAME.fullmatch(value) is None:
        raise ReleaseContractError(f"{label} is not a safe bundle-root filename")
    return value


def _file_size_limit(name: str) -> int:
    if name == "raw-lean-report.json":
        return MAX_RAW_REPORT_BYTES
    if name == "truth-export.v1.json":
        return MAX_TRUTH_EXPORT_BYTES
    return MAX_FILE_BYTES


def extract_archive(archive: str | Path, output_directory: str | Path) -> None:
    """Extract only bounded, regular root files from an untrusted release tarball."""
    source = Path(archive)
    destination = Path(output_directory)
    if source.stat().st_size > MAX_ARCHIVE_BYTES:
        raise ReleaseContractError("truth-release archive exceeds the compressed-size limit")
    if destination.exists():
        raise ReleaseContractError("archive destination already exists")
    destination.mkdir(parents=True)

    total = 0
    with tarfile.open(source, mode="r:gz") as bundle:
        members = bundle.getmembers()
        if not members or len(members) > MAX_BUNDLE_FILES + 1:
            raise ReleaseContractError("truth-release archive file count is outside bounds")
        files: list[tuple[tarfile.TarInfo, str]] = []
        for member in members:
            normalized = member.name.removeprefix("./")
            if normalized in ("", ".") and member.isdir():
                continue
            path = PurePosixPath(normalized)
            if len(path.parts) != 1 or path.is_absolute() or ".." in path.parts:
                raise ReleaseContractError(f"archive member escapes the bundle root: {member.name}")
            name = _require_safe_name(path.name, "archive member")
            if not member.isfile() or member.islnk() or member.issym():
                raise ReleaseContractError(f"archive member is not a regular file: {member.name}")
            if member.size < 0 or member.size > _file_size_limit(name):
                raise ReleaseContractError(f"archive member exceeds the per-file limit: {member.name}")
            total += member.size
            if total > MAX_BUNDLE_BYTES:
                raise ReleaseContractError("truth-release archive exceeds the expanded-size limit")
            files.append((member, name))

        if len({name for _, name in files}) != len(files):
            raise ReleaseContractError("truth-release archive contains duplicate filenames")
        for member, name in files:
            reader = bundle.extractfile(member)
            if reader is None:
                raise ReleaseContractError(f"cannot read archive member: {member.name}")
            target = destination / name
            with reader, target.open("xb") as writer:
                shutil.copyfileobj(reader, writer, length=1024 * 1024)


def _verify_root_files(bundle: Path) -> None:
    if not bundle.is_dir() or bundle.is_symlink():
        raise ReleaseContractError("bundle root must be a real directory")
    entries = list(bundle.iterdir())
    if len(entries) > MAX_BUNDLE_FILES:
        raise ReleaseContractError("bundle contains too many root entries")
    total = 0
    for entry in entries:
        _require_safe_name(entry.name, "bundle entry")
        if entry.is_symlink() or not entry.is_file():
            raise ReleaseContractError(f"bundle entry is not a regular file: {entry.name}")
        size = entry.stat().st_size
        if size > _file_size_limit(entry.name):
            raise ReleaseContractError(f"bundle entry exceeds the per-file limit: {entry.name}")
        total += size
    if total > MAX_BUNDLE_BYTES:
        raise ReleaseContractError("bundle exceeds the expanded-size limit")


def _read_sums(path: Path) -> dict[str, str]:
    try:
        raw = path.read_bytes()
        text = raw.decode("ascii")
    except (OSError, UnicodeError) as exc:
        raise ReleaseContractError(f"cannot read canonical SHA256SUMS: {exc}") from exc
    if not raw or not raw.endswith(b"\n") or b"\r" in raw:
        raise ReleaseContractError("SHA256SUMS must be non-empty canonical LF text")
    result: dict[str, str] = {}
    previous = ""
    for line in text.splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9][A-Za-z0-9._-]{0,127})", line)
        if match is None:
            raise ReleaseContractError("SHA256SUMS contains a malformed line")
        digest, name = match.groups()
        if name <= previous or name in result:
            raise ReleaseContractError("SHA256SUMS filenames must be unique and sorted")
        result[name] = f"sha256:{digest}"
        previous = name
    return result


def _bounded_graph(graph: dict[str, Any]) -> None:
    if graph.get("schema") != "stratalint.truth-graph.v1":
        raise ReleaseContractError("truth graph schema is not stratalint.truth-graph.v1")
    truth = graph.get("truth")
    if not isinstance(truth, dict):
        raise ReleaseContractError("truth graph has no truth object")
    nodes = truth.get("nodes")
    edges = truth.get("edges")
    if not isinstance(nodes, list) or len(nodes) > MAX_GRAPH_NODES:
        raise ReleaseContractError("truth graph node count is outside bounds")
    if not isinstance(edges, list) or len(edges) > MAX_GRAPH_EDGES:
        raise ReleaseContractError("truth graph edge count is outside bounds")
    documents = graph.get("documents", {})
    joins = graph.get("joins", {})
    if not isinstance(documents, dict) or not isinstance(joins, dict):
        raise ReleaseContractError("truth graph documents and joins must be objects")
    document_nodes = documents.get("document_nodes", [])
    document_edges = documents.get("document_edges", {})
    anchors = joins.get("truth_anchors", [])
    if not isinstance(document_nodes, list) or len(document_nodes) > MAX_BLUEPRINT_NODES:
        raise ReleaseContractError("blueprint node count is outside bounds")
    if not isinstance(document_edges, dict):
        raise ReleaseContractError("blueprint edges must be grouped in an object")
    if sum(len(value) for value in document_edges.values() if isinstance(value, list)) > MAX_BLUEPRINT_EDGES:
        raise ReleaseContractError("blueprint edge count exceeds its bound")
    if not isinstance(anchors, list) or len(anchors) > MAX_ANCHORS:
        raise ReleaseContractError("blueprint anchor count is outside bounds")


_STRICT_OMEGA_FIELDS = {"declaration_name_key", "kind", "statement_type_address",
                        "official_statement_type_address", "libraries", "axioms"}


def _measurement_array(values):
    return (isinstance(values, list)
            and all(isinstance(value, str) and value.strip() and not any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in value)
                    for value in values)
            and values == sorted(set(values), key=lambda value: value.encode("utf-16-be")))


def validate_strict_omega(declaration, freeze_status, official_type_address=None):
    """Validate a paired declaration and, when supplied, its official report type address."""
    if "strict_omega" not in declaration:
        return None
    strict = declaration["strict_omega"]
    if (freeze_status != "frozen" or not isinstance(strict, dict) or set(strict) != _STRICT_OMEGA_FIELDS
            or not isinstance(strict["declaration_name_key"], str) or not strict["declaration_name_key"]
            or any(strict[key] != declaration.get(key) for key in ("declaration_name_key", "kind"))
            or strict["kind"] not in ("axiom", "constructor", "def", "inductive", "opaque", "quotient", "recursor", "theorem")
            or any(not isinstance(strict[key], str) or not _DIGEST.fullmatch(strict[key])
                   for key in ("statement_type_address", "official_statement_type_address"))
            or any(not _measurement_array(row.get(key)) for row in (declaration, strict) for key in ("libraries", "axioms"))
            or not set(strict["axioms"]) <= KERNEL_AXIOMS
            or (official_type_address is not None and strict["official_statement_type_address"] != official_type_address)):
        raise ReleaseContractError("Invalid or crossed strict Omega declaration measurement")
    return strict


def _verify_strict_omega_pairs(export, graph, source_commit, source_tree):
    export_pairs = {}
    for node in export.get("nodes", []):
        for declaration in node.get("declarations", []):
            strict = validate_strict_omega(declaration, node.get("freeze_status"))
            if strict is None:
                continue
            key = (node["repo_path"], declaration["declaration_name_key"], declaration["kind"], declaration["statement_id"])
            if key in export_pairs:
                raise ReleaseContractError("Duplicate strict Omega export declaration")
            export_pairs[key] = declaration
    graph_pairs = {}
    for node in graph["truth"]["nodes"]:
        if "strict_omega_declarations" not in node:
            continue
        pairs = node["strict_omega_declarations"]
        if node.get("state") != "closed" or not isinstance(pairs, list) or not pairs:
            raise ReleaseContractError("Invalid strict Omega graph declaration list")
        for declaration in pairs:
            if validate_strict_omega(declaration, "frozen") is None:
                raise ReleaseContractError("Missing strict Omega graph measurement")
            key = (node["repo_path"], declaration["declaration_name_key"], declaration["kind"], declaration["statement_id"])
            if key in graph_pairs:
                raise ReleaseContractError("Duplicate strict Omega graph declaration")
            graph_pairs[key] = declaration
    if export_pairs != graph_pairs:
        raise ReleaseContractError("Strict Omega measurements disagree between truth export and graph")
    if export_pairs and (export.get("source_commit") != source_commit or export.get("source_tree") != source_tree
                         or export.get("dialect") != "stratalint.truth-export.v2" or export.get("schema_version") != 2):
        raise ReleaseContractError("Strict Omega measurements disagree with verified publication identity")


def verify_bundle(bundle_directory: str | Path, expected_digest: str | None = None) -> dict[str, Any]:
    bundle = Path(bundle_directory)
    _verify_root_files(bundle)
    manifest = _read_json(bundle / "release-manifest.v1.json")
    _require_keys(
        manifest,
        {"schema", "source", "trust", "producer", "artifacts", "sha256sums_digest", "produced_at"},
        "manifest",
    )
    schema = manifest["schema"]
    if not isinstance(schema, str) or schema not in ARTIFACT_PROFILES:
        raise ReleaseContractError("manifest has an unsupported truth-release schema")
    artifact_profile = ARTIFACT_PROFILES[schema]
    artifact_names = set(artifact_profile.values())
    if {entry.name for entry in bundle.iterdir()} != artifact_names | ADMIN_NAMES:
        raise ReleaseContractError(f"bundle does not contain the exact {schema} release file set")

    publication = _read_json(bundle / "truth-release-publication.v1.json")
    _require_keys(
        publication,
        {"schema", "release_digest", "bundle_ref", "source_commit", "source_tree", "producer_commit"},
        "publication",
    )
    publication_schema = ("pages-source-publication.v1" if schema == "pages-report-projection.v1"
                          else "truth-release-publication.v1")
    if publication["schema"] != publication_schema:
        raise ReleaseContractError("publication schema disagrees with the release manifest")
    release_digest = _require_digest(publication["release_digest"], "publication.release_digest")
    if publication["bundle_ref"] != release_digest:
        raise ReleaseContractError("publication bundle_ref is not bound to release_digest")
    source_commit = _require_oid(publication["source_commit"], "publication.source_commit")
    source_tree = _require_oid(publication["source_tree"], "publication.source_tree")
    producer_commit = _require_oid(publication["producer_commit"], "publication.producer_commit")
    if expected_digest not in (None, "", "mock"):
        _require_digest(expected_digest, "expected release digest")
        if expected_digest != release_digest:
            raise ReleaseContractError("publication does not match the requested release digest")

    sums_path = bundle / "SHA256SUMS"
    sums = _read_sums(sums_path)
    if set(sums) != artifact_names:
        raise ReleaseContractError(f"SHA256SUMS does not bind exactly the {schema} release artifacts")
    actual_release_digest = _sha256(sums_path)
    if actual_release_digest != release_digest:
        raise ReleaseContractError("SHA256SUMS bytes do not hash to publication.release_digest")

    if manifest["sha256sums_digest"] != release_digest:
        raise ReleaseContractError("manifest is not bound to the computed release digest")
    source = manifest["source"]
    producer = manifest["producer"]
    artifacts = manifest["artifacts"]
    if not isinstance(source, dict) or not isinstance(producer, dict) or not isinstance(artifacts, dict):
        raise ReleaseContractError("manifest source, producer, and artifacts must be objects")
    if source.get("source_commit") != source_commit or source.get("source_tree") != source_tree:
        raise ReleaseContractError("publication source identity disagrees with the manifest")
    if producer.get("package_commit") != producer_commit or producer.get("read_only") is not True:
        raise ReleaseContractError("publication producer identity disagrees with the manifest")
    if set(artifacts) != set(artifact_profile):
        raise ReleaseContractError(f"manifest does not name exactly the {schema} artifact roles")

    named: set[str] = set()
    for role, expected_name in artifact_profile.items():
        artifact = artifacts[role]
        if not isinstance(artifact, dict) or set(artifact) != {"file", "sha256"}:
            raise ReleaseContractError(f"manifest artifact {role} has the wrong shape")
        name = _require_safe_name(artifact["file"], f"manifest.artifacts.{role}.file")
        expected_hash = _require_digest(artifact["sha256"], f"manifest.artifacts.{role}.sha256")
        if name in named or name != expected_name or sums.get(name) != expected_hash:
            raise ReleaseContractError(f"manifest artifact binding is invalid for {role}")
        if _sha256(bundle / name) != expected_hash:
            raise ReleaseContractError(f"artifact bytes do not match their digest: {name}")
        named.add(name)

    snapshot = _read_json(bundle / artifacts["source_snapshot"]["file"])
    if snapshot.get("schema") != SNAPSHOT_SCHEMAS[schema]:
        raise ReleaseContractError("source snapshot schema disagrees with the release manifest")
    if schema == "pages-report-projection.v1":
        _verify_report_projection(bundle, snapshot, manifest, source_commit, source_tree, producer_commit)
    if schema in ("truth-release", "truth-release-scheduled"):
        # The state-table dialect removes event-ledger fields, while keeping
        # transport filenames and the remaining source/hash bindings stable.
        _require_keys(snapshot, {
            "schema", "source_repo", "source_commit", "source_tree", "lean_toolchain",
            "mathlib_rev", "producer_package_commit", "truth_graph_sha256",
            "raw_lean_report_sha256", "dag_md_sha256", "declarations_sha256",
        }, "source snapshot")
        if snapshot["source_repo"] != source.get("source_repo"):
            raise ReleaseContractError("source snapshot disagrees with manifest source repository")
        if snapshot["producer_package_commit"] != producer_commit:
            raise ReleaseContractError("source snapshot disagrees with publication producer identity")
        _require_oid(snapshot["mathlib_rev"], "snapshot.mathlib_rev")
        _require_digest(snapshot["dag_md_sha256"], "snapshot.dag_md_sha256")
        for field, role in (("raw_lean_report_sha256", "raw_lean_report"),
                            ("declarations_sha256", "truth_export")):
            if snapshot[field] != artifacts[role]["sha256"]:
                raise ReleaseContractError(f"source snapshot is not bound to the {role} bytes")
    if snapshot.get("source_commit") != source_commit or snapshot.get("source_tree") != source_tree:
        raise ReleaseContractError("source snapshot disagrees with publication source identity")
    graph_path = bundle / artifacts["truth_graph"]["file"]
    if snapshot.get("truth_graph_sha256") != _sha256(graph_path):
        raise ReleaseContractError("source snapshot is not bound to the truth graph bytes")
    graph = _read_json(graph_path)
    _bounded_graph(graph)
    _verify_strict_omega_pairs(_read_json(bundle / artifacts["truth_export"]["file"]), graph, source_commit, source_tree)

    return {
        "schema": "verified-truth-release.v1",
        "release_digest": release_digest,
        "source_commit": source_commit,
        "source_tree": source_tree,
        "producer_commit": producer_commit,
        "truth_graph": artifacts["truth_graph"]["file"],
        "source_snapshot": artifacts["source_snapshot"]["file"],
    }


def _verify_report_projection(bundle, snapshot, manifest, commit, tree, producer_commit):
    """Verify the downstream coordinate without pretending it is native issuance."""
    roles = ("truth_graph", "truth_export", "raw_lean_report", "report_provenance")
    _require_keys(snapshot, {"schema", "source_repo", "source_commit", "source_tree",
                            "producer_package_commit", *(role + "_sha256" for role in roles)}, "source snapshot")
    if (snapshot["source_repo"] != "the-omega-institute/trureturing"
            or snapshot["source_repo"] != manifest["source"].get("source_repo")
            or snapshot["producer_package_commit"] != producer_commit):
        raise ReleaseContractError("source snapshot disagrees with Pages projection identity")
    for role in roles:
        if snapshot[role + "_sha256"] != manifest["artifacts"][role]["sha256"]:
            raise ReleaseContractError(f"source snapshot is not bound to the {role} bytes")
    export = _read_json(bundle / manifest["artifacts"]["truth_export"]["file"])
    if (export.get("schema_version") != 2 or export.get("dialect") != "stratalint.truth-export.v2"
            or export.get("source_commit") != commit or export.get("source_tree") != tree):
        raise ReleaseContractError("truth export disagrees with the verified report source")
    provenance = _read_json(bundle / manifest["artifacts"]["report_provenance"]["file"])
    _require_keys(provenance, {"schema", "source_repo", "source_commit", "source_tree", "producer",
                              "report_release_tag", "report_manifest", "ci_run_id", "ci_run_attempt",
                              "report_run_id", "report_run_attempt", "required_checks", "scribe",
                              "report_files", "exporter_commit", "commands"}, "report provenance")
    if (provenance["schema"] != "pages-report-provenance.v1"
            or provenance["source_repo"] != snapshot["source_repo"]
            or provenance["source_commit"] != commit or provenance["source_tree"] != tree
            or provenance["exporter_commit"] != commit
            or provenance["producer"] != manifest["producer"]
            or manifest["producer"].get("package_repo") != "the-omega-institute/trureturing-pages"
            or provenance["commands"] != ["truth-export", "dag-render"]):
        raise ReleaseContractError("report provenance disagrees with Pages projection identity")
    for field in ("ci_run_id", "ci_run_attempt", "report_run_id", "report_run_attempt"):
        if type(provenance[field]) is not int or provenance[field] < 1:
            raise ReleaseContractError("report provenance has invalid verification run identity")
    report_manifest = provenance["report_manifest"]
    if (report_manifest.get("producer_commit_sha") != commit
            or str(report_manifest.get("workflow_run_id")) != str(provenance["report_run_id"])
            or str(report_manifest.get("workflow_run_attempt")) != str(provenance["report_run_attempt"])):
        raise ReleaseContractError("report provenance has conflicting publication identity")
    if (provenance["required_checks"] != ["required", "lean-cache-publication"]
            or manifest["trust"] != {"commit_on_protected_dev": True, "required_checks":
                                    [{"name": name, "conclusion": "success"}
                                     for name in provenance["required_checks"]]}):
        raise ReleaseContractError("report provenance has invalid verification gates")
    report_files = provenance["report_files"]
    _require_keys(report_files, {"raw-lean-report.json" + suffix for suffix in
                                ("", ".sha256", ".input.attestation", ".provenance.json", ".materials.zip")},
                  "report provenance files")
    for name, digest in report_files.items():
        _require_digest(digest, "report provenance " + name)
    if report_files["raw-lean-report.json"] != snapshot["raw_lean_report_sha256"]:
        raise ReleaseContractError("report provenance is not bound to original report bytes")
    if provenance["scribe"].get("report_source_commit", provenance["scribe"].get("source_commit")) != commit:
        raise ReleaseContractError("report provenance has conflicting Scribe consumer identity")


def _node_id(node: dict[str, Any]) -> str:
    gid = node.get("gid")
    if isinstance(gid, str) and gid:
        return gid
    path = node.get("repo_path")
    if not isinstance(path, str) or not path:
        raise ReleaseContractError("truth node has no stable gid or repo_path")
    return path.removesuffix(".lean") if path.endswith(".lean") else path


def _grouping(gid: Any, repo_path: str) -> tuple[str, str]:
    parts = (gid if isinstance(gid, str) and gid else repo_path.removesuffix(".lean")).split("/")
    return ("/".join(parts[:2]), parts[2]) if len(parts) >= 3 else ("Root", parts[0])


def _blueprint_references(group, documents):
    references = [edge["target"] for edge in group
                  if isinstance(edge.get("target"), str) and "#" in edge["target"]]
    if not references:
        return {}
    result = subprocess.run(
        ["cargo", "run", "--quiet", "--locked", "--manifest-path",
         str(ROOT / "tools/publication-control/Cargo.toml"), "--bin", "pages-blueprint-references"],
        input=json.dumps({"references": references, "describe_nodes": documents.get("describe_nodes", [])}),
        capture_output=True, text=True, timeout=240,
    )
    if result.returncode:
        raise ReleaseContractError("invalid blueprint reference: " + result.stderr.strip())
    return json.loads(result.stdout)


def project_basic_dag(bundle_directory: str | Path, verified: dict[str, Any]) -> dict[str, Any]:
    bundle = Path(bundle_directory)
    graph = _read_json(bundle / verified["truth_graph"])
    snapshot = _read_json(bundle / verified["source_snapshot"])
    raw_nodes = graph["truth"]["nodes"]
    nodes: list[dict[str, Any]] = []
    path_to_id: dict[str, str] = {}
    ids: set[str] = set()
    for raw in raw_nodes:
        if not isinstance(raw, dict):
            raise ReleaseContractError("truth graph node must be an object")
        state = raw.get("state")
        path = raw.get("repo_path")
        if state not in _STATES or not isinstance(path, str) or not path:
            raise ReleaseContractError("truth graph node has an invalid state or repo_path")
        node_id = _node_id(raw)
        if node_id in ids or path in path_to_id:
            raise ReleaseContractError("truth graph has duplicate node identity")
        ids.add(node_id)
        path_to_id[path] = node_id
        layer, domain = _grouping(raw.get("gid"), path)
        nodes.append({
            "id": node_id,
            "gid": raw.get("gid"),
            "title": raw.get("module_name") or raw.get("gid") or path,
            "status": _STATUS[state],
            "state": state,
            "kind": "truth",
            "summary": f"{_STATUS[state]} | depth {raw.get('depth', 0)} | {path}",
            "depth": raw.get("depth", 0),
            "repo_path": path,
            "layer": layer,
            "domain": domain,
        })

    edges: list[dict[str, str]] = []
    for raw in graph["truth"]["edges"]:
        dependency = raw.get("dependency")
        dependent = raw.get("dependent")
        if dependency not in path_to_id or dependent not in path_to_id:
            raise ReleaseContractError("truth dependency references an absent node")
        edges.append({
            "source": path_to_id[dependency],
            "target": path_to_id[dependent],
            "dependency": dependency,
            "dependent": dependent,
            "layer": "truth-dependency",
        })

    documents = graph.get("documents", {})
    document_path_to_id: dict[str, str] = {}
    for document in documents.get("document_nodes", []):
        path = document.get("repo_path")
        if not isinstance(path, str) or not path:
            raise ReleaseContractError("blueprint node has no repo_path")
        node_id = f"blueprint:{path}"
        if node_id in ids or path in document_path_to_id:
            raise ReleaseContractError("truth graph has duplicate blueprint identity")
        ids.add(node_id)
        document_path_to_id[path] = node_id
        nodes.append({
            "id": node_id,
            "gid": document.get("gid"),
            "title": document.get("gid") or path,
            "status": "Semantic",
            "state": "semantic",
            "kind": "blueprint",
            "summary": f"Blueprint | {path}",
            "depth": 0,
            "repo_path": path,
            "layer": "Blueprint",
            "domain": "Document",
        })

    document_edges = documents.get("document_edges", {})
    for edge_kind, group in document_edges.items():
        if not isinstance(group, list):
            raise ReleaseContractError("blueprint edge group must be an array")
        references = _blueprint_references(group, documents) if edge_kind == "narrative_reference" else {}
        for raw in group:
            if edge_kind == "dependency":
                source_path, target_path = raw.get("dependency"), raw.get("dependent")
            elif edge_kind == "narrative_reference":
                source_path, target_path = raw.get("source"), raw.get("target")
            else:
                raise ReleaseContractError(f"unknown blueprint edge kind: {edge_kind}")
            target_document = references.get(target_path, target_path)
            if source_path not in document_path_to_id or target_document not in document_path_to_id:
                raise ReleaseContractError("blueprint edge references an absent document")
            edges.append({
                "source": document_path_to_id[source_path],
                "target": document_path_to_id[target_document],
                "dependency": source_path,
                "dependent": target_path,
                "layer": f"blueprint-{edge_kind.replace('_', '-')}",
            })

    for anchor in graph.get("joins", {}).get("truth_anchors", []):
        document_path = anchor.get("document_repo_path")
        truth_path = anchor.get("formal_truth_repo_path")
        if document_path not in document_path_to_id or truth_path not in path_to_id:
            raise ReleaseContractError("blueprint anchor references an absent endpoint")
        edges.append({
            "source": document_path_to_id[document_path],
            "target": path_to_id[truth_path],
            "dependency": document_path,
            "dependent": truth_path,
            "layer": "blueprint-truth-anchor",
        })

    nodes.sort(key=lambda node: (node["state"], node["id"]))
    edges.sort(key=lambda edge: (edge["layer"], edge["source"], edge["target"]))
    counts = Counter(node["state"] for node in nodes if node["kind"] == "truth")
    return {
        "schema_version": "pages-truth-release-dag.v1",
        "synthetic": graph.get("provenance", {}).get("fixture") == "mock",
        "source_snapshot": {
            "source_repo": snapshot.get("source_repo"),
            "source_commit": verified["source_commit"],
            "source_tree": verified["source_tree"],
            "truth_release_digest": verified["release_digest"],
            "truth_graph_sha256": snapshot.get("truth_graph_sha256"),
            "topology_algorithm": f"Trureturing.Topology/{TOPOLOGY_VERSION}",
        },
        "counts": {
            "nodes": len(nodes),
            "truth_nodes": len(raw_nodes),
            "blueprint_nodes": len(document_path_to_id),
            "dag_closed": counts["closed"],
            "dag_open": counts["open"],
            "dag_tail": counts["tail"],
            "dag_semantic": counts["semantic"],
            "edges": len(edges),
            "truth_edges": len(graph["truth"]["edges"]),
            "blueprint_links": len(edges) - len(graph["truth"]["edges"]),
        },
        "nodes": nodes,
        "edges": edges,
    }


def build_basic_site(bundle_directory: str | Path, output_directory: str | Path) -> dict[str, Any]:
    destination = Path(output_directory)
    if destination.exists():
        raise ReleaseContractError("site output directory already exists")
    verified = verify_bundle(bundle_directory)
    graph = project_basic_dag(bundle_directory, verified)
    shutil.copytree(ROOT / "site", destination)
    from .visualize import mount_visualize
    mount_visualize(destination)
    data = destination / "data"
    data.mkdir(exist_ok=True)
    # Carry the exact verified export to the resolution gate; never reconstruct it from labels.
    shutil.copyfile(Path(bundle_directory) / "truth-export.v1.json", data / "truth-export.v1.json")
    from .atlas_admission import write_evidence
    write_evidence(bundle_directory, data / "atlas-lean-evidence.v1.json", verified)
    encoded = json.dumps(graph, indent=2, ensure_ascii=False) + "\n"
    (data / "basic-truth-graph.v1.json").write_text(encoded, encoding="utf-8")
    (data / "truth-graph.v1.json").write_text(encoded, encoding="utf-8")
    (data / "verified-truth-release.v1.json").write_text(
        json.dumps(verified, indent=2) + "\n", encoding="utf-8")
    return verified


def write_deployment_manifest(
    site_directory: str | Path,
    certified_topology: str | Path,
    pages_commit: str,
    pages_tree: str,
    metrics_path: str | Path | None = None,
) -> dict[str, Any]:
    site = Path(site_directory)
    verified = _read_json(site / "data" / "verified-truth-release.v1.json")
    topology = _read_json(Path(certified_topology))
    if topology.get("truth_release_digest") != verified["release_digest"]:
        raise ReleaseContractError("certified topology is not bound to the verified truth release")
    if topology.get("producer_commit") != TOPOLOGY_PRODUCER_COMMIT:
        raise ReleaseContractError("certified topology producer is not the pinned package commit")
    profile_digest = f"sha256:{hashlib.sha256(ALGORITHM_PROFILE.read_bytes()).hexdigest()}"
    if topology.get("algorithm_profile_digest") != profile_digest:
        raise ReleaseContractError("certified topology is not bound to the pinned algorithm profile")
    _require_oid(pages_commit, "pages_commit")
    _require_oid(pages_tree, "pages_tree")
    metrics = _read_deployment_json(Path(metrics_path)) if metrics_path else None
    if metrics is not None:
        _require_keys(
            metrics,
            {"schema", "elapsed_seconds", "max_rss_kib"},
            "topology measurement",
        )
        elapsed = metrics["elapsed_seconds"]
        rss = metrics["max_rss_kib"]
        if (metrics["schema"] != "topology-measurement.v1"
                or not isinstance(elapsed, (int, float)) or isinstance(elapsed, bool)
                or elapsed < 0
                or not isinstance(rss, int) or isinstance(rss, bool) or rss <= 0):
            raise ReleaseContractError("topology measurement values are invalid")
    manifest: dict[str, Any] = {
        "schema": "pages-deployment-manifest.v1",
        "release_digest": verified["release_digest"],
        "source_commit": verified["source_commit"],
        "source_tree": verified["source_tree"],
        "topology_version": TOPOLOGY_VERSION,
        "topology_producer_commit": TOPOLOGY_PRODUCER_COMMIT,
        "algorithm_profile_digest": profile_digest,
        "pages_commit": pages_commit,
        "pages_tree": pages_tree,
        "views": {
            "basic": "data/basic-truth-graph.v1.json",
            "enriched": "data/certified-topology-view.v1.json",
            "certification": "data/certified-topology.v1.json",
        },
    }
    if metrics is not None:
        manifest["topology_measurement"] = metrics
    (site / "deployment-manifest.v1.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return manifest


def _version_key(value: Any) -> tuple[int, int, int, int]:
    if not isinstance(value, str):
        raise ReleaseContractError("topology version must be a string")
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)-alpha\.(\d+)", value)
    if match is None:
        raise ReleaseContractError(f"unsupported topology version: {value}")
    return tuple(int(part) for part in match.groups())  # type: ignore[return-value]


def assess_freshness(incoming: dict[str, Any], current: dict[str, Any] | None) -> dict[str, Any]:
    if incoming.get("schema") != "pages-deployment-manifest.v1":
        raise ReleaseContractError("incoming deployment manifest has the wrong schema")
    incoming_digest = _require_digest(incoming.get("release_digest"), "incoming.release_digest")
    incoming_commit = _require_oid(incoming.get("source_commit"), "incoming.source_commit")
    _require_oid(incoming.get("source_tree"), "incoming.source_tree")
    incoming_version = incoming.get("topology_version")
    incoming_version_key = _version_key(incoming_version)
    if current is None:
        return {"decision": "initial", "requires_ancestry_check": False}
    if current.get("schema") != "pages-deployment-manifest.v1":
        raise ReleaseContractError("deployed manifest has the wrong schema")
    current_digest = _require_digest(current.get("release_digest"), "current.release_digest")
    current_commit = _require_oid(current.get("source_commit"), "current.source_commit")
    current_tree = _require_oid(current.get("source_tree"), "current.source_tree")
    if incoming_version_key < _version_key(current.get("topology_version")):
        raise ReleaseContractError("incoming topology version is older than the deployed topology")
    if incoming_digest == current_digest:
        if incoming_commit != current_commit or incoming.get("source_tree") != current_tree:
            raise ReleaseContractError("same release_digest is bound to different source identity")
        return {"decision": "idempotent", "requires_ancestry_check": False}
    if incoming_commit == current_commit:
        raise ReleaseContractError("different release digests cannot replace the same source commit")
    return {
        "decision": "candidate-advance",
        "requires_ancestry_check": True,
        "current_source_commit": current_commit,
        "incoming_source_commit": incoming_commit,
    }


def _write_json(path: str | Path, value: dict[str, Any]) -> None:
    Path(path).write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


def _main() -> int:
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    extract = commands.add_parser("extract")
    extract.add_argument("archive")
    extract.add_argument("output")
    verify = commands.add_parser("verify")
    verify.add_argument("bundle")
    verify.add_argument("--expected-digest")
    verify.add_argument("--output", required=True)
    build = commands.add_parser("build-basic")
    build.add_argument("bundle")
    build.add_argument("output")
    finalize = commands.add_parser("finalize")
    finalize.add_argument("site")
    finalize.add_argument("topology")
    finalize.add_argument("pages_commit")
    finalize.add_argument("pages_tree")
    finalize.add_argument("--metrics")
    freshness = commands.add_parser("freshness")
    freshness.add_argument("incoming")
    freshness.add_argument("--current")
    freshness.add_argument("--output", required=True)
    args = parser.parse_args()

    if args.command == "extract":
        extract_archive(args.archive, args.output)
    elif args.command == "verify":
        _write_json(args.output, verify_bundle(args.bundle, args.expected_digest))
    elif args.command == "build-basic":
        verified = build_basic_site(args.bundle, args.output)
        print(f"projected basic DAG for {verified['release_digest']}")
    elif args.command == "finalize":
        manifest = write_deployment_manifest(
            args.site, args.topology, args.pages_commit, args.pages_tree, args.metrics)
        print(f"finalized deploy state for {manifest['release_digest']}")
    elif args.command == "freshness":
        incoming = _read_deployment_json(Path(args.incoming))
        current = _read_deployment_json(Path(args.current)) if args.current else None
        _write_json(args.output, assess_freshness(incoming, current))
    return 0


if __name__ == "__main__":
    raise SystemExit(_main())
