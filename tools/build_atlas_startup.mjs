import { open, readFile, writeFile, mkdir, mkdtemp, rm } from "node:fs/promises";
import { createReadStream } from "node:fs";
import { tmpdir } from "node:os";
import { execFileSync, spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { createHash } from "node:crypto";
import { gzipSync } from "node:zlib";
import { resolve, join, dirname } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  createPublicModel,
  verifyGraph,
} from "../site/assets/atlas-public-core.mjs";
import {
  STARTUP_SCHEMA,
  LAYOUT_SCHEMA,
  LAYOUT_PROFILE,
  validateLayout,
  compactLayout, expandLayout,
} from "../site/assets/atlas-startup.mjs";
import { analyzeArchitecture } from "../site/assets/architecture-core.mjs";
import { admissionFromEvidence, applyAdmission, validateStrictOmegaDeclarations } from "../site/assets/atlas-admission.mjs";
import { startupView, DETAIL_SCHEMA, DETAIL_SHARDS, detailShard } from "../site/assets/atlas-startup-view.mjs";
import { readFlowLayout } from "../site/assets/atlas-flow-layout.mjs";

const digest = (raw) =>
  "sha256:" + createHash("sha256").update(raw).digest("hex");

export async function readEvidence(path, spool = null) {
  const file = await open(path, "r").catch(error => {
    if (error.code !== "ENOENT") throw error;
  });
  if (!file) return undefined;
  try {
    const manifest = fileURLToPath(new URL("./publication-control/Cargo.toml", import.meta.url));
    const args = ["run", "--quiet", "--locked", "--manifest-path", manifest,
      "--bin", "pages-atlas-evidence"];
    if (spool) {
      const routes = new Map();
      for (const node of spool.graph.nodes.filter(node => node.kind === "truth")) {
        const shards = routes.get(node.repo_path) || new Set();
        shards.add(detailShard(node.id));
        routes.set(node.repo_path, shards);
      }
      const path = join(spool.directory, "routes.json");
      await writeFile(path, JSON.stringify(Object.fromEntries([...routes].map(([path, shards]) => [path, [...shards]]))));
      args.push("--", "--spool", spool.directory, path);
    }
    const child = spawn("cargo", args, { stdio: [file.fd, "pipe", "inherit"] });
    const done = new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("close", code => code === 0 ? resolve() : reject(new Error("Atlas evidence reader failed.")));
    });
    const nodes = [];
    let header;
    const consume = async () => {
      for await (const line of createInterface({ input: child.stdout, crlfDelay: Infinity })) {
        const row = JSON.parse(line);
        if (spool) {
          if (header !== undefined) throw new Error("Unexpected trailing Atlas evidence.");
          if (row[0] === 1) header = row.slice(1);
          else if (row[0] === 0) {
            validateStrictOmegaDeclarations(row[1].declarations, row[1].freeze_status);
            nodes.push(Object.fromEntries(Object.entries(row[1]).filter(([key]) => key !== "declarations")));
          } else throw new Error("Invalid Atlas evidence record.");
        } else if (header === undefined) header = row;
        else nodes.push(row);
      }
    };
    try {
      await Promise.all([done, consume()]);
    } finally {
      child.stdout.destroy();
      if (child.exitCode === null && child.signalCode === null) child.kill();
      await done.catch(() => {});
    }
    if (!header || header[1] !== nodes.length) throw new Error("Incomplete Atlas evidence.");
    return { ...header[0], nodes };
  } finally {
    await file.close();
  }
}

