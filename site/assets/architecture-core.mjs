import { archiveFetch } from "./archive-fetch.mjs?v=archive-storage-v1";

export const METRICS = Object.freeze({
  reach: "Downstream support",
  direct: "Direct reuse",
  coverage: "Domain coverage",
});
export const PROFILE = "module-architecture-v1";
export const SNAPSHOT_SCHEMA = "pages-architecture-snapshot.v1";
export const HISTORY_SCHEMA = "pages-architecture-history.v1";
const DIGEST = /^sha256:[a-f0-9]{64}$/;
const compare = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const endpoint = (value) => (typeof value === "object" ? value.id : value);

// Reuse the published Topology counters; domain distributions are a Pages summary.
export function analyzeArchitecture(graph, { validatePublished = true } = {}) {
  const nodes = graph.nodes
    .filter((n) => n.kind === "truth")
    .slice()
    .sort((a, b) => compare(a.id, b.id));
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const children = new Map(nodes.map((n) => [n.id, new Set()]));
  const parents = new Map(nodes.map((n) => [n.id, new Set()]));
  for (const edge of graph.edges) {
    if (
      ![
        "truth-dependency",
        "module-import",
        "frozen-prerequisite",
        "dependency",
      ].includes(edge.layer || "dependency")
    )
      continue;
    if (["advisory", "proposed"].includes(edge.status)) continue;
    const a = endpoint(edge.source),
      b = endpoint(edge.target);
    if (byId.has(a) && byId.has(b)) {
      children.get(a).add(b);
      parents.get(b).add(a);
    }
  }
  const pending = new Map(nodes.map((n) => [n.id, parents.get(n.id).size]));
  const order = nodes.filter((n) => pending.get(n.id) === 0).map((n) => n.id);
  const depths = new Map(nodes.map((n) => [n.id, 0]));
  for (let i = 0; i < order.length; i++)
    for (const child of children.get(order[i])) {
      depths.set(child, Math.max(depths.get(child), depths.get(order[i]) + 1));
      pending.set(child, pending.get(child) - 1);
      if (pending.get(child) === 0) order.push(child);
    }
  if (order.length !== nodes.length)
    throw new Error("Architecture requires an acyclic dependency graph.");
  const descendants = new Map();
  for (const id of order.slice().reverse()) {
    const set = new Set();
    for (const child of children.get(id)) {
      set.add(child);
      for (const next of descendants.get(child)) set.add(next);
    }
    descendants.set(id, set);
  }
  const metrics = new Map();
  for (const node of nodes) {
    const reach = descendants.get(node.id).size,
      direct = children.get(node.id).size,
      depth = depths.get(node.id);
    for (const [field, expected] of [
      ["descendant_count", reach],
      ["out_degree", direct],
      ["true_depth", depth],
    ]) {
      if (validatePublished && node[field] !== undefined && node[field] !== expected)
        throw new Error(
          `Published Topology ${field} disagrees with dependency graph: ${node.id}`,
        );
    }
    const distribution = new Map();
    for (const id of descendants.get(node.id)) {
      const domain = byId.get(id).domain || "Unclassified";
      distribution.set(domain, (distribution.get(domain) || 0) + 1);
    }
    const domains = [...distribution].sort(
      (a, b) => b[1] - a[1] || compare(a[0], b[0]),
    );
    metrics.set(node.id, {
      direct,
      reach,
      depth,
      coverage: domains.length,
      domains,
      share: nodes.length > 1 ? reach / (nodes.length - 1) : 0,
    });
  }
  return {
    metrics,
    descendants,
    children,
    parents,
    nodeCount: nodes.length,
    domainCount: new Set(nodes.map((n) => n.domain || "Unclassified")).size,
  };
}

// Filtered-view counters are independent of the full certified source counters.
// Call analyzeArchitecture(sourceGraph) before this view-specific recomputation.
export function mathematicalArchitecture(model) {
  return analyzeArchitecture({ nodes: model.nodes, edges: model.edges }, { validatePublished: false });
}

export function rankedNodes(nodes, architecture, metric = "reach") {
  if (!Object.hasOwn(METRICS, metric))
    throw new Error("Unknown architecture metric.");
  return nodes
    .filter((n) => architecture.metrics.has(n.id))
    .slice()
    .sort(
      (a, b) =>
        architecture.metrics.get(b.id)[metric] -
          architecture.metrics.get(a.id)[metric] || compare(a.id, b.id),
    );
}

