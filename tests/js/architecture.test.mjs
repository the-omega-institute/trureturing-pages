import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, readFile, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  HISTORY_SCHEMA,
  analyzeArchitecture,
  rankedNodes,
  snapshotFromGraph,
  validateSnapshot,
  validateHistory,
  trajectory,
  sha256,
  loadHistory,
} from "../../site/assets/architecture-core.mjs";
import { buildHistory } from "../../tools/build_architecture_history.mjs";
import {
  createPublicModel,
  architectureLayout,
  computeLayout,
} from "../../site/assets/atlas-public-core.mjs";

const digest = (char) => "sha256:" + char.repeat(64);
function graph(release = "a") {
  return {
    source_snapshot: {
      truth_release_digest: digest(release),
      source_commit: "1".repeat(40),
      topology_algorithm: "Topology/1",
      algorithm_profile_digest: digest("f"),
    },
    nodes: [
      { id: "A", kind: "truth", domain: "Digit", human_title: "Foundation" },
      { id: "B", kind: "truth", domain: "Fourier" },
      { id: "C", kind: "truth", domain: "Quantum" },
      { id: "D", kind: "truth", domain: "Quantum" },
      { id: "doc", kind: "blueprint", domain: "Words" },
    ],
    edges: [
      { source: "A", target: "B", layer: "truth-dependency" },
      { source: "A", target: "C", layer: "truth-dependency" },
      { source: "B", target: "D", layer: "truth-dependency" },
      { source: "C", target: "D", layer: "truth-dependency" },
      { source: "A", target: "C", layer: "truth-dependency" },
      { source: "D", target: "A", layer: "structural-affinity" },
      { source: "doc", target: "A", layer: "blueprint-truth-anchor" },
    ],
  };
}
test("architecture counts unique downstream modules through a diamond and excludes affinity/documents", () => {
  const g = graph(),
    before = JSON.stringify(g),
    a = analyzeArchitecture(g);
  assert.deepEqual(a.metrics.get("A"), {
    direct: 2,
    reach: 3,
    coverage: 2,
    depth: 0,
    share: 1,
    domains: [
      ["Quantum", 2],
      ["Fourier", 1],
    ],
  });
  assert.equal(a.metrics.get("D").depth, 2);
  assert.equal(a.metrics.has("doc"), false);
  assert.equal(rankedNodes(g.nodes, a)[0].id, "A");
  assert.equal(JSON.stringify(g), before);
});
test("cycle and inconsistent published Topology counters fail closed", () => {
  const cycle = graph();
  cycle.edges.push({ source: "D", target: "A", layer: "truth-dependency" });
  assert.throws(() => analyzeArchitecture(cycle), /acyclic/);
  const bad = graph();
  bad.nodes[0].descendant_count = 4;
  assert.throws(() => analyzeArchitecture(bad), /disagrees/);
});
test("architecture layout retains family identity and has a strict dependency depth axis", () => {
  const g = graph(),
    model = createPublicModel(g),
    structure = computeLayout(model),
    layout = architectureLayout(model, structure);
  assert.equal(layout.A.x, structure.A.x);
  for (const edge of model.edges)
    assert.ok(layout[edge.source].y > layout[edge.target].y);
  assert.ok(
    Object.values(layout).every((p) => Object.values(p).every(Number.isFinite)),
  );
  assert.deepEqual(layout, architectureLayout(model, structure));
});
test("snapshots are deterministic, validate domain totals and do not include camera state", () => {
  const g = graph(),
    snapshot = snapshotFromGraph(g, digest("b"));
  assert.equal(validateSnapshot(snapshot), snapshot);
  assert.deepEqual(
    snapshotFromGraph(
      {
        ...g,
        nodes: g.nodes.slice().reverse(),
        edges: g.edges.slice().reverse(),
      },
      digest("b"),
    ),
    snapshot,
  );
  const bad = structuredClone(snapshot);
  bad.nodes[0].domains[0][1] = 100;
  assert.throws(() => validateSnapshot(bad), /distribution/);
  assert.equal(JSON.stringify(snapshot).includes('"x"'), false);
});
test("history verifies counters independently of node ordering and repeated paths", () => {
  const source = graph();
  // The direct A -> D shortcut must not count D twice or shorten its depth.
  source.edges.push({ source: "A", target: "D", layer: "module-import" });
  const snapshot = snapshotFromGraph(source, digest("b"));
  snapshot.nodes.reverse();
  snapshot.dependency_edges.reverse();
  const original = structuredClone(snapshot);
  assert.equal(validateSnapshot(snapshot), snapshot);
  assert.deepEqual(snapshot, original);
  for (const alter of [
    (a, d) => { d.depth = 1; },
    (a, d) => { d.depth = 2 ** 32 + 2; },
    a => { a.direct--; },
    a => { a.coverage = 1; a.domains = [["Quantum", 3]]; },
    a => { a.out_degree = 0; },
    a => { a.descendant_count = 0; },
    a => { a.true_depth = 1; },
  ]) {
    const bad = structuredClone(snapshot);
    alter(bad.nodes.find(n => n.id === "A"), bad.nodes.find(n => n.id === "D"));
    assert.throws(() => validateSnapshot(bad), /metrics/);
  }
  const legacy = structuredClone(snapshot);
  delete legacy.dependency_edges;
  assert.equal(validateSnapshot(legacy), legacy);
});