export async function buildStartup(graphPath, manifestPath, output) {
  const directory = await mkdtemp(join(tmpdir(), "pages-atlas-evidence-"));
  try {
    return await buildWithEvidence(graphPath, manifestPath, output, directory);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

async function buildWithEvidence(graphPath, manifestPath, output, directory) {
  const raw = await readFile(graphPath, "utf8");
  const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
  const sourceGraph = await verifyGraph(raw, manifest, digest);
  // Validate every published Topology counter before deriving the admitted view.
  analyzeArchitecture(sourceGraph);
  const evidence = await readEvidence(join(dirname(graphPath), "atlas-lean-evidence.v1.json"), { directory, graph: sourceGraph });
  const admission = admissionFromEvidence(sourceGraph, manifest, evidence);
  const graph = applyAdmission(sourceGraph, manifest, admission, evidence);
  const view = startupView(graph, manifest);
  const [positions, { dependency_positions, flowPreview }] = JSON.parse(execFileSync(
    "cargo", ["run", "--quiet", "--locked", "--manifest-path", "publication-control/Cargo.toml",
      "--bin", "pages-atlas-layout", "--", process.execPath],
    { cwd: new URL(".", import.meta.url), input: JSON.stringify({view, manifest}),
      maxBuffer: 128 * 1024 * 1024, encoding: "utf8" },
  ));
  const layout = {
    schema_version: LAYOUT_SCHEMA,
    layout_profile: LAYOUT_PROFILE,
    atlas_graph_digest: manifest.atlas_graph_digest,
    truth_release_digest: manifest.truth_release_digest,
    positions,
    dependency_positions,
  };
  validateLayout(layout, graph, manifest);
  readFlowLayout(flowPreview, createPublicModel(graph), manifest.atlas_graph_digest);
  await mkdir(join(output, "assets"), { recursive: true });
  await writeFile(join(output, "assets/atlas-flow-preview.v1.json"), JSON.stringify(flowPreview) + "\n");
  await mkdir(join(output, "data/atlas-startup"), { recursive: true });
  const artifact = async (text) => {
    const bytes = gzipSync(text, { level: 9 });
    const key = digest(bytes);
    const path = `data/atlas-startup/${key.slice(7)}.json.gz`;
    await writeFile(join(output, path), bytes);
    return { path, digest: key, bytes: bytes.length };
  };
  const index = {
    schema_version: STARTUP_SCHEMA,
    layout_profile: LAYOUT_PROFILE,
    atlas_graph_digest: manifest.atlas_graph_digest,
    truth_release_digest: manifest.truth_release_digest,
    graph: await artifact(raw),
    layout: await artifact(JSON.stringify(layout)),
    admission: await artifact(JSON.stringify(admission)),
  };
  const fastLayout = compactLayout(layout, graph, digest(JSON.stringify(graph.nodes.map(n => n.id))));
  validateLayout(await expandLayout(fastLayout, graph), graph, manifest);
  index.fast = {
    graph: await artifact(JSON.stringify(view)),
    layout: await artifact(JSON.stringify(fastLayout)),
    details: await writeDetails(graph, manifest, evidence ? directory : null, artifact),
  };
  index.details = index.fast.details;
  await writeFile(
    join(output, "data/atlas-startup.v1.json"),
    JSON.stringify(index, null, 2) + "\n",
  );
  await writeFile(join(output, "data/atlas-admission.v1.json"), JSON.stringify(admission));
  return index;
}

export async function writeDetails(graph, manifest, directory, artifact) {
  const shards = Array.from({ length: DETAIL_SHARDS }, () => []);
  for (const node of graph.nodes) shards[detailShard(node.id)].push(node);
  const details = [];
  // Bound the live declaration objects and JSON strings to one shard. Running
  // all 64 serializations before awaiting their writes retains the full release.
  for (const [shard, nodes] of shards.entries()) {
    const receipts = new Map();
    if (directory) {
      const rows = createInterface({ input: createReadStream(join(directory, `${shard}.jsonl`)), crlfDelay: Infinity });
      for await (const line of rows) {
        const node = JSON.parse(line);
        receipts.set(node.repo_path, node.declarations);
      }
    }
    details.push(await artifact(JSON.stringify({
      schema_version: DETAIL_SCHEMA, atlas_graph_digest: manifest.atlas_graph_digest,
      truth_release_digest: manifest.truth_release_digest,
      nodes: nodes.map(node => node.kind === "truth" && receipts.has(node.repo_path)
        ? { ...node, lean_declarations: receipts.get(node.repo_path) } : node),
    })));
  }
  return details;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  if (process.argv.length !== 5)
    throw new Error("Usage: build_atlas_startup.mjs GRAPH MANIFEST OUTPUT");
  console.log(JSON.stringify(await buildStartup(...process.argv.slice(2))));
}