export function snapshotFromGraph(graph, graphDigest) {
  if (
    !DIGEST.test(graphDigest) ||
    !DIGEST.test(graph.source_snapshot?.truth_release_digest)
  )
    throw new Error(
      "Architecture snapshot requires exact release and graph digests.",
    );
  const architecture = analyzeArchitecture(graph);
  const source = graph.source_snapshot;
  return {
    schema_version: SNAPSHOT_SCHEMA,
    profile: PROFILE,
    granularity: "module-import",
    truth_release_digest: source.truth_release_digest,
    atlas_graph_digest: graphDigest,
    source_commit: source.source_commit || null,
    topology_algorithm: source.topology_algorithm || null,
    algorithm_profile_digest: source.algorithm_profile_digest || null,
    topology_atlas_profile_digest: source.topology_atlas_profile_digest || null,
    domain_count: architecture.domainCount,
    dependency_edges: [...architecture.children].flatMap(([id, children]) =>
      [...children].sort(compare).map((child) => [id, child]),
    ),
    nodes: graph.nodes
      .filter((n) => n.kind === "truth")
      .slice()
      .sort((a, b) => compare(a.id, b.id))
      .map((n) => ({
        id: n.id,
        title: n.human_title || n.title || n.id,
        domain: n.domain || "Unclassified",
        status: n.status || n.state || "Unspecified",
        role: n.structural_role || null,
        ...architecture.metrics.get(n.id),
      })),
  };
}

// Recompute archived dependencies with a single queue of node positions.
// The history viewer never needs all modules' descendant sets at once.
function checkDependencies(nodes, edges, positions) {
  if (!Array.isArray(edges))
    throw new Error("Invalid archived dependencies.");
  const children = Array.from({ length: nodes.length }, () => []);
  const depths = new Float64Array(nodes.length);
  for (const edge of edges) {
    if (!Array.isArray(edge) || edge.length !== 2)
      throw new Error("Invalid archived dependency endpoint.");
    const source = positions.get(edge[0]), target = positions.get(edge[1]);
    if (source === undefined || target === undefined || source === target)
      throw new Error("Invalid archived dependency endpoint.");
    children[source].push(target);
    // Each root must have depth zero and every other depth must be one
    // plus the greatest parent depth. This also rules out directed cycles.
    depths[target] = Math.max(depths[target], nodes[source].depth + 1);
  }
  if (nodes.some((node, i) => node.depth !== depths[i] || node.direct !== children[i].length))
    throw new Error("Archived dependencies disagree with metrics.");
  const domains = new Map();
  const group = nodes.map(node => {
    const name = node.domain || "Unclassified";
    if (!domains.has(name)) domains.set(name, domains.size);
    return domains.get(name);
  });
  const seen = new Uint32Array(nodes.length);
  const covered = new Uint32Array(domains.size);
  const queue = new Uint32Array(nodes.length);
  for (let i = 0; i < nodes.length; i++) {
    const node = nodes[i], mark = i + 1;
    let reach = 0, coverage = 0;
    for (const child of children[i]) {
      if (seen[child] === mark)
        throw new Error("Invalid archived dependency endpoint.");
      seen[child] = mark;
      queue[reach++] = child;
    }
    for (let cursor = 0; cursor < reach; cursor++) {
      const next = queue[cursor], domain = group[next];
      if (covered[domain] !== mark) {
        covered[domain] = mark;
        coverage++;
      }
      for (const child of children[next]) {
        if (seen[child] === mark) continue;
        seen[child] = mark;
        queue[reach++] = child;
      }
    }
    if (node.reach !== reach || node.coverage !== coverage ||
        (node.out_degree !== undefined && node.out_degree !== node.direct) ||
        (node.descendant_count !== undefined && node.descendant_count !== reach) ||
        (node.true_depth !== undefined && node.true_depth !== node.depth))
      throw new Error("Archived dependencies disagree with metrics.");
  }
}

