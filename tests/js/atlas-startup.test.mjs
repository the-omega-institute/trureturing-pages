import { fixtureEvidence, withEvidence, fixtureDigest } from "./atlas-evidence-fixture.mjs";
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, mkdir, readFile, writeFile, rm, open } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { createHash } from "node:crypto";
import { gunzipSync, gzipSync } from "node:zlib";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";
import { buildStartup, readEvidence } from "../../tools/build_atlas_startup.mjs";
import {
  loadStartup,
  validateLayout,
  expandLayout,
} from "../../site/assets/atlas-startup.mjs";
import {
  computeLayout,
  createPublicModel, searchNodes, title,
} from "../../site/assets/atlas-public-core.mjs";

import { startupView, validateView, validateDetails, DETAIL_SCHEMA, detailShard } from "../../site/assets/atlas-startup-view.mjs";
import { analyzeArchitecture, mathematicalArchitecture } from "../../site/assets/architecture-core.mjs";
import { theoryModel, theoryLayout, documentPositions } from "../../site/assets/atlas-theory-core.mjs";
import { readFlowLayout } from "../../site/assets/atlas-flow-layout.mjs";
import { buildFlowPreview } from "../../tools/build_atlas_flow_preview.mjs";
import { admissionFromEvidence, applyAdmission, omegaOnlyAxiomFree, strictOmegaMeasurement } from "../../site/assets/atlas-admission.mjs";

const hash = (text) =>
  "sha256:" + createHash("sha256").update(text).digest("hex");
const graph = {
  source_snapshot: { truth_release_digest: hash("release"), truth_graph_sha256: fixtureDigest },
  nodes: [
    { id: "A", repo_path: "A.lean", kind: "truth", domain: "Quantum" },
    { id: "B", repo_path: "B.lean", kind: "truth", domain: "Quantum" },
    { id: "doc", kind: "blueprint" },
  ],
  edges: [
    { source: "A", target: "B", layer: "truth-dependency" },
    { source: "doc", target: "A", layer: "blueprint-truth-anchor" },
  ],
};

