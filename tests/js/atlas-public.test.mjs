import { withEvidence } from "./atlas-evidence-fixture.mjs";
import { fibonacci, hasFormula, sourceUrl, viewHash, searchIndex, findModules } from "../../site/assets/atlas-discovery.mjs";
import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  createPublicModel as sourcePublicModel,
  computeLayout,
  familyFor,
  searchNodes,
  verifyGraph,
  viewFor,
} from "../../site/assets/atlas-public-core.mjs";
import { researchIndex } from "../../site/assets/atlas-research-core.mjs";
import { analyzeArchitecture } from "../../site/assets/architecture-core.mjs";
import { theoryModel, theoryLayout, dependencyBranches } from "../../site/assets/atlas-theory-core.mjs";

const createPublicModel = graph => sourcePublicModel(withEvidence(graph));

test("Atlas discovery binds the example, search and source to published evidence", () => {
  const node = { id: fibonacci, human_title: "Fibonacci Divisibility", repo_path: fibonacci + ".lean",
    lean: { theorem_count: 1, source_sha256: "sha256:24a13beb6173da3792c9eaff99ff6648d0214a7feb261b0f74bb3d285c070f70" } };
  const source = { source_repo: "example/math", source_commit: "a".repeat(40) };
  assert.equal(hasFormula(node), true);
  assert.equal(hasFormula({...node, lean: {}}), false);
  assert.equal(sourceUrl(node, source), "https://github.com/example/math/blob/" + source.source_commit + "/" + node.repo_path);
  assert.equal(sourceUrl({...node, repo_path: "../bad.lean"}, source), null);
  const index = searchIndex({nodes:[node], children:new Map()});
  for (const query of ["斐波那契", "F_n", "fib_dvd_iff", "Fibonacci divisibility"])
    assert.equal(findModules(index, query)[0].node.id, fibonacci);
  assert.equal(findModules(index, "Fibonacci", "definitions").length, 0);
  assert.equal(findModules(index, "fib_dvd_iff", "lean", new Map([[fibonacci, ["Math.fib_dvd_iff"]]]))[0].declaration, "Math.fib_dvd_iff");
});

test("Share URLs round trip relationship scope, tab and mode", () => {
  const hash = viewHash({selected:fibonacci, mode:"dependency", depth:"2", types:[], tab:"connections", context:true, metric:"reach"});
  assert.deepEqual(Object.fromEntries(new URLSearchParams(hash.slice(1))),
    {node:fibonacci, mode:"dependency", depth:"2", types:"", tab:"connections", context:"1", metric:"reach"});
  assert.equal(viewHash({mode:"theory"}), "");
  assert.equal(viewHash({mode:"dependency",metric:"reach"}), "");
});

test("the default DAG retains every module and import, including independent components and isolated nodes", () => {
  const graph = {
    nodes: ["a", "middle", "b", "unrelated", "isolated"].map(id => ({ id, kind: "truth", domain: "Test" })),
    edges: [
      { source: "a", target: "middle", layer: "truth-dependency" },
      { source: "middle", target: "b", layer: "truth-dependency" },
      { source: "a", target: "b", layer: "truth-dependency" },
      { source: "b", target: "unrelated", layer: "structural-affinity" },
    ],
  };
  const model = createPublicModel(graph), architecture = analyzeArchitecture(graph), theory = theoryModel(model, architecture);
  assert.equal(theory.nodes.length, 5);
  assert.equal(theory.edges.length, 3);
  assert.equal(theory.components.length, 3);
  assert.equal(theory.isolated, 2);
  const full = viewFor(model, {mode: "theory", theory});
  assert.deepEqual(full.nodes.map(n => n.id), model.nodes.map(n => n.id));
  assert.deepEqual(full.edges, model.edges);
  const component = viewFor(model, {mode: "theory", theory, component: theory.components[0].id});
  assert.equal(component.nodes.length, 3);
  assert.equal(component.edges.length, 3, "Cross-parent and shortcut import edges are retained");
});