export function validateSnapshot(snapshot) {
  if (
    snapshot.schema_version !== SNAPSHOT_SCHEMA ||
    snapshot.profile !== PROFILE ||
    snapshot.granularity !== "module-import" ||
    !DIGEST.test(snapshot.truth_release_digest) ||
    !DIGEST.test(snapshot.atlas_graph_digest) ||
    !Array.isArray(snapshot.nodes)
  )
    throw new Error("Invalid architecture snapshot.");
  const ids = new Map();
  const domains = new Set();
  for (const node of snapshot.nodes) {
    if (
      typeof node.id !== "string" ||
      !node.id ||
      ids.has(node.id) ||
      typeof node.title !== "string" ||
      typeof node.domain !== "string"
    )
      throw new Error("Invalid architecture node identity.");
    ids.set(node.id, ids.size);
    domains.add(node.domain);
    for (const key of ["direct", "reach", "coverage", "depth"])
      if (!Number.isSafeInteger(node[key]) || node[key] < 0)
        throw new Error("Invalid architecture metric.");
    if (
      node.direct > node.reach ||
      node.reach >= snapshot.nodes.length ||
      !Number.isFinite(node.share) ||
      Math.abs(
        node.share -
          (snapshot.nodes.length > 1
            ? node.reach / (snapshot.nodes.length - 1)
            : 0),
      ) > 1e-12
    )
      throw new Error("Inconsistent architecture reach.");
    if (!Array.isArray(node.domains) || node.domains.length !== node.coverage)
      throw new Error("Inconsistent domain distribution.");
    // Most modules cover zero or one domain. Only larger distributions
    // need a set to reject duplicate names.
    const names = node.coverage > 1 ? new Set() : null;
    let total = 0;
    for (const pair of node.domains) {
      if (typeof pair?.[0] !== "string" || names?.has(pair[0]) ||
          !Number.isSafeInteger(pair[1]) || pair[1] <= 0)
        throw new Error("Inconsistent domain distribution.");
      names?.add(pair[0]);
      total += pair[1];
    }
    if (total !== node.reach)
      throw new Error("Inconsistent domain distribution.");
  }
  if (snapshot.domain_count !== domains.size)
    throw new Error("Inconsistent domain count.");
  if (snapshot.dependency_edges !== undefined)
    checkDependencies(snapshot.nodes, snapshot.dependency_edges, ids);
  return snapshot;
}

export function validateHistory(index, currentRelease) {
  if (
    index.schema_version !== HISTORY_SCHEMA ||
    !Array.isArray(index.entries) ||
    !index.entries.length ||
    !DIGEST.test(index.current_truth_release_digest) ||
    (currentRelease && index.current_truth_release_digest !== currentRelease)
  )
    throw new Error("Architecture history does not bind this release.");
  const seen = new Set();
  for (const entry of index.entries) {
    if (
      !DIGEST.test(entry.digest) ||
      !DIGEST.test(entry.truth_release_digest) ||
      !DIGEST.test(entry.atlas_graph_digest) ||
      entry.path !== `data/architecture/${entry.digest.slice(7)}.json` ||
      seen.has(entry.digest)
    )
      throw new Error("Invalid architecture history entry.");
    seen.add(entry.digest);
  }
  if (
    index.entries.at(-1).truth_release_digest !==
    index.current_truth_release_digest
  )
    throw new Error("Architecture history must end at the current release.");
  return index;
}

export function comparisonKey(snapshot) {
  return JSON.stringify([
    snapshot.profile,
    snapshot.granularity,
    snapshot.topology_algorithm,
    snapshot.algorithm_profile_digest,
    snapshot.topology_atlas_profile_digest,
  ]);
}

export function trajectory(snapshots, id) {
  return snapshots.map((snapshot, index) => {
    const node = snapshot.nodes.find((n) => n.id === id) || null;
    const previous = index
      ? snapshots[index - 1].nodes.find((n) => n.id === id)
      : null;
    const comparable = Boolean(
      index && comparisonKey(snapshot) === comparisonKey(snapshots[index - 1]),
    );
    return {
      index,
      release: snapshot.truth_release_digest,
      graph: snapshot.atlas_graph_digest,
      node,
      comparable,
      event: !index
        ? node
          ? "Baseline"
          : "Absent"
        : !comparable
          ? "Analysis changed"
          : node && !previous
            ? "Appeared"
            : !node && previous
              ? "Retired"
              : !node
                ? "Absent"
                : "Retained",
      reachDelta:
        comparable && node && previous ? node.reach - previous.reach : null,
      shareDelta:
        comparable && node && previous ? node.share - previous.share : null,
    };
  });
}

export async function sha256(input) {
  return (
    "sha256:" +
    [
      ...new Uint8Array(
        await globalThis.crypto.subtle.digest(
          "SHA-256",
          typeof input === "string" ? new TextEncoder().encode(input) : input,
        ),
      ),
    ]
      .map((b) => b.toString(16).padStart(2, "0"))
      .join("")
  );
}