test("Atlas evidence crosses pipe chunks without losing records or accepting truncated data", async t => {
  const root = await mkdtemp(join(tmpdir(), "atlas-reader-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const path = join(root, "evidence.json");
  assert.equal(await readEvidence(path), undefined);
  const evidence = fixtureEvidence(graph);
  evidence.nodes[0].declarations = [{ name: "proof\n\u03a9".repeat(30000) }];
  const text = JSON.stringify(evidence, null, 2);
  await writeFile(path, text);
  assert.deepEqual(await readEvidence(path), JSON.parse(text));
  await writeFile(path, text.slice(0, -1));
  await assert.rejects(readEvidence(path), /Atlas evidence reader failed/);
});

test("Atlas spooling validates declarations before discarding them and rejects an incomplete stream", async t => {
  const root = await mkdtemp(join(tmpdir(), "atlas-spool-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const path = join(root, "evidence.json");
  const evidence = fixtureEvidence(graph);
  evidence.nodes[0].declarations = [{ name_key: "crossed", kind: "theorem", type_sha256: fixtureDigest,
    measurement: { strict_omega: { declaration_name_key: "different" } } }];
  await writeFile(path, JSON.stringify(evidence));
  const options = { directory: root, graph };
  await assert.rejects(readEvidence(path, options), /Invalid or crossed strict/);
  evidence.nodes[0].declarations = [{ name: "complete\nΩ" }];
  const text = JSON.stringify(evidence);
  await writeFile(path, text);
  const summary = await readEvidence(path, options);
  assert.deepEqual(summary, JSON.parse(JSON.stringify({ ...evidence,
    nodes: evidence.nodes.map(({ declarations, ...node }) => node) })));
  const shard = await readFile(join(root, `${detailShard("A")}.jsonl`), "utf8");
  assert.deepEqual(JSON.parse(shard), evidence.nodes[0]);
  await writeFile(path, text.slice(0, -1));
  await assert.rejects(readEvidence(path, options), /Atlas evidence reader failed/);
});

test("Atlas builds declaration evidence larger than its V8 heap without losing any detail", { timeout: 120000 }, async t => {
  const root = await mkdtemp(join(tmpdir(), "atlas-bounded-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const source = { ...graph, nodes: Array.from({ length: 128 }, (_, i) => ({
    id: `module-${i}`, repo_path: `module-${i}.lean`, kind: "truth", domain: "Quantum",
  })), edges: [] };
  const raw = JSON.stringify(source);
  const manifest = { schema_version: "pages-atlas-manifest.v1",
    truth_release_digest: source.source_snapshot.truth_release_digest, atlas_graph_digest: hash(raw) };
  await writeFile(join(root, "graph.json"), raw);
  await writeFile(join(root, "manifest.json"), JSON.stringify(manifest));
  const evidence = fixtureEvidence(source);
  const file = await open(join(root, "atlas-lean-evidence.v1.json"), "w");
  const payload = "x".repeat(768 * 1024);
  try {
    const { nodes, ...header } = evidence;
    await file.write(JSON.stringify(header).slice(0, -1) + ',"nodes":[');
    for (const [i, node] of nodes.entries()) {
      await file.write((i ? "," : "") + JSON.stringify({ ...node,
        declarations: [{ name: `${node.repo_path}:${payload}` }] }));
    }
    await file.write("]}");
  } finally {
    await file.close();
  }
  const { stdout } = await promisify(execFile)(process.execPath, ["--max-old-space-size=64",
    fileURLToPath(new URL("../../tools/build_atlas_startup.mjs", import.meta.url)),
    join(root, "graph.json"), join(root, "manifest.json"), root], { timeout: 110000, maxBuffer: 1024 * 1024 });
  const index = JSON.parse(stdout);
  const seen = new Set();
  for (const item of index.details) {
    const bytes = await readFile(join(root, item.path));
    assert.equal(hash(bytes), item.digest);
    const detail = JSON.parse(gunzipSync(bytes));
    for (const node of detail.nodes) {
      assert.equal(node.lean_declarations[0].name, `${node.repo_path}:${payload}`);
      seen.add(node.id);
    }
  }
  assert.equal(seen.size, source.nodes.length);
});

test("published startup preserves exact graph bytes and layout, validates all nodes and caches only immutable artifacts", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "atlas-startup-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const text = JSON.stringify(graph);
  const manifest = {
    schema_version: "pages-atlas-manifest.v1",
    truth_release_digest: graph.source_snapshot.truth_release_digest,
    atlas_graph_digest: hash(text),
  };
  await writeFile(join(root, "graph.json"), text);
  const evidence = fixtureEvidence(graph);
  const legacyReceipt = { name: "Fixture.legacy", name_key: "legacy", kind: "theorem", statement_id: fixtureDigest, type_sha256: fixtureDigest, axioms: [] };
  const measurements = [
    { libraries: ["OmegaMath", "OmegaInit"], axioms: [] },
    { libraries: ["Mathlib"], axioms: [] },
    { libraries: ["OmegaInit"], axioms: ["propext"] },
    { libraries: ["OmegaMath"], omega_only_axiom_free: true },
    { libraries: [], axioms: [] },
    { axioms: [] },
    { omega_only_axiom_free: true },
  ];
  const tetraName = "D5.S3.Quantum.AURICOmega.RationalBlochTetrahedron.no_rational_bloch_tetrahedral_triangle";
  const paired = (name, key, libraries, axioms, strictLibraries, strictAxioms) => ({ ...legacyReceipt, name,
    name_key: key, axioms, measurement: { libraries, axioms, strict_omega: {
      declaration_name_key: key, kind: "theorem", statement_type_address: hash(`strict ${key}`),
      official_statement_type_address: fixtureDigest, libraries: strictLibraries, axioms: strictAxioms } } });
  const tetra = paired(tetraName, "tetra", ["Init", "OmegaMath"], ["propext"], ["OmegaInit", "OmegaMath"], []);
  const mixed = paired("Fixture.mixed", "mixed", ["Init", "Mathlib"], ["Classical.choice", "Quot.sound", "propext"],
    ["Mathlib", "OmegaMathlib"], ["propext"]);
  const receipts = [...measurements.map((measurement, i) => ({ ...legacyReceipt, name: `Fixture.result${i}`, name_key: `result${i}`,
    measurement })), tetra, mixed, legacyReceipt];
  Object.assign(evidence.nodes[0], { freeze_status: "frozen", declarations: receipts, declaration_count: receipts.length, theorem_count: receipts.length });
  await writeFile(join(root, "atlas-lean-evidence.v1.json"), JSON.stringify(evidence));
  await writeFile(join(root, "manifest.json"), JSON.stringify(manifest));
  await mkdir(join(root, "assets"));
  const flowPath = join(root, "assets/atlas-flow-preview.v1.json");
  await writeFile(flowPath, JSON.stringify({ atlas_graph_digest: hash("old release"), nodes: [] }));
  const build = () =>
    buildStartup(join(root, "graph.json"), join(root, "manifest.json"), root);
  const index = await build();
  assert.deepEqual(
    await build(),
    index,
    "Rebuilding the same release has stable content addresses",
  );
  assert.equal(
    gunzipSync(await readFile(join(root, index.graph.path))).toString(),
    text,
  );
  const layout = JSON.parse(
    gunzipSync(await readFile(join(root, index.layout.path))),
  );
  const admittedGraph = validateView(JSON.parse(gunzipSync(await readFile(join(root, index.fast.graph.path)))), manifest);
  const model = createPublicModel(admittedGraph);
  const theory = theoryModel(model, mathematicalArchitecture(model));
  const flowPreview = JSON.parse(await readFile(flowPath));
  // The original serial builder used the full graph with all declarations.
  // Both worker results must reproduce its exact property order and numbers.
  const full = applyAdmission(graph, manifest, admissionFromEvidence(graph, manifest, evidence), evidence);
  for (const [shard, item] of index.details.entries()) {
    const expected = JSON.stringify({ schema_version: DETAIL_SCHEMA,
      atlas_graph_digest: manifest.atlas_graph_digest, truth_release_digest: manifest.truth_release_digest,
      nodes: full.nodes.filter(node => detailShard(node.id) === shard) });
    assert.equal(gunzipSync(await readFile(join(root, item.path))).toString(), expected,
      "Spooling preserves the original detail bytes, property order and complete receipts");
  }
  const fullModel = createPublicModel(full);
  const architecture = mathematicalArchitecture(fullModel);
  const fullTheory = theoryModel(fullModel, architecture);
  assert.equal(JSON.stringify(layout.positions), JSON.stringify(computeLayout(fullModel)));
  assert.equal(JSON.stringify(layout.dependency_positions),
    JSON.stringify(documentPositions(fullModel, theoryLayout(fullTheory, architecture))));
  assert.equal(JSON.stringify(flowPreview),
    JSON.stringify(buildFlowPreview(fullTheory, architecture, manifest.atlas_graph_digest)));
  const flowPositions = readFlowLayout(flowPreview, theory, manifest.atlas_graph_digest);
  assert.deepEqual(Object.keys(flowPositions).sort(), ["A", "B"], "The published flow cache covers exactly the admitted Lean modules");
  assert.ok(flowPositions.A.y > flowPositions.B.y, "The current release replaces stale coordinates with a valid directed layout");
  const packedLayout = JSON.parse(gunzipSync(await readFile(join(root, index.fast.layout.path))));
  const fastLayout = await expandLayout(packedLayout, admittedGraph);
  await assert.rejects(expandLayout(packedLayout, { ...admittedGraph, nodes: admittedGraph.nodes.slice().reverse() }), /source node order/);
  await assert.rejects(expandLayout({ ...packedLayout, positions: packedLayout.positions.slice(1) }, admittedGraph), /cover/);
  await assert.rejects(expandLayout({ ...packedLayout, positions: [[0.5, 0, 0], ...packedLayout.positions.slice(1)] }, admittedGraph), /cover/);
  assert.deepEqual(layout.positions, computeLayout(createPublicModel(admittedGraph)));
  for (const positions of [
    { A: layout.positions.A },
    { ...layout.positions, extra: { x: 0, y: 0, z: 0 } },
    { ...layout.positions, A: { x: Infinity, y: 0, z: 0 } },
  ]) {
    assert.throws(
      () => validateLayout({ ...layout, positions }, graph, manifest),
      /cover/,
    );
  }
  assert.ok(layout.dependency_positions.A.y > layout.dependency_positions.B.y);
  for (const dependency_positions of [
    undefined,
    { A: layout.dependency_positions.A },
    { ...layout.dependency_positions, extra: { x: 0, y: 0, z: 0 } },
    { ...layout.dependency_positions, A: { x: NaN, y: 0, z: 0 } },
  ]) {
    assert.throws(() => validateLayout({ ...layout, dependency_positions }, graph, manifest), /Dependency layout does not cover/);
  }
  assert.throws(() => validateLayout({ ...layout, dependency_positions: {
    ...layout.dependency_positions, B: { x: 0, y: layout.dependency_positions.A.y, z: 0 },
  } }, admittedGraph, manifest), /reverses a published import/);
  const legacyLayout = { ...layout, layout_profile: "atlas-dependency-scaffold-v2", dependency_positions: undefined };
  assert.deepEqual(validateLayout(legacyLayout, graph, manifest), layout.positions);
  const legacyBytes = gzipSync(JSON.stringify(legacyLayout));
  const legacyDigest = hash(legacyBytes);
  const legacyPath = `data/atlas-startup/${legacyDigest.slice(7)}.json.gz`;
  await writeFile(join(root, legacyPath), legacyBytes);
  const legacyIndex = { ...index, fast: undefined, layout_profile: legacyLayout.layout_profile,
    layout: { path: legacyPath, digest: legacyDigest, bytes: legacyBytes.length } };
  const v4Layout = { ...layout, layout_profile: "atlas-evidenced-dag-v4" };
  const v4Bytes = gzipSync(JSON.stringify(v4Layout));
  const v4Digest = hash(v4Bytes);
  const v4Path = `data/atlas-startup/${v4Digest.slice(7)}.json.gz`;
  await writeFile(join(root, v4Path), v4Bytes);
  const v4Index = { ...index, fast: undefined, layout_profile: v4Layout.layout_profile,
    layout: {path: v4Path, digest: v4Digest, bytes: v4Bytes.length} };
  const requests = [];
  let mode = "valid";
  t.mock.method(globalThis, "fetch", async (url, options) => {
    const path = new URL(url).pathname.slice(1);
    requests.push({ path, cache: options.cache });
    if (path === "data/pages-atlas-manifest.v1.json")
      return Response.json(
        mode === "new-release"
          ? { ...manifest, truth_release_digest: hash("new") }
          : manifest,
      );
    if (path === "data/atlas-startup.v1.json")
      return mode === "legacy"
        ? new Response("", { status: 404 })
        : Response.json(mode === "v4" ? v4Index : mode === "v2" ? legacyIndex : mode === "profile-mismatch" ? { ...index, layout_profile: legacyLayout.layout_profile } : index);
    if (path === "data/pages-atlas-view.v1.json") return new Response(text);
    if (path === "data/atlas-admission.v1.json") return new Response(await readFile(join(root, path)));
    if (mode === "corrupt") return new Response("corrupt");
    return new Response(await readFile(join(root, path)));
  });
  const result = await loadStartup("https://example.test/");
  assert.deepEqual(result.graph, admittedGraph);
  assert.deepEqual(result.positions, fastLayout.positions);
  assert.equal(result.timing.source, "precomputed");
  assert.deepEqual(result.dependencyPositions, fastLayout.dependency_positions);
  assert.equal(result.timing.compact, true);
  assert.equal(Object.hasOwn(admittedGraph.nodes[0], "lean_declarations"), false);
  const detail = await result.loadDetails("A");
  assert.deepEqual(detail.lean_declarations, receipts);
  assert.deepEqual(detail.lean_declarations.filter(omegaOnlyAxiomFree).map(row => row.name), ["Fixture.result0"]);
  assert.deepEqual(detail.lean_declarations.filter(strictOmegaMeasurement).map(row => row.name), [tetraName, "Fixture.mixed"]);
  assert.deepEqual(strictOmegaMeasurement(detail.lean_declarations.find(row => row.name === tetraName)).axioms, []);
  assert.deepEqual(strictOmegaMeasurement(detail.lean_declarations.find(row => row.name === "Fixture.mixed")).axioms, ["propext"]);
  assert.equal(strictOmegaMeasurement(detail.lean_declarations.find(row => row.name === "Fixture.legacy")), null);
  const crossed = structuredClone(tetra);
  crossed.measurement.strict_omega.official_statement_type_address = hash("wrong official type");
  assert.throws(() => strictOmegaMeasurement(crossed), /crossed strict Omega/);

  assert.ok(!requests.some(r => r.path === index.graph.path), "The canonical archive stays off the first-paint path");
  mode = "v4";
  const v4 = await loadStartup("https://example.test/");
  assert.deepEqual(v4.positions, layout.positions);
  assert.deepEqual(v4.graph, admittedGraph);
  assert.deepEqual((await v4.loadDetails("A")).lean_declarations, receipts);
  assert.equal(v4.dependencyPositions, null, "Verified v4 startup retains data and Structure positions while refreshing the spatial DAG");
  mode = "profile-mismatch";
  await assert.rejects(loadStartup("https://example.test/"), /profile disagrees/);
  mode = "v2";
  const v2 = await loadStartup("https://example.test/");
  assert.deepEqual(v2.positions, layout.positions);
  assert.equal(v2.dependencyPositions, null, "Legacy startup requires the complete DAG worker");
  mode = "corrupt";
  await assert.rejects(loadStartup("https://example.test/"), /digest mismatch/);
  mode = "legacy";
  const legacy = await loadStartup("https://example.test/");
  assert.equal(legacy.positions, null);
  assert.deepEqual(legacy.graph, admittedGraph);
  assert.equal(legacy.loadDetails, undefined);
});


const viewManifest = { atlas_graph_digest: "sha256:" + "a".repeat(64), truth_release_digest: "sha256:" + "b".repeat(64),
  source_commit: "c".repeat(40), counts: { nodes: 3, edges: 3 } };
const viewGraph = withEvidence({ source_snapshot: { source_commit: viewManifest.source_commit, truth_release_digest: viewManifest.truth_release_digest },
  nodes: [
    { id: "A", kind: "truth", domain: "Quantum", human_title: "Shared foundation", human_abstract: "A searchable description", human_theorem: "An authored theorem", knowledge_page: "knowledge/node/abc/", out_degree: 1, true_depth: 0, descendant_count: 1 },
    { id: "B", kind: "truth", domain: "Observer", human_title: "Consequence", out_degree: 0, true_depth: 1, descendant_count: 0 },
    { id: "doc", kind: "blueprint", human_title: "Authored explanation", blueprint_path: "Blueprint/A.md" },
  ], edges: [
    { source: "A", target: "B", layer: "truth-dependency", authority: "certified", extra_archive_metadata: "large" },
    { source: "doc", target: "A", layer: "blueprint-truth-anchor" },
    { source: "A", target: "doc", layer: "intuition-candidate", status: "advisory" },
  ], clusters: ["archive-only metadata"] });
viewGraph.math_admission.atlas_graph_digest = viewManifest.atlas_graph_digest;

test("compact first paint retains every node, relation, category, search result and DAG metric", () => {
  const view = startupView(viewGraph, viewManifest), compact = validateView(view, viewManifest);
  assert.deepEqual(compact.nodes.map(n => n.id), viewGraph.nodes.map(n => n.id));
  assert.deepEqual(compact.edges.map(e => [e.source, e.target, e.layer, e.status]), viewGraph.edges.map(e => [e.source, e.target, e.layer, e.status]));
  const fullModel = createPublicModel(viewGraph), compactModel = createPublicModel(compact);
  assert.deepEqual(compactModel.relationships.edges.map(e => e.category), ["proof"]);
  for (const query of ["foundation", "searchable", "B"]) {
    assert.deepEqual(searchNodes(compactModel, query).map(n => [n.id, title(n)]), searchNodes(fullModel, query).map(n => [n.id, title(n)]));
  }
  const full = analyzeArchitecture(viewGraph), fast = analyzeArchitecture(compact);
  assert.deepEqual(fast, full);
  const topology = theory => ({
    ids: theory.nodes.map(n => n.id), pairs: theory.edges.map(e => [e.source, e.target]),
    components: theory.components, isolated: theory.isolated, roots: theory.roots, maxDepth: theory.maxDepth,
  });
  assert.deepEqual(topology(theoryModel(compactModel, fast)), topology(theoryModel(fullModel, full)));
  assert.equal(compact.nodes[0].human_theorem, undefined);
  assert.equal(compact.clusters, undefined);
});

test("packed startup preserves exact Lean identities and accepts the previous evidenced view", () => {
  const view = startupView(viewGraph, viewManifest), compact = validateView(view, viewManifest);
  for (const node of viewGraph.nodes.filter(n => n.kind === "truth"))
    assert.deepEqual(compact.nodes.find(n => n.id === node.id).lean, node.lean);
  const legacy = { ...view, schema_version: "pages-atlas-startup-view.v2", nodes: viewGraph.nodes };
  assert.deepEqual(createPublicModel(validateView(legacy, viewManifest)).nodes.map(n => n.id), createPublicModel(compact).nodes.map(n => n.id));
  for (const lean_hashes of [view.lean_hashes.slice(0, -4), view.lean_hashes + "AAAA", "!invalid!"])
    assert.throws(() => validateView({ ...view, lean_hashes }, viewManifest), /Lean identities/);
  // Reconstructed file paths and titles must remain exact, including exceptions.
  const source = { ...viewGraph, nodes: viewGraph.nodes.map(n => ({ ...n,
    title: n.id.replaceAll("/", "."), status: "Closed", state: "closed", human_abstract: null,
  })) };
  const roundtrip = validateView(startupView(source, viewManifest), viewManifest);
  for (const node of source.nodes.filter(n => n.kind === "truth"))
    for (const key of ["title", "state", "repo_path", "human_abstract"])
      assert.equal(roundtrip.nodes.find(n => n.id === node.id)[key], node[key]);
});

test("lazy details restore the exact source record and reject mixed releases, altered summaries and missing nodes", () => {
  const compact = validateView(startupView(viewGraph, viewManifest), viewManifest), shard = detailShard("A");
  const nodes = viewGraph.nodes.filter(n => detailShard(n.id) === shard);
  const details = { schema_version: DETAIL_SCHEMA, atlas_graph_digest: viewManifest.atlas_graph_digest,
    truth_release_digest: viewManifest.truth_release_digest, nodes };
  assert.deepEqual(validateDetails(details, viewManifest, compact, shard).get("A"), viewGraph.nodes[0]);
  assert.throws(() => validateDetails({ ...details, truth_release_digest: "other" }, viewManifest, compact, shard), /bind/);
  assert.throws(() => validateDetails({ ...details, nodes: [] }, viewManifest, compact, shard), /Incomplete/);
  assert.throws(() => validateDetails({ ...details, nodes: nodes.map(n => ({ ...n, human_title: "changed" })) }, viewManifest, compact, shard), /disagree/);
  for (const view of [
    { ...startupView(viewGraph, viewManifest), atlas_graph_digest: "other" },
    { ...startupView(viewGraph, viewManifest), nodes: [viewGraph.nodes[0]] },
    { ...startupView(viewGraph, viewManifest), edges: [[99, 1, "dependency", null], ...startupView(viewGraph, viewManifest).edges.slice(1)] },
  ]) assert.throws(() => validateView(view, viewManifest), /bind|identity/);
});