test("full DAG coordinates follow imports and do not change when editorial subjects change", () => {
  const graph = {
    nodes: ["a", "b", "middle", "end", "isolated"].map(id => ({id, kind: "truth", domain: "Quantum"})),
    edges: [["a", "middle"], ["b", "middle"], ["middle", "end"]].map(([source,target]) => ({source,target,layer:"truth-dependency"})),
  };
  const model = createPublicModel(graph), architecture = analyzeArchitecture(graph), theory = theoryModel(model, architecture);
  const positions = theoryLayout(theory, architecture);
  assert.equal(Object.keys(positions).length, graph.nodes.length);
  assert.equal(positions.a.y, positions.b.y);
  for (const e of graph.edges) assert.ok(positions[e.source].y > positions[e.target].y);
  const changed = createPublicModel({...graph,nodes:graph.nodes.map(n => ({...n,domain:"Arith"}))});
  assert.deepEqual(theoryLayout(theoryModel(changed,architecture),architecture),positions);
});

test("spatial branches cover connected modules and preserve joins, shortcuts and directed depth", () => {
  const nodes = [], edges = [];
  for (let branch = 0; branch < 12; branch++) {
    for (let depth = 0; depth < 44; depth++) {
      const id = `branch-${branch}-${depth}`;
      nodes.push({ id, kind: "truth", domain: "Test" });
      if (depth) edges.push({ source: `branch-${branch}-${depth - 1}`, target: id, layer: "truth-dependency" });
    }
    if (branch) edges.push({ source: `branch-${branch}-40`, target: "branch-0-43", layer: "truth-dependency" });
    edges.push({ source: `branch-${branch}-0`, target: `branch-${branch}-30`, layer: "truth-dependency" });
  }
  nodes.push({id: "independent", kind: "truth"});
  const model = createPublicModel({nodes, edges}), architecture = analyzeArchitecture({nodes, edges});
  const theory = theoryModel(model, architecture), branches = dependencyBranches(theory, architecture);
  assert.equal(branches.groups.length, 12);
  assert.equal(branches.byNode.size, nodes.length - 1);
  const members = branches.groups.flatMap(group => group.ids);
  assert.equal(new Set(members).size, members.length, "Branch drawing basins never duplicate modules");
  for (const group of branches.groups) {
    assert.ok(group.ids.includes(group.anchor));
    for (const id of group.ids) assert.equal(branches.byNode.get(id), group);
  }
  const imports = new Set(edges.map(e => JSON.stringify([e.source, e.target])));
  for (const [target, source] of branches.primary) assert.ok(imports.has(JSON.stringify([source, target])));
  assert.ok(branches.spine.size > 20);
  for (const pair of branches.spine) assert.ok(imports.has(pair), "The drawing backbone only highlights real imports");
  const before = JSON.stringify(model.edges), positions = theoryLayout(theory, architecture);
  assert.equal(JSON.stringify(model.edges), before);
  assert.equal(Object.keys(positions).length, nodes.length);
  for (const point of Object.values(positions)) assert.ok(Object.values(point).every(Number.isFinite));
  for (const edge of edges) assert.ok(positions[edge.source].y > positions[edge.target].y);
  assert.deepEqual(theoryLayout(theory, architecture), positions);
  assert.equal(viewFor(model, {mode: "theory", theory}).edges.length, edges.length);
});

const graph = {
  source_snapshot: { truth_release_digest: "sha256:release" },
  nodes: [
    {
      id: "A",
      kind: "truth",
      domain: "Quantum",
      human_title: "Quantum states",
      state: "closed",
    },
    {
      id: "B",
      kind: "truth",
      domain: "Observer",
      human_title: "Observation",
      state: "open",
    },
    {
      id: "C",
      kind: "truth",
      domain: "Quantum",
      human_title: "Quantum channels",
      state: "closed",
    },
    { id: "doc", kind: "blueprint", domain: "Document" },
  ],
  edges: [
    { source: "A", target: "B", layer: "truth-dependency" },
    { source: "A", target: "C", layer: "structural-affinity" },
    { source: "doc", target: "A", layer: "blueprint-truth-anchor" },
  ],
};
const digest = async (text) =>
  "sha256:" + createHash("sha256").update(text).digest("hex");

