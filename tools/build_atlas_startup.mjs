import { open, readFile, writeFile, mkdir } from "node:fs/promises";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { createHash } from "node:crypto";
import { gzipSync } from "node:zlib";
import { resolve, join, dirname } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  createPublicModel,
  computeLayout,
  verifyGraph,
} from "../site/assets/atlas-public-core.mjs";
import {
  STARTUP_SCHEMA,
  LAYOUT_SCHEMA,
  LAYOUT_PROFILE,
  validateLayout,
  compactLayout, expandLayout,
} from "../site/assets/atlas-startup.mjs";
import { analyzeArchitecture, mathematicalArchitecture } from "../site/assets/architecture-core.mjs";
import { admissionFromEvidence, applyAdmission } from "../site/assets/atlas-admission.mjs";
import { theoryModel, theoryLayout, documentPositions } from "../site/assets/atlas-theory-core.mjs";
import { startupView, validateView, DETAIL_SCHEMA, DETAIL_SHARDS, detailShard } from "../site/assets/atlas-startup-view.mjs";
import { buildFlowPreview } from "./build_atlas_flow_preview.mjs";

const digest = (raw) =>
  "sha256:" + createHash("sha256").update(raw).digest("hex");

export async function readEvidence(path) {
  const file = await open(path, "r").catch(error => {
    if (error.code !== "ENOENT") throw error;
  });
  if (!file) return undefined;
  try {
    const manifest = fileURLToPath(new URL("./publication-control/Cargo.toml", import.meta.url));
    const child = spawn("cargo", ["run", "--quiet", "--locked", "--manifest-path", manifest,
      "--bin", "pages-atlas-evidence"], { stdio: [file.fd, "pipe", "inherit"] });
    const done = new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("close", code => code === 0 ? resolve() : reject(new Error("Atlas evidence reader failed.")));
    });
    const nodes = [];
    let header;
    const consume = async () => {
      for await (const line of createInterface({ input: child.stdout, crlfDelay: Infinity })) {
        if (header === undefined) header = JSON.parse(line);
        else nodes.push(JSON.parse(line));
      }
    };
    try {
      await Promise.all([done, consume()]);
    } finally {
      child.stdout.destroy();
    }
    if (!header || header[1] !== nodes.length) throw new Error("Incomplete Atlas evidence.");
    return { ...header[0], nodes };
  } finally {
    await file.close();
  }
}

export async function buildStartup(graphPath, manifestPath, output) {
  const raw = await readFile(graphPath, "utf8");
  const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
  const sourceGraph = await verifyGraph(raw, manifest, digest);
  // Validate every published Topology counter before deriving the admitted view.
  analyzeArchitecture(sourceGraph);
  const evidence = await readEvidence(join(dirname(graphPath), "atlas-lean-evidence.v1.json"));
  const admission = admissionFromEvidence(sourceGraph, manifest, evidence);
  const graph = applyAdmission(sourceGraph, manifest, admission, evidence);
  const model = createPublicModel(graph), architecture = mathematicalArchitecture(model);
  const theory = theoryModel(model, architecture);
  const layout = {
    schema_version: LAYOUT_SCHEMA,
    layout_profile: LAYOUT_PROFILE,
    atlas_graph_digest: manifest.atlas_graph_digest,
    truth_release_digest: manifest.truth_release_digest,
    positions: computeLayout(model),
    dependency_positions: documentPositions(model, theoryLayout(theory, architecture)),
  };
  validateLayout(layout, graph, manifest);
  const flowPreview = buildFlowPreview(theory, architecture, manifest.atlas_graph_digest);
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
  const view = startupView(graph, manifest);
  validateView(view, manifest);
  const fastLayout = compactLayout(layout, graph, digest(JSON.stringify(graph.nodes.map(n => n.id))));
  validateLayout(await expandLayout(fastLayout, graph), graph, manifest);
  const shards = Array.from({ length: DETAIL_SHARDS }, () => []);
  for (const node of graph.nodes) shards[detailShard(node.id)].push(node);
  index.fast = {
    graph: await artifact(JSON.stringify(view)),
    layout: await artifact(JSON.stringify(fastLayout)),
    details: await Promise.all(shards.map(nodes => artifact(JSON.stringify({
      schema_version: DETAIL_SCHEMA, atlas_graph_digest: manifest.atlas_graph_digest,
      truth_release_digest: manifest.truth_release_digest, nodes,
    })))),
  };
  index.details = index.fast.details;
  await writeFile(
    join(output, "data/atlas-startup.v1.json"),
    JSON.stringify(index, null, 2) + "\n",
  );
  await writeFile(join(output, "data/atlas-admission.v1.json"), JSON.stringify(admission));
  return index;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  if (process.argv.length !== 5)
    throw new Error("Usage: build_atlas_startup.mjs GRAPH MANIFEST OUTPUT");
  console.log(JSON.stringify(await buildStartup(...process.argv.slice(2))));
}