// Some browsers hash large buffers on the calling thread. Overlap that work
// with parsing earlier observations. Keep the original bytes until verified so
// a blocked or interrupted worker can always fall back to the same Web Crypto
// operation without a second download.
function historyDigests() {
  let worker;
  const pending = new Map();
  function stop(error) {
    worker?.terminate();
    worker = null;
    for (const {bytes, resolve, reject} of pending.values()) {
      if (error) reject(error);
      else resolve(sha256(bytes));
    }
    pending.clear();
  }
  if (typeof Worker === "function") {
    try {
      worker = new Worker(new URL("./architecture-digest-worker.mjs", import.meta.url), {type: "module"});
      worker.onerror = event => {
        event.preventDefault();
        stop();
      };
      worker.onmessageerror = () => stop();
      worker.onmessage = ({data}) => {
        const task = pending.get(data?.position);
        if (!task || typeof data.digest !== "string" || !DIGEST.test(data.digest)) return stop();
        pending.delete(data.position);
        task.resolve(data.digest);
      };
    } catch {
      stop();
    }
  }
  return {
    digest(bytes, position) {
      if (!worker) return sha256(bytes);
      return new Promise((resolve, reject) => {
        pending.set(position, {bytes, resolve, reject});
        try {
          worker.postMessage({bytes, position});
        } catch {
          stop();
        }
      });
    },
    stop,
  };
}

// The full history repeats millions of immutable labels, distributions and
// import pairs. Share only equal values within a single verified history.
// Release-specific counters (including the normalized share) stay separate.
function historyPool() {
  const labels = new Map(), distributions = new Map(), imports = new Map();
  function reuse(table, key, value) {
    const existing = table.get(key);
    if (existing !== undefined) return existing;
    // A consumer cannot edit another observation through a shared pair.
    if (Array.isArray(value)) {
      for (const pair of value) if (Array.isArray(pair)) Object.freeze(pair);
      Object.freeze(value);
    }
    table.set(key, value);
    return value;
  }
  return snapshot => {
    for (const node of snapshot.nodes) {
      node.id = reuse(labels, node.id, node.id);
      node.title = reuse(labels, node.title, node.title);
      node.domain = reuse(labels, node.domain, node.domain);
      node.domains = reuse(distributions, JSON.stringify(node.domains), node.domains);
    }
    const edges = snapshot.dependency_edges;
    if (!edges) return;
    for (let i = 0; i < edges.length; i++) {
      const [from, to] = edges[i];
      let targets = imports.get(from);
      if (!targets) {
        targets = new Map();
        imports.set(from, targets);
      }
      edges[i] = reuse(targets, to, edges[i]);
    }
  };
}

export async function loadHistory(base, currentRelease, currentGraphDigest, { limit = null, compare = null } = {}) {
  if (limit !== null && (!Number.isSafeInteger(limit) || limit < 1))
    throw new Error("Invalid history window.");
  const response = await fetch(
    new URL("data/architecture-history.v1.json", base),
    { cache: "no-store" },
  );
  if (response.status === 404) return [];
  if (!response.ok)
    throw new Error(`Architecture history HTTP ${response.status}`);
  const index = validateHistory(await response.json(), currentRelease);
  if (
    currentGraphDigest &&
    index.entries.at(-1).atlas_graph_digest !== currentGraphDigest
  )
    throw new Error("Architecture history uses a different Atlas graph.");
  let entries = limit === null ? index.entries : index.entries.slice(-limit);
  if (compare) {
    const entry = index.entries.find(item => item.truth_release_digest === compare.truth_release_digest &&
      item.atlas_graph_digest === compare.atlas_graph_digest);
    if (!entry) throw new Error("Architecture comparison snapshot unavailable.");
    entries = [entry, index.entries.at(-1)];
  }
  const snapshots = new Array(entries.length);
  const controller = new AbortController();
  const share = entries.length > 2 ? historyPool() : null;
  const digests = entries.length > 2 ? historyDigests() : null;
  let next = 0;
  let failure;
  // Keep eight reads occupied without waiting for the slowest item in a batch.
  // Store by archive position and join every reader before returning or failing.
  async function readSnapshots() {
    while (!failure && next < entries.length) {
      const position = next++;
      const entry = entries[position];
      try {
        const file = await archiveFetch(base, entry.path, { signal: controller.signal });
        if (!file.ok) throw new Error(`Architecture snapshot HTTP ${file.status}`);
        const bytes = await file.arrayBuffer();
        if (failure) return;
        const digest = await (digests ? digests.digest(bytes, position) : sha256(bytes));
        if (failure) return;
        if (digest !== entry.digest)
          throw new Error("Architecture snapshot digest mismatch.");
        const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
        const snapshot = validateSnapshot(JSON.parse(text));
        if (
          snapshot.truth_release_digest !== entry.truth_release_digest ||
          snapshot.atlas_graph_digest !== entry.atlas_graph_digest
        )
          throw new Error("Architecture snapshot release mismatch.");
        share?.(snapshot);
        snapshots[position] = snapshot;
      } catch (error) {
        if (!failure) {
          failure = error;
          controller.abort();
          digests?.stop(error);
        }
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(8, entries.length) }, readSnapshots));
  digests?.stop();
  if (failure) throw failure;
  return snapshots;
}