test("public map keeps mathematical nodes and only certified dependency edges", () => {
  const model = createPublicModel(graph);
  assert.deepEqual(
    model.nodes.map((n) => n.id),
    ["A", "B", "C"],
  );
  assert.equal(model.edges.length, 1);
  assert.deepEqual([...model.parents.get("B")], ["A"]);
  assert.deepEqual([...model.children.get("A")], ["B"]);
  assert.equal(
    model.families.reduce((count, f) => count + f.nodes.length, 0),
    3,
  );
  assert.equal(graph.nodes[0].family, undefined);
});
test("editorial families give discrete and arithmetic domains mathematical homes", () => {
  for (const domain of ["Words", "Combinatorics"])
    assert.equal(familyFor({ domain }).id, "discrete");
  for (const domain of ["Constants", "PrimeGaps", "ArithSums"])
    assert.equal(familyFor({ domain }).id, "numbers");
  assert.equal(familyFor({ domain: "UnmappedFutureDomain" }).id, "foundations");
});
test("focus retains admitted import lineage across a family filter", () => {
  const model = createPublicModel(graph);
  const view = viewFor(model, { family: "observers", selected: "B" });
  assert.deepEqual(
    view.nodes.map((n) => n.id),
    ["A", "B"],
  );
  assert.equal(view.edges[0].source, "A");
  assert.equal(view.edges[0].target, "B");
});
test("open modules never become research questions without an authored dossier", () => {
  const model = createPublicModel(graph);
  assert.equal(viewFor(model, { mode: "frontier" }).nodes.length, 0);
});
test("research shows closed foundations and transitive proof prerequisites, not unrelated tooling or affinity", () => {
  const model = createPublicModel({
    ...graph,
    nodes: [
      ...graph.nodes,
      { id: "base", kind: "truth", state: "closed" },
      { id: "PaperGenerator", kind: "truth", state: "open" },
    ],
    edges: [
      ...graph.edges,
      { source: "base", target: "A", layer: "truth-dependency" },
    ],
  });
  const snapshot = {
    schema_version: "pages-library-snapshot.v1",
    truth_release_digest: "sha256:release",
    atlas_graph_digest: "graph",
    graph: { source_snapshot: graph.source_snapshot },
    problems: [
      {
        slug: "first-question",
        title: "First question",
        triage: "wall",
        motivation_gids: ["B", "missing"],
      },
      {
        slug: "second-question",
        title: "Second question",
        triage: "theorem",
        motivation_gids: ["C"],
      },
    ],
  };
  const research = researchIndex(
    model,
    snapshot,
    "graph",
    graph.source_snapshot,
  );
  assert.deepEqual(research.problems.get("first-question").missing, [
    "missing",
  ]);
  assert.deepEqual(
    viewFor(model, {
      mode: "frontier",
      research,
      problem: "first-question",
    }).nodes.map((n) => n.id),
    ["A", "B", "base"],
  );
  assert.deepEqual(
    viewFor(model, {
      mode: "frontier",
      research,
      problem: "second-question",
    }).nodes.map((n) => n.id),
    ["C"],
  );
  assert.equal(model.byId.get("C").state, "closed");
  assert.deepEqual(
    viewFor(model, { mode: "frontier", research }).nodes.map((n) => n.id),
    ["A", "B", "base", "C"],
  );
  const focus = viewFor(model, { mode: "frontier", research, selected: "B" });
  assert.ok(
    !focus.nodes.some((n) => n.id === "doc"),
    "Explicit selection cannot introduce document or affinity nodes",
  );
  for (const invalid of [
    { ...snapshot, truth_release_digest: "another" },
    { ...snapshot, atlas_graph_digest: "another" },
    { ...snapshot, graph: { source_snapshot: { source_commit: "another" } } },
    { ...snapshot, problems: [...snapshot.problems, snapshot.problems[0]] },
  ])
    assert.throws(() =>
      researchIndex(model, invalid, "graph", graph.source_snapshot),
    );
});
test("search can find concepts absent from the current family and exact ids rank first", () => {
  const model = createPublicModel(graph);
  assert.equal(searchNodes(model, "b")[0].id, "B");
  assert.equal(searchNodes(model, "quantum").length, 2);
  assert.equal(searchNodes(model, "no such concept").length, 0);
});
test("layout is finite, deterministic, and does not mutate proof data", () => {
  const model = createPublicModel(graph);
  const before = JSON.stringify(graph);
  const first = computeLayout(model);
  const second = computeLayout(model);
  assert.deepEqual(first, second);
  assert.equal(Object.keys(first).length, 4);
  assert.ok(
    Object.values(first).every((p) => Object.values(p).every(Number.isFinite)),
  );
  assert.equal(JSON.stringify(graph), before);
});