test("history validates empty, single and multiple domain distributions", () => {
  const snapshot = snapshotFromGraph(graph(), digest("b"));
  for (const [id, domains] of [
    ["A", [["Quantum", 2], ["Quantum", 1]]],
    ["A", [["Quantum", 1], ["Digit", 1]]],
    ["A", [["Quantum", 3], ["Digit", 0]]],
    ["B", [[null, 1]]],
    ["B", [["Quantum", 0.5]]],
    ["B", [null]],
    ["D", [["Quantum", 1]]],
  ]) {
    const bad = structuredClone(snapshot);
    bad.nodes.find(node => node.id === id).domains = domains;
    assert.throws(() => validateSnapshot(bad), /distribution/);
  }
  snapshot.domain_count++;
  assert.throws(() => validateSnapshot(snapshot), /domain count/);
});

test("history retains exact release values when reusing repeated imports and labels", async t => {
  const snapshots = [], files = new Map(), entries = [];
  for (const release of ["a", "b", "c"]) {
    const value = graph(release);
    if (release !== "a") value.nodes.push({id: "E", kind: "truth", domain: "Digit"});
    if (release === "c") {
      value.nodes[0].human_title = "A different title";
      value.edges.push({source:"D",target:"E",layer:"module-import"});
    }
    const snapshot = snapshotFromGraph(value, await sha256(JSON.stringify(value)));
    const text = JSON.stringify(snapshot), key = await sha256(text);
    const path = `data/architecture/${key.slice(7)}.json`;
    snapshots.push(snapshot);
    files.set("/" + path, text);
    entries.push({path, digest:key, truth_release_digest:snapshot.truth_release_digest,
      atlas_graph_digest:snapshot.atlas_graph_digest});
  }
  const index = {schema_version:"pages-architecture-history.v1",current_truth_release_digest:digest("c"),entries};
  t.mock.method(globalThis, "fetch", async url => {
    if (url.pathname.endsWith("pages-archive-locations.v1.json")) return new Response("", {status:404});
    return url.pathname.endsWith("architecture-history.v1.json") ? Response.json(index) : new Response(files.get(url.pathname));
  });
  const result = await loadHistory("https://history.test/", digest("c"), entries.at(-1).atlas_graph_digest);
  assert.deepEqual(result, snapshots);
  assert.equal(result[0].nodes[0].domains, result[1].nodes[0].domains);
  assert.equal(result[0].dependency_edges[0], result[2].dependency_edges[0]);
  assert.throws(() => { result[0].nodes[0].domains[0][1]++; }, TypeError);
  assert.throws(() => { result[0].dependency_edges[0][0] = "other"; }, TypeError);
  assert.notEqual(result[0].nodes[0].share, result[1].nodes[0].share);
  assert.notEqual(result[1].nodes[0].domains, result[2].nodes[0].domains);
  files.set("/" + entries[1].path, "\uFEFF" + files.get("/" + entries[1].path));
  await assert.rejects(loadHistory("https://history.test/", digest("c")), /digest mismatch/);
});
test("trajectory separates absolute growth from normalized support, absence and analysis changes", () => {
  const first = snapshotFromGraph(graph(), digest("b"));
  const secondGraph = graph("c");
  secondGraph.nodes.push({ id: "E", kind: "truth", domain: "Fourier" });
  const second = snapshotFromGraph(secondGraph, digest("c"));
  const retiredGraph = graph("d");
  retiredGraph.nodes = retiredGraph.nodes.filter((n) => n.id !== "A");
  retiredGraph.edges = retiredGraph.edges.filter(
    (e) => e.source !== "A" && e.target !== "A",
  );
  const retired = snapshotFromGraph(retiredGraph, digest("d"));
  const changed = { ...second, topology_algorithm: "Topology/2" };
  const points = trajectory([first, second, retired, changed], "A");
  assert.equal(points[0].reachDelta, null);
  assert.equal(points[1].reachDelta, 0);
  assert.equal(points[1].shareDelta, -0.25);
  assert.equal(points[2].event, "Retired");
  assert.equal(points[2].node, null);
  assert.equal(points[3].event, "Analysis changed");
  assert.equal(points[3].reachDelta, null);
  assert.equal(trajectory([retired, first], "A")[1].event, "Appeared");
});
test("archive persists observations, is idempotent and rejects corruption or rollback", async () => {
  const root = await mkdtemp(join(tmpdir(), "architecture-history-"));
  const graphPath = join(root, "graph.json"),
    manifestPath = join(root, "manifest.json"),
    output = join(root, "site");
  async function input(g) {
    const text = JSON.stringify(g);
    await writeFile(graphPath, text);
    await writeFile(
      manifestPath,
      JSON.stringify({
        schema_version: "pages-atlas-manifest.v1",
        atlas_graph_digest: await sha256(text),
        truth_release_digest: g.source_snapshot.truth_release_digest,
      }),
    );
  }
  try {
    await input(graph());
    const first = await buildHistory({ graphPath, manifestPath, output });
    assert.equal(first.entries.length, 1);
    assert.deepEqual(
      await buildHistory({ graphPath, manifestPath, output }),
      first,
    );
    await input(graph("b"));
    const second = await buildHistory({ graphPath, manifestPath, output });
    assert.equal(second.entries.length, 2);
    assert.deepEqual(second.entries[0], first.entries[0]);
    await input(graph());
    await assert.rejects(
      buildHistory({ graphPath, manifestPath, output }),
      /older/,
    );
    const unsafe = structuredClone(second);
    unsafe.entries[0].path = "../outside.json";
    assert.throws(() => validateHistory(unsafe), /entry/);
    await writeFile(join(output, first.entries[0].path), "{}");
    await assert.rejects(
      buildHistory({ graphPath, manifestPath, output }),
      /hash mismatch/,
    );
    assert.equal(
      JSON.parse(
        await readFile(join(output, "data/architecture-history.v1.json")),
      ).entries.length,
      2,
    );
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
test("a clean deployment preserves exact remote snapshots before appending its release", async () => {
  const root = await mkdtemp(join(tmpdir(), "architecture-preserve-"));
  const originalFetch = globalThis.fetch;
  try {
    const oldGraph = graph(),
      oldGraphText = JSON.stringify(oldGraph);
    const oldSnapshot = snapshotFromGraph(oldGraph, await sha256(oldGraphText));
    const oldText = JSON.stringify(oldSnapshot) + "\n",
      oldDigest = await sha256(oldText);
    const entry = {
      path: `data/architecture/${oldDigest.slice(7)}.json`,
      digest: oldDigest,
      truth_release_digest: oldSnapshot.truth_release_digest,
      atlas_graph_digest: oldSnapshot.atlas_graph_digest,
    };
    const index = {
      schema_version: "pages-architecture-history.v1",
      current_truth_release_digest: oldSnapshot.truth_release_digest,
      entries: [entry],
    };
    const current = graph("b"),
      text = JSON.stringify(current);
    const graphPath = join(root, "graph.json"),
      manifestPath = join(root, "manifest.json"),
      output = join(root, "fresh-site");
    await writeFile(graphPath, text);
    await writeFile(
      manifestPath,
      JSON.stringify({
        schema_version: "pages-atlas-manifest.v1",
        atlas_graph_digest: await sha256(text),
        truth_release_digest: current.source_snapshot.truth_release_digest,
      }),
    );
    globalThis.fetch = async (url) => {
      if (url.pathname === "/pages/data/architecture-history.v1.json")
        return new Response(JSON.stringify(index));
      assert.equal(url.pathname, `/pages/${entry.path}`);
      return new Response(oldText);
    };
    const next = await buildHistory({
      graphPath,
      manifestPath,
      output,
      previousUrl: "https://example.test/pages/",
      readRemote: async (base, path) => {
        const response = await globalThis.fetch(new URL(path, base));
        return { status: response.status, body: await response.text() };
      },
    });
    assert.equal(next.entries.length, 2);
    assert.deepEqual(next.entries[0], entry);
    assert.equal(await readFile(join(output, entry.path), "utf8"), oldText);
    assert.equal(
      next.current_truth_release_digest,
      current.source_snapshot.truth_release_digest,
    );
  } finally {
    globalThis.fetch = originalFetch;
    await rm(root, { recursive: true, force: true });
  }
});

test("remote archive errors cannot silently reset evolution history", async () => {
  const root = await mkdtemp(join(tmpdir(), "architecture-network-"));
  const originalFetch = globalThis.fetch;
  try {
    const text = JSON.stringify(graph());
    const graphPath = join(root, "graph.json"),
      manifestPath = join(root, "manifest.json");
    await writeFile(graphPath, text);
    await writeFile(
      manifestPath,
      JSON.stringify({
        schema_version: "pages-atlas-manifest.v1",
        atlas_graph_digest: await sha256(text),
        truth_release_digest: digest("a"),
      }),
    );
    globalThis.fetch = async () => new Response("Unavailable", { status: 503 });
    await assert.rejects(
      buildHistory({
        graphPath,
        manifestPath,
        output: root,
        previousUrl: "https://example.test/",
        readRemote: async (base, path) => {
          const response = await globalThis.fetch(new URL(path, base));
          return { status: response.status, body: await response.text() };
        },
      }),
      /refusing to erase/,
    );
    globalThis.fetch = async () => new Response("Missing", { status: 404 });
    assert.equal(
      (
        await buildHistory({
          graphPath,
          manifestPath,
          output: root,
          previousUrl: "https://example.test/",
          readRemote: async (base, path) => {
            const response = await globalThis.fetch(new URL(path, base));
            return { status: response.status, body: await response.text() };
          },
        })
      ).entries.length,
      1,
    );
  } finally {
    globalThis.fetch = originalFetch;
    await rm(root, { recursive: true, force: true });
  }
});

test('a requested history window reads only its snapshots and still verifies digests and release bindings', async t => {
  const entries=[],files=new Map();
  for (const release of ['a','b','c','d']) {
    const value=graph(release),snapshot=snapshotFromGraph(value,await sha256(JSON.stringify(value)));
    const text=JSON.stringify(snapshot),key=await sha256(text),path=`data/architecture/${key.slice(7)}.json`;
    entries.push({path,digest:key,truth_release_digest:snapshot.truth_release_digest,atlas_graph_digest:snapshot.atlas_graph_digest});files.set('/'+path,text);
  }
  const index={schema_version:'pages-architecture-history.v1',current_truth_release_digest:entries.at(-1).truth_release_digest,entries};
  const requested=[];let corrupt=false;
  t.mock.method(globalThis,'fetch',async url=>{
    if(url.pathname.endsWith('pages-archive-locations.v1.json'))return new Response('Missing',{status:404});
    requested.push(url.pathname);
    return url.pathname.endsWith('architecture-history.v1.json')?Response.json(index):new Response(corrupt?'{}':files.get(url.pathname));
  });
  const snapshots=await loadHistory('https://example.test/',index.current_truth_release_digest,entries.at(-1).atlas_graph_digest,{limit:2});
  assert.deepEqual(snapshots.map(s=>s.truth_release_digest),entries.slice(-2).map(e=>e.truth_release_digest));
  assert.equal(requested.length,3);
  assert.ok(!requested.includes('/'+entries[0].path));
  corrupt=true;
  await assert.rejects(loadHistory('https://example.test/',index.current_truth_release_digest,entries.at(-1).atlas_graph_digest,{limit:2}),/digest mismatch/);
});

test('full history refills bounded reads before a slow snapshot finishes and preserves archive order', async t => {
  const entries=[],files=new Map();
  for (const release of '012345678') {
    const value=graph(release),snapshot=snapshotFromGraph(value,await sha256(JSON.stringify(value)));
    const text=JSON.stringify(snapshot),key=await sha256(text),path=`data/architecture/${key.slice(7)}.json`;
    entries.push({path,digest:key,truth_release_digest:snapshot.truth_release_digest,atlas_graph_digest:snapshot.atlas_graph_digest});
    files.set('/'+path,text);
  }
  const index={schema_version:'pages-architecture-history.v1',current_truth_release_digest:entries.at(-1).truth_release_digest,entries};
  let active=0,peak=0,corrupt=false,firstFinished=false,refilledBeforeFirst=false;
  let releaseFirst;
  const firstRead=new Promise(resolve=>{releaseFirst=resolve;});
  const fallback=setTimeout(releaseFirst,1000);
  t.after(()=>clearTimeout(fallback));
  const requested=[];
  t.mock.method(globalThis,'fetch',async url=>{
    if(url.pathname.endsWith('pages-archive-locations.v1.json'))return new Response('Missing',{status:404});
    if(url.pathname.endsWith('architecture-history.v1.json'))return Response.json(index);
    requested.push(url.pathname);peak=Math.max(peak,++active);
    const position=entries.findIndex(entry=>'/'+entry.path===url.pathname);
    if(position===8&&!firstFinished){refilledBeforeFirst=true;releaseFirst();}
    if(!corrupt&&position===0)await firstRead;
    else await new Promise(resolve=>setTimeout(resolve,corrupt?(position===0?0:20):5));
    if(position===0)firstFinished=true;
    active--;
    return new Response(corrupt&&position===0?'{}':files.get(url.pathname));
  });
  const snapshots=await loadHistory('https://example.test/',index.current_truth_release_digest,entries.at(-1).atlas_graph_digest);
  assert.deepEqual(snapshots.map(s=>s.truth_release_digest),entries.map(e=>e.truth_release_digest));
  assert.equal(new Set(requested).size,entries.length);
  assert.equal(peak,8,`unexpected concurrent reads: ${peak}`);
  assert.equal(refilledBeforeFirst,true,'A slow first snapshot must not leave the other read slots idle');
  requested.length=0;corrupt=true;
  await assert.rejects(loadHistory('https://example.test/',index.current_truth_release_digest,entries.at(-1).atlas_graph_digest),/digest mismatch/);
  assert.equal(requested.length,8);
});

test('a corrupt history snapshot cancels outstanding reads and returns its original verification error', async t => {
  const entries=[],files=new Map();
  for(const release of '0123456789ab') {
    const value=graph(release),snapshot=snapshotFromGraph(value,await sha256(JSON.stringify(value)));
    const text=JSON.stringify(snapshot),key=await sha256(text),path=`data/architecture/${key.slice(7)}.json`;
    entries.push({path,digest:key,truth_release_digest:snapshot.truth_release_digest,atlas_graph_digest:snapshot.atlas_graph_digest});
    files.set('/'+path,text);
  }
  const index={schema_version:'pages-architecture-history.v1',current_truth_release_digest:entries.at(-1).truth_release_digest,entries};
  const requested=[],cancelled=[];
  t.mock.method(globalThis,'fetch',async(url,{signal}={})=>{
    if(url.pathname.endsWith('pages-archive-locations.v1.json'))return new Response('Missing',{status:404});
    if(url.pathname.endsWith('architecture-history.v1.json'))return Response.json(index);
    const position=entries.findIndex(entry=>'/'+entry.path===url.pathname);
    requested.push(position);
    if(position===0)return new Response('{}');
    await new Promise((resolve,reject)=>{
      signal.addEventListener('abort',()=>{
        cancelled.push(position);
        reject(signal.reason);
      },{once:true});
    });
    return new Response(files.get(url.pathname));
  });
  await assert.rejects(loadHistory('https://example.test/',index.current_truth_release_digest,entries.at(-1).atlas_graph_digest),/digest mismatch/);
  assert.deepEqual(requested,[0,1,2,3,4,5,6,7]);
  assert.deepEqual(cancelled.sort(),[1,2,3,4,5,6,7]);
});

test("full history verifies out-of-order worker results and recovers blocked hashing locally", async t => {
  const files = new Map(), entries = [], snapshots = [];
  for (const release of "abc") {
    const value = graph(release);
    const snapshot = snapshotFromGraph(value, await sha256(JSON.stringify(value)));
    const text = JSON.stringify(snapshot), key = await sha256(text);
    const path = `data/architecture/${key.slice(7)}.json`;
    entries.push({path, digest:key, truth_release_digest:snapshot.truth_release_digest,
      atlas_graph_digest:snapshot.atlas_graph_digest});
    snapshots.push(snapshot);
    files.set("/" + path, text);
  }
  const base = "https://worker.test/";
  const index = {schema_version:HISTORY_SCHEMA, current_truth_release_digest:digest("c"), entries};
  let mode, reads = 0, started = 0, terminated = 0;
  const original = Object.getOwnPropertyDescriptor(globalThis, "Worker");
  t.after(() => {
    if (original) Object.defineProperty(globalThis, "Worker", original);
    else delete globalThis.Worker;
  });
  class DigestWorker {
    tasks = [];
    constructor() {
      if (mode === "blocked") throw new Error("Worker not allowed");
      started++;
    }
    postMessage(task) {
      if (mode === "send") throw new Error("Cannot clone message");
      this.tasks.push(task);
      if (this.tasks.length !== 3) return;
      queueMicrotask(async () => {
        if (mode === "crash") return this.onerror({preventDefault() {}});
        if (mode === "unreadable") return this.onmessageerror();
        if (mode === "invalid") return this.onmessage({data:{position:0, digest:null}});
        if (mode === "unknown") return this.onmessage({data:{position:8, digest:digest("d")}});
        if (mode === "mismatch") return this.onmessage({data:{position:1, digest:digest("d")}});
        for (const {bytes, position} of this.tasks.reverse())
          this.onmessage({data:{position, digest:await sha256(bytes)}});
      });
    }
    terminate() { terminated++; }
  }
  Object.defineProperty(globalThis, "Worker", {value:DigestWorker, configurable:true});
  t.mock.method(globalThis, "fetch", async url => {
    if (url.pathname.endsWith("pages-archive-locations.v1.json")) return new Response("", {status:404});
    if (url.pathname.endsWith("architecture-history.v1.json")) return Response.json(index);
    reads++;
    return new Response(files.get(url.pathname));
  });
  const read = options => loadHistory(base, digest("c"), entries.at(-1).atlas_graph_digest, options);
  assert.deepEqual(await read({limit:2}), snapshots.slice(-2));
  assert.equal(started, 0);
  for (mode of ["reverse", "blocked", "send", "crash", "unreadable", "invalid", "unknown", "mismatch"]) {
    reads = 0;
    if (mode === "mismatch") await assert.rejects(read(), /digest mismatch/);
    else assert.deepEqual(await read(), snapshots, mode);
    assert.equal(reads, 3);
    assert.equal(terminated, started);
  }
  assert.equal(started, 7);
  mode = "crash";
  files.set("/" + entries[1].path, "{}");
  await assert.rejects(read(), /digest mismatch/);
  assert.equal(terminated, started);
});