test("selection preserves surrounding context and allows explicit isolation", () => {
  const model = createPublicModel({
    ...graph,
    nodes: [
      ...graph.nodes,
      { id: "unrelated", kind: "truth", domain: "Other" },
    ],
  });
  assert.ok(
    viewFor(model, { selected: "A" }).nodes.some((n) => n.id === "unrelated"),
  );
  assert.ok(
    !viewFor(model, { selected: "A", context: false }).nodes.some(
      (n) => n.id === "unrelated",
    ),
  );
  const proofOnly = viewFor(model, {
    selected: "A",
    context: false,
    types: ["proof"],
  });
  assert.deepEqual(
    proofOnly.nodes.map((n) => n.id),
    ["A", "B"],
  );
  assert.ok(proofOnly.edges.every((e) => e.category === "proof"));
});

test("full lineage includes every ancestor and consequence without hop or count truncation", () => {
  const nodes = Array.from({ length: 130 }, (_, i) => ({
    id: `n${i}`,
    kind: "truth",
    domain: "Quantum",
  }));
  const edges = nodes.slice(1).map((n, i) => ({
    source: `n${i}`,
    target: n.id,
    layer: "truth-dependency",
  }));
  const model = createPublicModel({ nodes, edges });
  const full = viewFor(model, { selected: "n65", context: false });
  assert.equal(full.nodes.length, 130);
  assert.equal(full.edges.length, 129);
  const direct = viewFor(model, {
    selected: "n65",
    context: false,
    depth: "1",
  });
  assert.equal(direct.nodes.length, 3);
  const two = viewFor(model, { selected: "n65", context: false, depth: "2" });
  assert.equal(two.nodes.length, 5);
});

test("document and affinity edges never become proof prerequisites, even if mislabeled certified", () => {
  const model = createPublicModel({
    ...graph,
    edges: graph.edges.map((e) => ({ ...e, status: "certified" })),
  });
  assert.deepEqual([...model.parents.get("A")], []);
  assert.deepEqual([...model.parents.get("C")], []);
});
test("published graph bytes, release binding, and edge closure are verified", async () => {
  const text = JSON.stringify(graph);
  const manifest = {
    schema_version: "pages-atlas-manifest.v1",
    truth_release_digest: "sha256:release",
    atlas_graph_digest: await digest(text),
  };
  assert.deepEqual(await verifyGraph(text, manifest, digest), graph);
  await assert.rejects(verifyGraph(text, {...manifest,source_commit:"a".repeat(40)},digest), /different source identities/);
  await assert.rejects(verifyGraph(text + " ", manifest, digest), /digest/);
  await assert.rejects(
    verifyGraph(text, { ...manifest, truth_release_digest: "other" }, digest),
    /different releases/,
  );
  const broken = JSON.stringify({
    ...graph,
    edges: [{ source: "A", target: "missing" }],
  });
  await assert.rejects(
    verifyGraph(
      broken,
      { ...manifest, atlas_graph_digest: await digest(broken) },
      digest,
    ),
    /missing concept/,
  );
});
