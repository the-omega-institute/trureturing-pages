import { fibonacci, hasFormula, sourceUrl, viewHash, searchIndex, findModules, queryTerms } from "./atlas-discovery.mjs";
import { reconcileRenderGraph } from "./atlas-render-state.mjs";
import {installGrowth} from "./atlas-growth.mjs?v=compare-v1";
import { fitOverview } from "./atlas-camera.mjs";
import { reuseBands } from "./atlas-reuse.mjs";
import { flowParents, flowLineages, readFlowLayout } from "./atlas-flow-layout.mjs";
import { importGeometry } from "./atlas-import-geometry.mjs";
import { theoryModel, documentPositions, directedPath, LEGACY_ROUTE_ANCHORS } from "./atlas-theory-core.mjs?v=spatial-v1";
import { ready as localeReady, t } from "./i18n.mjs";
import { omegaOnlyAxiomFree, strictOmegaMeasurement } from "./atlas-admission.mjs?v=strict-omega-v1";
import {
  FAMILIES,
  createPublicModel,
  endpoint,
  familyFor,
  neighborhood,
  title,
  viewFor,
  architectureLayout,
} from "./atlas-public-core.mjs?v=lean-admission-v2";
import {
  METRICS,
  mathematicalArchitecture,
  rankedNodes,
  snapshotFromGraph,
  loadHistory,
} from "./architecture-core.mjs?v=archive-storage-v1";
import {
  metricFacts,
  domainDistribution,
  evolutionPanel,
} from "./architecture-ui.mjs";
import { loadResearch } from "./atlas-research-core.mjs?v=archive-storage-v1";
import { appendRecentResults } from "./atlas-results.mjs";
import { loadStartup } from "./atlas-startup.mjs?v=strict-omega-v1";
import {
  structuralScaffold,
  focusRole,
  ROLE_COLORS,
  relationBundles,
  researchMarkers,
  visualLevel,
} from "./atlas-visual-core.mjs";
import { addedTopics, loadReleaseHighlights } from "./atlas-changes.mjs";

const $ = (selector) => document.querySelector(selector);
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;
const state = {
  graph: null,
  graphDigest: null,
  model: null,
  positions: null,
  renderer: null,
  family: null,
  selected: null,
  mode: "theory",
  theory: null,
  branches: null,
  branch: null,
  reuseFocus: null,
  palette: "fields",
  reuseBands: [],
  flowPrimary: null,
  renderData: null,
  topologyRevision: 0,
  bundleCache: null,
  importCache: null,
  overlayClickTime: 0,
  modeTimings: [],
  isolatedNodes: [],
  component: null,
  theoryPositions: null,
  tab: "overview",
  neighbors: new Set(),
  hover: null,
  rotating: false,
  cameraNodes: null,
  // A click starts with a readable local neighborhood. Full lineage and the
  // complete graph remain available through the relationship controls.
  depth: "1",
  types: [...globalThis.TrureturingRelations.TYPES],
  context: false,
  related: null,
  metric: "reach",
  architecture: null,
  structurePositions: null,
  architecturePositions: null,
  history: [],
  historyError: null,
  research: null,
  researchError: null,
  problem: null,
  startup: null,
  loadDetails: null,
  detailReady: new Set(),
  detailLoading: new Set(),
  detailErrors: new Map(),
  lensIndex: null,
  scaffold: null,
  viewHistory: [],
  bundle: null,
  bundles: [],
  showBundles: true,
  layers: null,
  layerError: null,
  bundlesVisible: false,
  dragging: false,
  historyLoaded: false,
  changes: null,
  changeError: null,
  showChanges: false,
  changesPanel: false,
  lod: "overview",
  nodeResolution: 7,
};
const icon = (name) => {
  const el = document.createElement("i");
  el.dataset.lucide = name;
  return el;
};
const el = (tag, className, text) => {
  const item = document.createElement(tag);
  if (className) item.className = className;
  if (text !== undefined) item.textContent = text;
  return item;
};
const action = (label, className, handler) => {
  const item = el("button", className, label);
  item.type = "button";
  item.addEventListener("click", handler);
  return item;
};
const icons = () => window.lucide?.createIcons();
const format = (n) => n.toLocaleString("en-US");
// Reuse the introduction that is readable while the graph loads.
const atlasIntroduction = document.querySelector(".atlas-introduction").cloneNode(true);
let currentNodes = [];
let familyLabels = [];
let nodeLabels = [];
let resizeObserver;
let renderIdleTimer;
function wakeRenderer(settleMs = 800) {
  if (!state.renderer) return;
  state.renderer.resumeAnimation();
  clearTimeout(renderIdleTimer);
  renderIdleTimer = setTimeout(() => {
    if (!state.selected && !state.rotating && !state.dragging) state.renderer.pauseAnimation();
  }, settleMs);
}
let wikiMap = null;
let sceneLabels = [];
function reuseBand(id) {
  const reach = state.architecture.metrics.get(id)?.reach || 0;
  return state.reuseBands.find(band => reach >= band.min);
}
function flowEdge(edge) {
  return state.flowPrimary.get(endpoint(edge.target)) === endpoint(edge.source);
}
function reuseMatches(id) {
  return !state.reuseFocus || reuseBand(id).id === state.reuseFocus;
}
function inBranch(id) {
  return !state.branch || state.branches.groups.find(group=>group.id===state.branch)?.members.has(id);
}
function renderGraphLegend() {
  const root = $("#dag-legend");
  root.replaceChildren();
  root.hidden = state.mode !== "theory";
  if (root.hidden) return;
  root.classList.toggle("is-selection", Boolean(state.selected));
  if (state.selected) {
    root.append(el("p", "dag-legend-title", t("Knowledge connections")));
    const roles = el("div", "dag-role-key");
    for (const [shade, label] of [[ROLE_COLORS.selected, "Selected module"], [ROLE_COLORS.upstream, "Prerequisites"], [ROLE_COLORS.downstream, "Built on this"]]) {
      const item = el("span", "", t(label));
      item.style.setProperty("--legend-color", shade); roles.append(item);
    }
    root.append(roles); return;
  }
  const switcher = el("div", "palette-switch");
  for (const [value, label] of [["fields","Fields"],["reuse","Reuse"]]) {
    const button = action(t(label), "", () => {
      state.palette = value;
      state.reuseFocus = null;
      renderGraph();
    });
    button.setAttribute("aria-pressed", String(state.palette === value));
    switcher.append(button);
  }
  root.append(switcher);
  if (state.palette === "fields") {
    const fields = el("div", "field-key");
    for (const family of state.model.families) {
      const button = action("", "", () => setFamily(family.id));
      button.style.setProperty("--legend-color", family.color);
      button.title = t(family.name) + " · " + format(family.nodes.length);
      button.setAttribute("aria-label", button.title);
      button.append(el("span","dag-legend-swatch"), el("span","field-name",t(family.name)));
      fields.append(button);
    }
    root.append(fields);
    return;
  }
  const header = el("div", "dag-legend-header");
  header.append(el("p", "dag-legend-title", t("Depended on by")));
  const reset = action(t("Show all"), "dag-legend-reset", () => setReuseFocus(null));
  reset.hidden = !state.reuseFocus; header.append(reset);
  const description = el("p", "dag-legend-description", t("Ranges follow this library's reuse distribution"));
  description.title = t("Direct and indirect dependents. Positive counts are split at the median, 90th and 99th percentiles; zero is separate.");
  root.append(header, description);
  const bands = el("div", "dag-legend-bands");
  for (const band of state.reuseBands) {
    const count = currentNodes.filter(node => reuseBand(node.id).id === band.id && inBranch(node.id)).length;
    const button = action("", "dag-legend-band", () => setReuseFocus(state.reuseFocus === band.id ? null : band.id));
    button.dataset.reuseBand = band.id;
    button.style.setProperty("--legend-color", band.color);
    button.setAttribute("aria-pressed", String(state.reuseFocus === band.id));
    button.setAttribute("aria-label", t("Highlight {0} modules depended on by {1} others", format(count), band.label));
    button.title = button.getAttribute("aria-label");
    button.disabled = !count;
    button.append(el("span", "dag-legend-swatch"), el("strong", "", band.label), el("small", "", format(count)));
    bands.append(button);
  }
  const lines = el("div", "dag-legend-lines");
  for (const [label, path] of [["Dependency chain", "M1 10 Q14 -1 28 8"], ["Cross connections", "M1 10 Q14 -12 28 10"]]) {
    const item = el("span"), svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 30 14"); svg.setAttribute("aria-hidden", "true");
    const curve = document.createElementNS("http://www.w3.org/2000/svg", "path"); curve.setAttribute("d", path); svg.append(curve);
    item.append(svg, el("span", "", t(label))); lines.append(item);
  }
  root.append(bands, lines, el("p", "dag-legend-hint", t(state.reuseFocus ? "Click again to restore the whole graph" : "Click a color to highlight its knowledge")));
}
function setReuseFocus(id) {
  if (state.reuseFocus === id) return;
  rememberView(); state.reuseFocus = id; state.hover = null;
  stopRotation(); renderGraph();
}

function color(node) {
  if (state.selected)
    return ROLE_COLORS[
      focusRole(node.id, state.selected, state.related, state.model)
    ];
  if (state.mode === "theory" && !inBranch(node.id)) return "#15232e";
  if (state.showChanges && state.changes?.added.has(node.id)) return "#9aefc0";
  if (state.showChanges && state.changes?.changed.has(node.id))
    return "#efb27e";
  if (state.mode === "theory") {
    if (state.palette === "fields") return familyFor(node).color;
    return reuseMatches(node.id) ? reuseBand(node.id).color : "#162530";
  }
  if (
    state.bundle &&
    !state.bundles.find((b) => b.key === state.bundle)?.ids.has(node.id)
  )
    return "#253036";
  if (node.kind !== "truth") return "#82b5e0";
  return state.research?.byNode.has(node.id)
    ? "#fff1ad"
    : familyFor(node).color;
}
function edgeColor(edge) {
  const from = endpoint(edge.source),
    to = endpoint(edge.target);
  if (
    !state.selected &&
    state.showChanges &&
    state.changes?.edgesAdded.has(JSON.stringify([from, to]))
  )
    return "#9aefc0";
  if (state.selected) {
    if (!state.related?.edgeIds.has(edge.relationId)) return "#1e292f";
    if (edge.category !== "proof")
      return {
        affinity: "#d7a0ca",
        document: "#82b5e0",
        advisory: "#e5c26c",
        authored: "#a7b5c1",
      }[edge.category];
    if (to === state.selected) return "#efc66e";
    if (from === state.selected) return "#6ad7c8";
    return state.related.upstream.has(from) && state.related.upstream.has(to)
      ? "#cbaa65"
      : "#61b3a5";
  }
  if (state.mode !== "dependency" && state.hover && (from === state.hover || to === state.hover)) return to === state.hover ? "#f4cb7d" : "#8ff2da";
  if (state.mode === "theory" && state.branch) {
    const a = inBranch(from);
    const b = inBranch(to);
    if (!a && !b) return "rgba(49, 75, 93, 0.045)";
    if (!a || !b) return "rgba(85, 130, 153, 0.12)";
  }
  if (state.reuseFocus && state.mode === "theory") {
    if (!reuseMatches(from) && !reuseMatches(to)) return "rgba(49, 75, 93, 0.025)";
    return reuseBand(reuseMatches(from) ? from : to).color;
  }
  if (state.mode === "theory") return flowEdge(edge)
    ? `rgba(112, 166, 185, ${state.architecture.metrics.get(to)?.reach > 5 ? .55 : .24})` : "rgba(68, 113, 144, 0.10)";
  const a = state.model.byId.get(from),
    b = state.model.byId.get(to);
  return a.family === b.family ? familyFor(a).color : "#71818b";
}
function edgeWidth(edge) {
  if (state.mode !== "dependency" && state.hover && (endpoint(edge.source) === state.hover || endpoint(edge.target) === state.hover)) return 2;
  if (state.mode === "theory" && !state.selected) {
    if (state.reuseFocus) return reuseMatches(endpoint(edge.source)) || reuseMatches(endpoint(edge.target)) ? 1.35 : 0.32;
    return flowEdge(edge) ? 1.35 : 0.32;
  }
  if (state.selected)
    return state.related?.edgeIds.has(edge.relationId)
      ? edge.category === "proof"
        ? state.mode === "dependency" ? 0.95 : 1.6
        : 0.48
      : 0.1;
  return state.mode === "dependency"
    ? 0.58
    : state.scaffold.spine.has(edge.relationId)
      ? 0.72
      : 0.16;
}
function nativeEdgeWidth(edge) {
  return batchedImports() && !(state.hover && [endpoint(edge.source),endpoint(edge.target)].includes(state.hover)) ? 0 : edgeWidth(edge);
}
function nativeCurve(edge) {
  if (state.mode === "theory")
    return batchedImports() && !(state.hover && [endpoint(edge.source),endpoint(edge.target)].includes(state.hover)) ? 0 : importGeometry(edge, state.positions, flowEdge(edge)).curvature;
  return edge.category === "affinity" ? .12 : edge.category === "document" ? .04 : 0;
}
function nodeSize(node) {
  if (state.mode === "theory" && !state.selected) return 1.2 + Math.min(70, Math.log2(1 + state.architecture.metrics.get(node.id).reach) ** 2 * .75);
  if (state.mode === "dependency" && state.architecture.metrics.has(node.id)) {
    const value = state.architecture.metrics.get(node.id)[state.metric];
    return (
      3 + Math.log2(1 + value) ** 2 * 3 + (node.id === state.selected ? 55 : 0)
    );
  }
  if (node.id === state.selected) return 60;
  const degree =
    state.model.parents.get(node.id).size +
    state.model.children.get(node.id).size;
  return (
    5 +
    Math.min(46, state.scaffold.score(node.id) * 2.8) +
    (state.research?.byNode.has(node.id) ? 8 : 0) +
    Math.min(8, degree)
  );
}
function stopRotation() {
  state.rotating = false;
  if (state.renderer) state.renderer.controls().autoRotate = false;
  $("#rotate-camera").setAttribute("aria-pressed", "false");
}
function syncUrl() {
  const path = new URL("./", location.href).pathname + viewHash(state);
  if (location.pathname + location.search + location.hash !== path)
    history.replaceState(null, "", path);
}
function setMode(mode) {
  if (mode === "frontier") { openQuestions(); return; }
  if (!["theory", "structure", "dependency"].includes(mode)) return;
  if (!state.model || state.mode === mode) return;
  const started = performance.now();
  state.branch = null;
  if (mode !== "theory") state.reuseFocus = null;
  state.hover = null;
  state.mode = mode;
  state.family = null;
  state.component = null;
  state.bundle = null;
  state.changesPanel = false;
  state.positions =
    mode === "theory"
      ? state.theoryPositions
      : mode === "dependency"
        ? state.architecturePositions
        : state.structurePositions;
  stopRotation();
  renderGraph();
  renderWiki();
  frameNodes(
    state.selected
      ? [...state.neighbors].map((id) => state.model.byId.get(id))
      : overviewNodes(),
  );
  state.modeTimings.push({mode, handlerMs: Math.round(performance.now() - started)});
  if (state.modeTimings.length > 12) state.modeTimings.shift();
}
function setFamily(id) {
  if (!state.model) return;
  state.branch = null;
  state.hover = null;
  state.family = id;
  state.changesPanel = false;
  state.bundle = null;
  state.selected = null;
  state.neighbors.clear();
  state.mode = "structure";
  state.problem = null;
  state.positions = state.structurePositions;
  stopRotation();
  renderGraph();
  renderWiki();
  frameNodes(currentNodes);
}
function selectNode(id, tab) {
  if (!state.model?.byId.has(id)) {
    state.admissionNotice = "This module has no supported published declaration evidence and is outside the mathematical view.";
    renderWiki();
    return;
  }
  state.admissionNotice = null;
  rememberView();
  state.bundle = null;
  const node = state.model.byId.get(id);
  if (state.mode === "theory") state.branch ||= state.branches.byNode.get(id)?.id || null;
  const wasVisible = currentNodes.some((n) => n.id === id);
  state.selected = id;
  state.tab = ["overview", "connections", "architecture"].includes(tab) ? tab :
    state.mode === "dependency" && node.kind === "truth"
      ? "architecture"
      : "overview";
  if (!wasVisible) {
    if (["theory", "dependency"].includes(state.mode)) { state.family = null; state.component = null; }
    else state.family = node.family;
    if (!["dependency", "theory"].includes(state.mode)) {
      state.mode = "structure";
      state.positions = state.structurePositions;
    }
  }
  stopRotation();
  $("#search-results").hidden = true;
  $("#concept-query").setAttribute("aria-expanded", "false");
  renderGraph();
  renderWiki();
  focusSelection();
  $("#back-to-all").hidden = false;
  $("#view-caption").textContent =
    `${state.neighbors.size} related nodes / ${state.related.edges.length} relations`;
}
function rememberView() {
  if (!state.renderer) return;
  state.viewHistory.push({
    family: state.family,
    selected: state.selected,
    problem: state.problem,
    mode: state.mode,
    branch: state.branch,
    reuseFocus: state.reuseFocus,
    component: state.component,
    tab: state.tab,
    context: state.context,
    depth: state.depth,
    bundle: state.bundle,
    changesPanel: state.changesPanel,
    types: [...state.types],
    cameraNodes: state.cameraNodes,
    camera: state.renderer.camera().position.clone(),
    target: state.renderer.controls().target.clone(),
  });
  if (state.viewHistory.length > 12) state.viewHistory.shift();
  $("#previous-view").disabled = false;
}
function previousView() {
  const previous = state.viewHistory.pop();
  if (!previous) return;
  const { camera, target, ...settings } = previous;
  Object.assign(state, settings);
  state.positions =
    state.mode === "theory"
      ? state.theoryPositions
      : state.mode === "dependency"
        ? state.architecturePositions
        : state.structurePositions;
  stopRotation();
  renderGraph();
  renderWiki();
  state.renderer.cameraPosition(camera, target, reducedMotion ? 0 : 550);
  $("#previous-view").disabled = !state.viewHistory.length;
}
function focusSelection() {
  const direct = [...neighborhood(state.model, state.selected)]
    .filter(id => state.neighbors.has(id));
  frameNodes([state.selected, ...direct].map(id => state.model.byId.get(id)), 290);
}
function renderSelectionSummary() {
  const root = $("#selection-summary");
  root.hidden = !state.selected;
  root.replaceChildren();
  if (!state.selected) return;
  root.append(el("strong", "", title(state.model.byId.get(state.selected))));
  const facts = el("div", "selection-facts");
  for (const [role, label, count] of [
    ["upstream", "foundations", state.related.upstream.size],
    ["downstream", "consequences", state.related.downstream.size],
    [
      "document",
      "documents",
      [...state.neighbors].filter(
        (id) => state.model.byId.get(id)?.kind !== "truth",
      ).length,
    ],
  ]) {
    const fact = el("span", "", `${count} ${label}`);
    fact.style.color = ROLE_COLORS[role];
    facts.append(fact);
  }
  root.append(facts);
  root.append(el("small", "selection-mode", state.context
    ? t("Showing this module in the full graph")
    : t("Showing direct prerequisites and dependents")));
}
function arrowLength(edge) {
  if (edge.category !== "proof") return 0;
  if (
    state.showChanges &&
    state.changes?.edgesAdded.has(
      JSON.stringify([endpoint(edge.source), endpoint(edge.target)]),
    )
  )
    return 3;
  return state.selected &&
    (endpoint(edge.source) === state.selected ||
      endpoint(edge.target) === state.selected)
    ? 5
    : state.mode === "dependency"
      ? 2.4
    : state.hover && [endpoint(edge.source), endpoint(edge.target)].includes(state.hover)
      ? 5
    : state.selected ? 3 : 0;
}
function particles(edge) {
  if (state.mode === "dependency" && !state.selected) return 0;
  return !reducedMotion &&
    (state.selected || state.hover) &&
    edge.category === "proof" &&
    (endpoint(edge.source) === (state.selected || state.hover) ||
      endpoint(edge.target) === (state.selected || state.hover))
    ? 2
    : 0;
}
function renderGraph() {
  wakeRenderer();
  document.body.classList.toggle(
    "architecture-mode",
    state.mode === "dependency",
  );
  document.body.classList.toggle("theory-mode", state.mode === "theory");
  $("#theory-guide").hidden = state.mode !== "theory" || Boolean(state.selected || state.component);
  $("#dag-navigation").hidden = state.mode !== "theory" || Boolean(state.selected);
  if (state.mode === "theory") renderCameraScope();
  const view = viewFor(state.model, state);
  state.related = view.related;
  state.neighbors = view.related?.ids || new Set();
  currentNodes = view.nodes;
  const reconciled = reconcileRenderGraph(state.renderData, view, state.positions);
  state.renderData = reconciled.data;
  if (reconciled.topologyChanged) {
    state.topologyRevision++;
    state.renderer.graphData(reconciled.data);
  } else if (reconciled.positionsChanged) {
    // Fixed coordinates change between the three views. Reheat one
    // zero-tick frame to apply them while retaining all node and link meshes.
    state.renderer.d3ReheatSimulation();
  }
  state.renderer
    .nodeVisibility(Boolean(state.selected))
    .enablePointerInteraction(Boolean(state.selected))
    .nodeRelSize(state.mode === "theory" ? 1.7 : 1.35)
    .nodeColor(color)
    .linkOpacity(state.selected ? 0.85 : state.mode === "theory" ? 0.72 : 0.36)
    .nodeVal(nodeSize)
    .linkColor(edgeColor)
    .linkWidth(nativeEdgeWidth)
    .linkCurvature(nativeCurve)
    .linkCurveRotation(edge => state.mode === "theory" ? importGeometry(edge, state.positions, flowEdge(edge)).rotation : 0)
    .linkDirectionalArrowLength(arrowLength)
    .linkDirectionalParticles(particles)
    .linkVisibility(linkVisible);
  document
    .querySelectorAll("[data-mode]")
    .forEach((b) =>
      b.setAttribute("aria-pressed", String(b.dataset.mode === state.mode)),
    );
  $("#back-to-all").hidden = !state.family && !state.selected && !state.component;
  $("#back-to-all").replaceChildren(icon("arrow-left"), document.createTextNode(t(state.branch ? "Back to branch" : state.mode === "theory" ? "Theory overview" : "All concepts")));
  $("#architecture-controls").hidden = state.mode !== "dependency";
  $("#research-edge-key").hidden = state.mode !== "frontier";
  const family = FAMILIES.find((f) => f.id === state.family);
  $("#view-caption").textContent =
    `${family?.name || "All concept families"} / ${format(view.nodes.length)} concepts`;
  if (state.mode === "frontier") {
    const count = state.problem ? 1 : state.research?.problems.size || 0;
    $("#view-caption").textContent = state.researchError
      ? "Research catalog unavailable"
      : `${count} research questions / ${format(view.nodes.length)} foundations & prerequisites`;
  }
  if (!view.nodes.length)
    $("#view-caption").textContent = state.researchError
      ? "Research catalog unavailable"
      : state.problem
        ? "No released foundations for this question"
        : "No released research foundations";
  if (state.mode === "frontier" && !state.research && !state.researchError)
    $("#view-caption").textContent = "Loading research catalog...";
  if (state.mode === "theory")
    $("#view-caption").textContent = t("Prerequisite module") + " → " + t("Dependent module");
  if (state.mode === "dependency")
    $("#view-caption").textContent =
      `${METRICS[state.metric]} / module dependencies / ${format(view.nodes.length)} nodes`;
  document.querySelectorAll("[data-edge-key]").forEach((item) => {
    item.hidden =
      !state.selected || !state.types.includes(item.dataset.edgeKey);
  });
  renderSelectionSummary();
  renderExplorePath();
  renderGraphLegend();
  rebuildScene(view.edges);
  buildLabels();
  syncUrl();
}
function batchedImports() {
  return Boolean(state.layers && !state.selected);
}
function linkVisible(edge) {
  if (!state.selected) return false;
  if (state.mode !== "structure") return true;
  if (!state.bundlesVisible || edge.category !== "proof") return true;
  const a = state.model.byId.get(endpoint(edge.source)),
    b = state.model.byId.get(endpoint(edge.target));
  return a.family === b.family || `${a.family}:${b.family}` === state.bundle;
}
function updateVisualLevel() {
  if (!state.renderer) return;
  const level = visualLevel(
    state.renderer
      .camera()
      .position.distanceTo(state.renderer.controls().target),
    Boolean(state.selected),
  );
  const resolution = currentNodes.length > 2000 || level === "overview" ? 7 : 12;
  if (resolution !== state.nodeResolution) {
    state.nodeResolution = resolution;
    state.renderer.nodeResolution(resolution);
  }
  if (level !== state.lod) {
    state.lod = level;
    updateLabels();
  }
  if (!state.layers) return;
  state.layers.updateCamera();
  const visible =
    state.showBundles &&
    state.mode === "structure" &&
    !state.selected &&
    !state.dragging &&
    !state.showChanges &&
    state.renderer
      .camera()
      .position.distanceTo(state.renderer.controls().target) > 700;
  state.layers.setBundlesVisible(visible);
  if (visible !== state.bundlesVisible) {
    state.bundlesVisible = visible;
    state.renderer.linkVisibility(linkVisible);
  }
}
function rebuildScene(edges = viewFor(state.model, state).edges) {
  if (!state.layers) return;
  $("#scene-tooltip").hidden = true;
  const markers = researchMarkers(
    state.research,
    state.positions,
    state.problem,
  );
  const descriptors = [];
  const batched = batchedImports();
  state.layers.rebuildNodes(currentNodes, state.positions, color,
    node => (state.mode === "theory" ? 1.7 : 1.35) * Math.cbrt(nodeSize(node)), !state.selected);
  const importCache = state.importCache;
  if (!importCache || importCache.enabled !== batched || importCache.positions !== state.positions || importCache.revision !== state.topologyRevision || importCache.branch !== state.branch || importCache.reuseFocus !== state.reuseFocus || importCache.mode !== state.mode || importCache.changes !== state.changes || importCache.showChanges !== state.showChanges) {
    state.layers.rebuildImports(edges, state.positions, edgeColor, edgeWidth, batched, flowEdge, state.mode === 'theory');
    state.importCache = {enabled:batched,positions:state.positions,revision:state.topologyRevision,branch:state.branch,reuseFocus:state.reuseFocus,mode:state.mode,changes:state.changes,showChanges:state.showChanges};
  }
  state.renderer.linkVisibility(linkVisible);
  if (state.mode === "structure") {
    const cache = state.bundleCache;
    if (!cache || cache.revision !== state.topologyRevision || cache.positions !== state.positions || cache.bundle !== state.bundle) {
      state.bundleCache = { revision: state.topologyRevision, positions: state.positions, bundle: state.bundle,
        descriptors: state.layers.rebuildBundles(relationBundles(state.model, edges), state.positions, FAMILIES, state.bundle) };
    }
    descriptors.push(...state.bundleCache.descriptors);
  } else state.layers.setBundlesVisible(false);
  descriptors.push(...state.layers.rebuildResearch(markers, state.positions, state.mode === "frontier"));
  state.layers.rebuildChanges(
    state.changes,
    state.positions,
    new Set(currentNodes.map((n) => n.id)),
    state.showChanges,
  );
  state.layers.rebuildFocus(
    state.selected ? state.positions[state.selected] : null,
  );
  state.layers.rebuildLandmarks([]);
  $("#scene-labels").replaceChildren();
  sceneLabels = descriptors.filter(item => item.type === "research").map((item) => {
    const isResearch = item.type === "research";
    const label = action(
      isResearch ? item.title : `${format(item.count)} links`,
      isResearch ? "research-marker-label" : "bundle-label",
      () => (isResearch ? selectProblem(item.key) : selectBundle(item.key)),
    );
    label.dataset.sceneKind = item.type;
    label.dataset.sceneKey = item.key;
    label.title = `${item.title}: ${item.count} ${isResearch ? "released foundations" : "module imports"}`;
    if (isResearch)
      label.append(el("small", "", "Research target / proposed route"));
    label.setAttribute("aria-label", label.title);
    $("#scene-labels").append(label);
    return { ...item, label };
  });
  updateVisualLevel();
  wakeRenderer();
}
function selectBundle(key) {
  if (!state.bundles.some((b) => b.key === key)) return;
  rememberView();
  state.bundle = key;
  state.changesPanel = false;
  state.family = null;
  state.selected = null;
  state.problem = null;
  state.mode = "structure";
  state.positions = state.structurePositions;
  stopRotation();
  renderGraph();
  renderWiki();
  frameNodes(
    [...state.bundles.find((b) => b.key === key).ids].map((id) =>
      state.model.byId.get(id),
    ),
    380,
  );
}
function renderBundle(root) {
  const bundle = state.bundles.find((b) => b.key === state.bundle);
  const from = FAMILIES.find((f) => f.id === bundle.source),
    to = FAMILIES.find((f) => f.id === bundle.target);
  root.append(
    el("p", "eyebrow", "CROSS-FAMILY DEPENDENCIES"),
    el("h2", "", from.name),
    el(
      "p",
      "wiki-intro",
      `to ${to.name} / ${bundle.edges.length} module imports`,
    ),
  );
  const list = el("div", "bundle-relations");
  for (const edge of bundle.edges) {
    const row = el("div", "bundle-relation");
    row.append(
      nodeButton(state.model.byId.get(edge.source), "Foundation"),
      icon("arrow-down"),
      nodeButton(state.model.byId.get(edge.target), "Consequence"),
    );
    list.append(row);
  }
  root.append(list);
}
function renderCameraScope() {
  const count = state.cameraNodes ?? state.theory.components[0].ids.length;
  const all = count === state.theory.nodes.length;
  $("#camera-scope").textContent = all ? t("Full graph · {0} modules", format(count)) : t("Camera · {0} modules", format(count));
  $("#fit-all").hidden = all || Boolean(state.component);
}
function overviewNodes() {
  if (state.branch) return state.branches.groups.find(group => group.id === state.branch).ids.map(id => state.model.byId.get(id));
  return state.mode === "theory" && !state.component
    ? state.theory.components[0].ids.map(id => state.model.byId.get(id)) : currentNodes;
}
function frameNodes(nodes, minimumSpan = 0, anchor = null) {
  wakeRenderer();
  if (!nodes.length) return;
  if (state.mode === "theory" && !state.selected) {
    state.cameraNodes = nodes.length;
    renderCameraScope();
  }
  const points = nodes.map((n) => state.positions[n.id]);
  if (state.mode === "theory" && !state.selected && !anchor) {
    const members = new Set(nodes.map(node => node.id));
    for (const edge of state.model.edges) if (members.has(endpoint(edge.source)) && members.has(endpoint(edge.target)))
      points.push(importGeometry(edge, state.positions, flowEdge(edge)).point(.5));
  }
  if (state.mode === "frontier" && !state.selected)
    points.push(
      ...researchMarkers(state.research, state.positions, state.problem).map(
        (item) => item.point,
      ),
    );
  const extent = (axis) => [
    Math.min(...points.map((p) => p[axis])),
    Math.max(...points.map((p) => p[axis])),
  ];
  const [x0, x1] = extent("x"),
    [y0, y1] = extent("y"),
    [z0, z1] = extent("z");
  const width = $("#graph").clientWidth,
    height = $("#graph").clientHeight;
  const camera = state.renderer.camera();
  const tangent = Math.tan((camera.fov * Math.PI) / 360);
  const compact =
    window.innerWidth <= 700 && Boolean(state.selected || state.family);
  const topInset = compact ? 75 : window.innerWidth <= 900 ? 220 : 140;
  const bottomInset = compact ? 28 : 70;
  if (state.mode === "theory" && !state.selected && !anchor) {
    const graphBounds = $("#graph").getBoundingClientRect();
    const overlays = [...document.querySelectorAll(".atlas-heading, .search, .view-controls, .explore-path")]
      .filter(item => !item.hidden && getComputedStyle(item).display !== "none");
    const overlayBottom = Math.max(0, ...overlays.map(item => item.getBoundingClientRect().bottom - graphBounds.top));
    const frame = fitOverview(points, {
      width, height, fov: camera.fov,
      padding: { left: width < 500 ? 24 : 44, right: width < 500 ? 24 : 36,
        top: Math.max(topInset, overlayBottom + 16), bottom: bottomInset },
    });
    state.renderer.cameraPosition(frame.position, frame.target, reducedMotion ? 0 : 650);
    return;
  }
  const availableHeight = Math.max(100, height - topInset - bottomInset);
  const span = Math.max(
    ((anchor ? 2 * Math.max(anchor.x - x0, x1 - anchor.x) : x1 - x0) + (state.mode === "theory" ? 320 : 140)) /
      (width / height),
    (((anchor ? 2 * Math.max(anchor.y - y0, y1 - anchor.y) : y1 - y0) + 90) *
      height) /
      availableHeight,
    minimumSpan,
  );
  const distance = span / (2 * tangent) + (z1 - z0) * 0.55;
  const center = {
    x: anchor?.x ?? (x0 + x1) / 2,
    y:
      (anchor?.y ?? (y0 + y1) / 2) +
      (span * (topInset - bottomInset)) / (2 * height),
    z: (z0 + z1) / 2,
  };
  state.renderer.cameraPosition(
    state.mode === "theory"
      ? { x: center.x + distance * 0.10, y: center.y + distance * 0.10, z: center.z + distance }
      : { x: center.x, y: center.y, z: center.z + distance },
    center,
    reducedMotion ? 0 : 650,
  );
}
function zoom(multiplier) {
  wakeRenderer();
  if (!state.renderer) return;
  stopRotation();
  const camera = state.renderer.camera(),
    target = state.renderer.controls().target;
  state.renderer.cameraPosition(
    {
      x: target.x + (camera.position.x - target.x) * multiplier,
      y: target.y + (camera.position.y - target.y) * multiplier,
      z: target.z + (camera.position.z - target.z) * multiplier,
    },
    target,
    reducedMotion ? 0 : 250,
  );
}

function buildLabels() {
  $("#family-labels").replaceChildren();
  familyLabels = [];
  for (const family of ["dependency", "theory"].includes(state.mode)
    ? []
    : state.model.families) {
    const nodes = currentNodes.filter((n) => n.family === family.id);
    if (!nodes.length) continue;
    const points = nodes.map((n) => state.positions[n.id]);
    const point = {
      x: points.reduce((s, p) => s + p.x, 0) / points.length,
      y: Math.max(...points.map((p) => p.y)) + 22,
      z: points.reduce((s, p) => s + p.z, 0) / points.length,
    };
    const label = action("", "family-label", () => setFamily(family.id));
    label.style.setProperty("--family-color", family.color);
    label.append(el("span", "family-label-name", t(family.name)));
    label.title = t("{0} modules", format(nodes.length));
    $("#family-labels").append(label);
    familyLabels.push({ label, point });
  }
  if (state.mode === "theory" && !state.component && !state.selected && state.cameraNodes === state.theory.nodes.length) {
    const separate = state.theory.components.slice(1).filter(c => c.edgeCount);
    if (separate.length) {
      const nodes = separate.flatMap(c => c.ids.map(id => state.model.byId.get(id)));
      const label = action(t("Separate connected structures · {0}", separate.length), "dag-isolated-label", () => {
        rememberView(); stopRotation(); frameNodes(nodes);
      });
      const points = nodes.map(n => state.positions[n.id]);
      const point = { x: points.reduce((sum,p) => sum+p.x,0) / points.length, y: 55, z: points.reduce((sum,p) => sum+p.z,0) / points.length };
      $("#family-labels").append(label); familyLabels.push({label,point,keepInside:true});
    }
  }
  if (state.mode === "theory" && !state.component && !state.selected && state.cameraNodes === state.theory.nodes.length && state.isolatedNodes.length) {
    const points = state.isolatedNodes.map(n => state.positions[n.id]);
    const point = {
      x: points.reduce((sum, p) => sum + p.x, 0) / points.length,
      y: Math.max(...points.map(p => p.y)) + 38,
      z: points.reduce((sum, p) => sum + p.z, 0) / points.length,
    };
    const label = action("", "dag-isolated-label", focusIsolated);
    label.append(el("strong", "", t("Unconnected modules · {0}", format(points.length))),
      el("small", "", t("No imports within this graph")));
    $("#family-labels").append(label);
    familyLabels.push({ label, point, keepInside: true });
  }
  updateLabels();
}
function updateLabels() {
  $("#node-labels").replaceChildren();
  $("#label-leaders").replaceChildren();
  nodeLabels = [];
  let candidates = [];
  const labelWidth = $("#graph").clientWidth;
  const narrow = labelWidth < 450, medium = labelWidth < 760;
  if (state.selected)
    candidates = [...state.neighbors]
      .map((id) => state.model.byId.get(id))
      .sort((a, b) => {
        const weight = (n) =>
          n.id === state.selected
            ? 10
            : state.model.parents.get(state.selected).has(n.id)
              ? 5
              : state.model.children.get(state.selected).has(n.id)
                ? 4
                : n.kind === "truth"
                  ? 2
                  : 1;
        return (
          weight(b) - weight(a) ||
          state.scaffold.score(b.id) - state.scaffold.score(a.id)
        );
      })
      .slice(0, narrow ? 2 : 4);
  else if (state.mode === "dependency")
    candidates = rankedNodes(currentNodes, state.architecture, state.metric).slice(0, 12);
  else if (state.mode === "theory") {
    if (state.reuseFocus) {
      candidates = rankedNodes(currentNodes.filter(n => reuseMatches(n.id) && inBranch(n.id)), state.architecture, "reach").slice(0, narrow ? 1 : 3);
    } else if (state.branch) {
      const group = state.branches.groups.find(group => group.id === state.branch);
      candidates = rankedNodes(group.ids.map(id => state.model.byId.get(id)), state.architecture, "reach").slice(0, narrow ? 1 : 2);
    } else {
      const entries = branchEntrances().map(group => state.model.byId.get(group.anchor));
      if (state.palette === "fields" && state.lod === "overview") {
        const seen = new Set();
        for (const n of entries) {
          if (!n || seen.has(n.family)) continue;
          seen.add(n.family);
          candidates.push(n);
          if (candidates.length === (narrow ? 1 : medium ? 3 : 5)) break;
        }
      } else candidates = entries.slice(0, narrow ? 2 : state.lod === "detail" ? 12 : 6);
    }
  } else if (state.family) candidates = rankedNodes(currentNodes, state.architecture, "reach").slice(0, narrow ? 1 : 2);
  if (state.hover && !candidates.some((n) => n.id === state.hover))
    candidates.unshift(state.model.byId.get(state.hover));
  for (const node of candidates.filter(Boolean)) {
    const isEntrance = !state.selected && !state.branch && state.mode === "theory" && branchEntrances().some(group => group.anchor === node.id);
    const field = isEntrance && state.lod === "overview" && state.palette === "fields" && !state.hover;
    const label = action("", `node-label${node.id === state.selected ? " is-selected" : ""}${isEntrance ? " is-entrance" : ""}`, () => field ? setFamily(node.family) : isEntrance ? focusBranch(node.id) : selectNode(node.id));
    label.append(el("strong", "", field ? t(familyFor(node).name) : title(node)));
    const metrics = state.architecture.metrics.get(node.id);
    if (metrics && node.id === state.hover)
      label.append(el("small", "", t("{0} downstream · depth {1}", format(metrics.reach), metrics.depth)));
    label.title = title(node);
    label.dataset.nodeId = node.id;
    label.style.setProperty("--node-accent", color(node));
    const leader = document.createElementNS("http://www.w3.org/2000/svg", "path");
    leader.setAttribute("stroke", color(node));
    $("#label-leaders").append(leader);
    $("#node-labels").append(label);
    nodeLabels.push({ label, node, leader });
  }
  positionLabels();
}
function positionLabels() {
  if (!state.renderer) return;
  const width = $("#graph").clientWidth,
    height = $("#graph").clientHeight;
  const graphBounds = $("#graph").getBoundingClientRect();
  const occupied = [
    ...document.querySelectorAll(
      ".atlas-heading, .search, .view-controls, .graph-tools, .back-to-all, .atlas-bottom, .selection-summary, .theory-guide, .dag-navigation, .explore-path, .dag-legend",
    ),
  ]
    .filter((item) => !item.hidden && getComputedStyle(item).display !== "none")
    .map((item) => {
      const r = item.getBoundingClientRect();
      return {
        x: r.x - graphBounds.x,
        y: r.y - graphBounds.y,
        w: r.width,
        h: r.height,
      };
    });
  const project = (label, p, isNode = false, keepInside = false, leader = null) => {
    const screen = state.renderer.graph2ScreenCoords(p.x, p.y, p.z);
    const camera = state.renderer.camera();
    const direction = camera.getWorldDirection(camera.position.clone());
    const front =
      (p.x - camera.position.x) * direction.x +
        (p.y - camera.position.y) * direction.y +
        (p.z - camera.position.z) * direction.z >
      0;
    const labelWidth = label.offsetWidth,
      labelHeight = label.offsetHeight;
    let x = keepInside
        ? Math.max(
            16,
            Math.min(screen.x - labelWidth / 2, width - labelWidth - 16),
          )
        : screen.x - labelWidth / 2,
      y =
        keepInside && screen.y + labelHeight + 12 > height - 65
          ? screen.y - labelHeight - 12
          : screen.y + (isNode ? 12 : -labelHeight);
    const box = { x, y, w: labelWidth, h: labelHeight };
    const overlaps = box => occupied.some(b => box.x < b.x + b.w + 8 && box.x + box.w + 8 > b.x && box.y < b.y + b.h + 6 && box.y + box.h + 6 > b.y);
    const compact =
      window.innerWidth <= 700 && Boolean(state.selected || state.family);
    const topInset = compact ? 85 : window.innerWidth <= 900 ? 200 : 142;
    if (leader) {
      // Keep labels close to their real node, then search nearby free space.
      // Every displaced label has a leader ending at the projected module.
      const options = [];
      for (const radius of [16, 48, 88, 132, 180]) {
        for (const [dx, dy] of [[radius, -labelHeight / 2], [-labelWidth - radius, -labelHeight / 2], [-labelWidth / 2, radius], [-labelWidth / 2, -labelHeight - radius], [radius, radius], [-labelWidth - radius, -labelHeight - radius]])
          options.push({ x: screen.x + dx, y: screen.y + dy, w: labelWidth, h: labelHeight });
      }
      const free = options.find(b => b.x >= 16 && b.x + b.w <= width - 16 && b.y > topInset && b.y + b.h < height - (compact ? 12 : 65) && !overlaps(b));
      if (free) Object.assign(box, free);
      x = box.x; y = box.y;
    }
    const visible =
      front &&
      x >= 16 &&
      x + box.w <= width - 16 &&
      y > topInset &&
      y + box.h < height - (compact ? 12 : 65) &&
      !overlaps(box);
    const anchored =
      !keepInside ||
      (screen.x >= 8 &&
        screen.x < width - 8 &&
        screen.y >= 12 &&
        screen.y < height - 12);
    label.style.visibility = visible && anchored ? "visible" : "hidden";
    label.style.transform = `translate(${Math.round(x)}px, ${Math.round(y)}px)`;
    if (leader) {
      leader.style.visibility = visible && anchored ? "visible" : "hidden";
      const endX = Math.max(x, Math.min(screen.x, x + box.w));
      const endY = Math.max(y, Math.min(screen.y, y + box.h));
      leader.setAttribute("d", `M ${screen.x.toFixed(1)} ${screen.y.toFixed(1)} L ${((screen.x + endX) / 2).toFixed(1)} ${endY.toFixed(1)} L ${endX.toFixed(1)} ${endY.toFixed(1)}`);
    }
    if (visible && anchored) occupied.push(box);
  };
  familyLabels.forEach(({ label, point, keepInside }) => {
    label.hidden = Boolean(state.selected);
    if (!state.selected) project(label, point, false, keepInside);
  });
  nodeLabels.forEach(({ label, node, leader }) =>
    project(label, state.positions[node.id], true, state.mode === "theory", leader),
  );
  sceneLabels
    .filter((item) => item.type === "research")
    .forEach(({ label, point }) => {
      label.hidden = state.mode !== "frontier";
      if (!label.hidden) project(label, point, true, true);
    });
  sceneLabels
    .filter((item) => item.type === "bundle")
    .forEach(({ label, point }) => {
      label.hidden = !state.bundlesVisible;
      if (!label.hidden) project(label, point, true);
    });
}

function nodeButton(node, subtitle) {
  const b = action("", "concept-row", () => selectNode(node.id));
  const copy = el("span");
  copy.append(
    el("strong", "", title(node)),
    el("small", "", subtitle || familyFor(node).name),
  );
  b.append(copy, icon("arrow-up-right"));
  return b;
}
function openQuestions(slug) {
  const path = /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(slug || "")
    ? `research/${slug}/` : "conjectures";
  location.replace(new URL(path, location.href));
}
function selectProblem(slug) {
  openQuestions(slug);
}
function renderResearch(root) {
  appendRecentResults(root, state.graph.nodes, state.research?.resolved);
  root.append(
    el("p", "eyebrow", "RESEARCH / CURRENT RELEASE"),
    el("h2", "", "Open questions"),
  );
  if (!state.research && !state.researchError) {
    const message = el("p", "wiki-intro", "Loading research catalog...");
    message.setAttribute("role", "status");
    root.append(message);
    return;
  }
  if (state.researchError) {
    const message = el(
      "p",
      "wiki-intro",
      "Research catalog unavailable for this release.",
    );
    message.setAttribute("role", "status");
    const retry = action(
      "Retry research catalog",
      "research-link",
      async () => {
        retry.disabled = true;
        try {
          state.research = await loadResearch(
            new URL("./", location.href),
            state.model,
            state.graphDigest,
            state.graph.source_snapshot,
          );
          state.researchError = null;
        } catch (error) {
          state.researchError = error.message;
        }
        selectProblem(null);
      },
    );
    root.append(message, retry);
  } else {
    root.append(
      el(
        "p",
        "wiki-intro",
        `${state.research.problems.size} source-backed questions / ${state.research.byNode.size} released foundations`,
      ),
    );
    const list = el("div", "research-question-list");
    list.setAttribute("aria-label", "Research questions");
    for (const problem of state.research.problems.values()) {
      const button = action("", "concept-row research-question", () =>
        selectProblem(problem.slug),
      );
      button.dataset.problem = problem.slug;
      button.setAttribute(
        "aria-pressed",
        String(state.problem === problem.slug),
      );
      const copy = el("span");
      const scope = {
        theorem: "Focused target",
        window: "Exploratory",
        wall: "Long horizon",
      }[problem.triage];
      copy.append(
        el("strong", "", problem.title),
        el("small", "", `${scope} / ${problem.anchors.length} foundations`),
      );
      button.append(copy, icon("chevron-right"));
      list.append(button);
    }
    root.append(list);
    if (!state.research.problems.size)
      root.append(
        el("p", "wiki-intro", "No research dossiers in this release."),
      );
    const problem = state.research.problems.get(state.problem);
    if (problem) {
      root.append(el("div", "wiki-divider"));
      const dossier = el(
        "a",
        "research-link",
        "Question, missing bridges & proposed route",
      );
      dossier.href = `research/${problem.slug}/`;
      dossier.append(icon("arrow-up-right"));
      root.append(
        dossier,
        researchPath(problem),
        el("h3", "section-label spaced", "RELEASED FOUNDATIONS"),
      );
      problem.anchors.forEach((id) =>
        root.append(
          nodeButton(state.model.byId.get(id), "Research foundation"),
        ),
      );
      if (problem.missing.length)
        root.append(
          el(
            "p",
            "wiki-intro",
            `${problem.missing.length} source anchors absent from this release graph.`,
          ),
        );
      root.append(
        action("All research questions", "research-link", () =>
          selectProblem(null),
        ),
      );
    }
  }
  const research = el("a", "research-link", "Conjectures & research notebook");
  research.href = "conjectures.html";
  research.append(icon("arrow-up-right"));
  const bridges = el("a", "research-link", "Papers & research bridges");
  bridges.href = "discover.html";
  root.append(research, bridges);
}
function researchPath(problem) {
  const root = el("div", "research-path");
  root.append(
    el("span", "", `${problem.anchors.length} released foundations`),
    icon("arrow-down"),
  );
  for (const [section, label] of [
    ["gap", "Missing bridges"],
    ["route", "Proposed approach"],
  ]) {
    const link = el("a", "", label);
    link.href = `research/${problem.slug}/#${section}`;
    root.append(link);
    if (section === "gap") root.append(icon("arrow-down"));
  }
  root.append(el("small", "", "Literature status: not rechecked"));
  return root;
}
function renderWiki() {
  wikiMap?.destroy();
  wikiMap = null;
  const root = $("#wiki-content");
  root.replaceChildren();
  const overview = state.mode === "theory" && !state.selected && !state.component && !state.changesPanel && !state.bundle;
  root.classList.toggle("atlas-overview", overview);
  $("#wiki-panel-label").textContent = t(overview ? "Featured mathematics" : "CONCEPT WIKI");
  if (state.selected) syncUrl();
  if (state.admissionNotice) {
    const notice = el("p", "admission-notice", t(state.admissionNotice));
    notice.setAttribute("role", "status"); root.append(notice);
  }
  $("#close-wiki").hidden = !state.selected && !state.family;
  $("#wiki").classList.toggle(
    "has-selection",
    Boolean(state.selected || state.family),
  );
  document.body.classList.toggle(
    "concept-open",
    Boolean(state.selected || state.family),
  );
  root.scrollTop = 0;
  if (state.changesPanel && !state.selected) {
    renderChanges(root);
    icons();
    return;
  }
  if (state.bundle && !state.selected) {
    renderBundle(root);
    icons();
    return;
  }
  if (!state.selected && state.mode === "theory") {
    renderTheory(root);
    icons();
    return;
  }
  if (!state.selected && state.mode === "dependency") {
    renderArchitectureOverview(root);
    icons();
    return;
  }
  if (!state.selected && state.mode === "frontier") {
    renderResearch(root);
    icons();
    return;
  }
  if (!state.selected) {
    const family = state.model.families.find((f) => f.id === state.family);
    root.append(
      el("p", "eyebrow", family ? "CONCEPT FAMILY" : "THE COLLECTION"),
      el("h2", "", family ? family.name : "Mathematics, in relation."),
    );
    if (family) {
      root.append(
        el(
          "p",
          "wiki-intro",
          `${format(family.nodes.length)} concepts / ${new Set(family.nodes.map((n) => n.domain)).size} mathematical domains`,
        ),
      );
      const domains = [...new Set(family.nodes.map((n) => n.domain))];
      root.append(
        el(
          "p",
          "domain-names",
          domains.map((d) => d.replace(/([a-z])([A-Z])/g, "$1 $2")).join(" / "),
        ),
      );
      root.append(
        el("div", "wiki-divider"),
        el("h3", "section-label", "STRUCTURAL LANDMARKS"),
      );
      family.nodes
        .slice()
        .sort(
          (a, b) =>
            state.model.children.get(b.id).size -
            state.model.children.get(a.id).size,
        )
        .slice(0, 9)
        .forEach((n) =>
          root.append(
            nodeButton(
              n,
              `${state.model.children.get(n.id).size} direct consequences`,
            ),
          ),
        );
    } else {
      root.append(
        el(
          "p",
          "wiki-intro",
          `${format(state.model.nodes.length)} formal concepts. One evolving mathematical structure.`,
        ),
        el("div", "wiki-divider"),
        el("h3", "section-label", "CONCEPT FAMILIES"),
      );
      const list = el("div", "family-index");
      state.model.families.forEach((f, index) => {
        const b = action("", "family-row", () => setFamily(f.id));
        const swatch = el("span", "family-swatch");
        swatch.style.background = f.color;
        b.append(
          el("span", "family-number", String(index + 1).padStart(2, "0")),
          swatch,
          el("strong", "", f.name),
          el("small", "", format(f.nodes.length)),
          icon("chevron-right"),
        );
        list.append(b);
      });
      root.append(
        list,
        el("div", "wiki-divider"),
        el("h3", "section-label", "FROM THE COLLECTION"),
      );
      const featured = state.model.nodes
        .filter((n) => n.human_abstract && title(n).length < 55)
        .sort(
          (a, b) =>
            state.model.children.get(b.id).size -
            state.model.children.get(a.id).size,
        )
        .slice(0, 3);
      featured.forEach((n) => root.append(nodeButton(n)));
      root.append(
        el("div", "wiki-divider"),
        el("h3", "section-label", "FAMILY CONNECTIONS"),
      );
      const more = el("details", "bundle-index-more");
      more.append(
        el("summary", "", `All connections / ${state.bundles.length}`),
      );
      state.bundles.forEach((bundle, index) => {
        const from = FAMILIES.find((f) => f.id === bundle.source),
          to = FAMILIES.find((f) => f.id === bundle.target);
        const button = action("", "concept-row bundle-choice", () =>
          selectBundle(bundle.key),
        );
        button.dataset.bundle = bundle.key;
        const copy = el("span");
        copy.append(
          el("strong", "", `${from.name} to ${to.name}`),
          el("small", "", `${bundle.edges.length} module imports`),
        );
        button.append(copy, icon("arrow-up-right"));
        (index < 4 ? root : more).append(button);
      });
      root.append(more);
    }
    root.append(
      el("p", "wiki-footnote", "Topic grouping / editorial navigation"),
    );
  } else renderArticle(root);
  icons();
}
function route(label, href, cls = "discovery-link") {
  const a = el("a", cls, t(label));
  a.href = href;
  a.append(icon("arrow-up-right"));
  return a;
}
function formula(root, node) {
  if (!hasFormula(node)) return;
  const math = el("div", "fib-formula");
  math.append("F", el("sub", "", "a"), " ∣ F", el("sub", "", "b"), " ⇔ a ∣ b");
  root.append(math, el("p", "fib-condition", "a, b ∈ ℕ  ·  a ≥ 3"));
}
function copyAction(label, glyph, value) {
  const b = action("", "copy-tool", async () => {
    try {
      await navigator.clipboard.writeText(value());
      b.replaceChildren(icon("check"), t("Copied"));
      icons();
      setTimeout(() => { b.replaceChildren(icon(glyph), t(label)); icons(); }, 1600);
    } catch {
      const field = el("textarea");
      field.readOnly = true;
      field.value = value();
      field.setAttribute("aria-label", t(label));
      b.after(field);
      field.select();
      field.onblur = () => field.remove();
    }
  });
  b.append(icon(glyph), t(label));
  return b;
}
function articleActions(root, node) {
  const tools = el("div", "article-tools");
  const url = sourceUrl(node, state.graph.source_snapshot);
  if (url) tools.append(route("Lean source", url));
  if (node.knowledge_page?.startsWith("knowledge/")) tools.append(route("Library", node.knowledge_page));
  tools.append(copyAction("Copy link", "link", () => location.href));
  if (hasFormula(node)) tools.append(copyAction("LaTeX", "sigma",
    () => "\\forall a,b\\in\\mathbb{N},\\quad a\\ge 3\\implies (F_a\\mid F_b\\iff a\\mid b)"));
  tools.append(copyAction("Cite", "quote", () => [
    title(node), "trureturing Mathematical Atlas", state.graph.source_snapshot.source_commit,
    node.release_page?.startsWith("release/") ? new URL(node.release_page, location.href).href : location.href, url
  ].filter(Boolean).join(". ")));
  root.append(tools);
}

function discovery(root) {
  const feature = state.model.byId.get(fibonacci) ||
    state.model.nodes.find(n => n.human_abstract && n.lean?.theorem_count) || state.model.nodes[0];
  const section = el("div", "discovery");
  section.append(el("p", "discovery-kicker", t(familyFor(feature).name)),
    el("h2", "feature-title", title(feature)));
  formula(section, feature);
  if (feature.human_abstract) section.append(el("p", "feature-abstract", feature.human_abstract));
  const links = el("div", "feature-actions");
  const open = action(t("Explore proof"), "feature-open", () => selectNode(feature.id));
  open.append(icon("arrow-right"));
  links.append(open);
  const url = sourceUrl(feature, state.graph.source_snapshot);
  if (url) links.append(route("Lean source", url));
  section.append(links);
  const next = [...state.model.children.get(feature.id)].map(id => state.model.byId.get(id));
  if (next.length) {
    section.append(el("h3","discovery-label",t("Built on this")));
    for (const n of next.slice(0, 3)) section.append(nodeButton(n, t(familyFor(n).name)));
  }
  const questions = el("div","discovery-questions");
  questions.append(route("Research questions", "conjectures"));
  const recent = el("div", "discovery-recent");
  recent.append(route("Research results", "research"));
  section.append(questions, recent);
  root.append(section);
  const refresh = () => {
    if (!section.isConnected) return;
    const research = state.research;
    if (research) {
      const candidates = [...research.problems.values()].filter(p => p.anchors.length);
      const question = candidates.find(p => p.anchors.some(id => id === feature.id || next.some(n => n.id === id))) ||
        candidates.find(p => /fibonacci/i.test(p.title)) || candidates[0];
      if (question) {
        questions.replaceChildren(el("h3","discovery-label",t("Research question")),
          route(question.title, "research/" + question.slug + "/", "question-link"),
          action(t("Explore foundations"), "discovery-link", () => selectNode(question.anchors[0])),
          route("All questions", "conjectures"));
      }
    }
    const changes = state.changes;
    if (changes?.kind === "comparable") {
      const ids = [...changes.added, ...changes.changed].filter(id => state.model.byId.has(id));
      recent.replaceChildren(el("h3", "discovery-label", t("Latest release")));
      for (const id of ids.slice(0,3))
        recent.append(nodeButton(state.model.byId.get(id), t(changes.added.has(id) ? "Added" : "Updated")));
      recent.append(action(t("Compare releases"), "discovery-link", showChangesPanel), route("Research results", "research"));
    }
    icons();
  };
  refresh();
  const request = (container, label, load) => {
    const button = action(t(label), "discovery-link", async () => {
      button.disabled = true;
      button.replaceChildren(icon("loader"), t("Loading…"));
      icons();
      try {
        await load();
        refresh();
        button.remove();
      } catch {
        button.textContent = t("Retry");
        button.disabled = false;
      }
    });
    button.prepend(icon("plus"));
    container.prepend(button);
  };
  if (!state.research) request(questions, "Explore foundations", ensureResearch);
  if (!state.changes) request(recent, "Latest release", ensureChanges);
}

function renderArticle(root) {
  const node = state.model.byId.get(state.selected);
  if (state.loadDetails && !state.detailReady.has(node.id)) {
    root.append(el("h2", "article-title", title(node)));
    const error = state.detailErrors.get(node.id);
    root.append(el("p", "wiki-intro", error ? "Concept details could not load." : "Loading concept details…"));
    if (error) root.append(action("Retry concept details", "research-link", () => { state.detailErrors.delete(node.id); ensureNodeDetails(node.id); renderWiki(); }));
    else ensureNodeDetails(node.id);
    return;
  }
  if (state.mode === "frontier") {
    root.append(
      action("Research questions", "article-family", () =>
        selectProblem(state.problem),
      ),
    );
  }
  const family = familyFor(node);
  const model = window.TrureturingConceptLensCore.createModel(
    state.graph,
    node.id,
    1,
    state.lensIndex ||= window.TrureturingConceptLensCore.createIndex(state.graph),
  );
  const back = action(family.name, "article-family", () =>
    setFamily(family.id),
  );
  back.style.color = family.color;
  root.append(back, el("h2", "article-title", title(node)));
  const meta = el("div", "article-meta");
  meta.append(
    el(
      "span",
      "status-closed",
      t(node.lean.theorem_count ? "Verified declarations" : "Verified definitions"),
    ),
    el(
      "span",
      "",
      String(node.domain || "Other").replace(/([a-z])([A-Z])/g, "$1 $2"),
    ),
  );
  root.append(meta);
  const tabs = el("div", "wiki-tabs");
  tabs.setAttribute("role", "tablist");
  tabs.setAttribute("aria-label", "Concept detail");
  for (const [key, name] of [
    ["overview", "Overview"],
    ["connections", "Connections"],
    ...(node.kind === "truth" ? [["architecture", "Architecture"]] : []),
  ]) {
    const b = action(name, "", () => {
      state.tab = key;
      renderWiki();
    });
    b.setAttribute("role", "tab");
    b.setAttribute("aria-selected", String(state.tab === key));
    tabs.append(b);
  }
  root.append(tabs);
  if (state.tab === "architecture") {
    renderArchitectureNode(root, node);
    return;
  }
  const relationshipControls = el("div", "relationship-controls");
  const depthLabel = el("label", "", t("Relationships shown"));
  const depthSelect = el("select");
  depthSelect.setAttribute("aria-label", "Relationship range");
  for (const [value, label] of [
    ["1", "Direct"],
    ["2", "Two hops"],
    ["all", "Full lineage"],
  ]) {
    const option = el("option", "", t(label));
    option.value = value;
    depthSelect.append(option);
  }
  depthSelect.value = state.depth;
  const refreshRelationships = () => {
    renderGraph();
    renderWiki();
    frameNodes(
      [...state.neighbors].map((id) => state.model.byId.get(id)),
      320,
    );
  };
  depthSelect.addEventListener("change", () => {
    state.depth = depthSelect.value;
    refreshRelationships();
  });
  depthLabel.append(depthSelect);
  relationshipControls.append(depthLabel);
  const contextLabel = el("label", "", t("Keep full graph context"));
  const contextInput = el("input");
  contextInput.type = "checkbox";
  contextInput.checked = state.context;
  contextInput.addEventListener("change", () => {
    state.context = contextInput.checked;
    renderGraph();
  });
  contextLabel.prepend(contextInput);
  relationshipControls.append(contextLabel);
  for (const [category, name] of [
    ["proof", "Module imports"],
  ]) {
    if (
      ["advisory", "authored"].includes(category) &&
      !state.model.relationships.edges.some((e) => e.category === category)
    )
      continue;
    const label = el("label", "", t(name));
    const input = el("input");
    input.type = "checkbox";
    input.checked = state.types.includes(category);
    input.addEventListener("change", () => {
      state.types = input.checked
        ? [...state.types, category]
        : state.types.filter((type) => type !== category);
      refreshRelationships();
    });
    label.prepend(input);
    relationshipControls.append(label);
  }
  if (state.tab !== "overview") root.append(relationshipControls);
  if (state.tab === "overview") {
    formula(root, node);
    root.append(
      el("h3", "section-label", "THE CONCEPT"),
      el("p", "article-copy", model.exposition.summary),
    );
    if (model.exposition.theorem && !hasFormula(node))
      root.append(el("blockquote", "theorem", model.exposition.theorem));
    root.append(
      el(
        "p",
        "source-label",
        model.exposition.authority === "blueprint-authored"
          ? "From the authored Blueprint"
          : "Source description / no authored explanation available",
      ),
    );
    articleActions(root, node);
    if (hasFormula(node)) {
      root.append(el("h3", "section-label spaced", t("Proof idea")),
        el("p", "article-copy", t("If Fₐ divides Fᵦ, then F_gcd(a,b) = gcd(Fₐ,Fᵦ) = Fₐ. Since a ≥ 3, every earlier Fibonacci number is smaller. Hence gcd(a,b) = a. The converse follows from Nat.fib_dvd.")),
        el("p", "article-copy", t("The bound matters. F₂ = 1 divides F₃, but 2 does not divide 3.")));
    }
    root.append(el("h3", "section-label spaced", "IN THE STRUCTURE"));
    const facts = el("div", "connection-counts");
    facts.append(
      action(
        `${state.model.parents.get(node.id).size} prerequisites`,
        "",
        () => {
          state.tab = "connections";
          renderWiki();
        },
      ),
      action(
        `${state.model.children.get(node.id).size} consequences`,
        "",
        () => {
          state.tab = "connections";
          renderWiki();
        },
      ),
    );
    root.append(facts, relationshipControls);
    if (model.documents.length) {
      root.append(el("h3", "section-label spaced", "FURTHER READING"));
      for (const document of model.documents.slice(0, 5)) {
        const link = el("a", "document-link", document.label);
        link.href = document.href;
        link.target = "_blank";
        link.rel = "noopener";
        link.append(icon("arrow-up-right"));
        root.append(link);
      }
    }
  } else {
    const mapHost = el("div", "wiki-relation-map");
    root.append(mapHost);
    wikiMap = window.TrureturingRelationMap.mount(mapHost, {
      compact: true,
      onSelect: selectNode,
    });
    wikiMap.update({
      nodes: state.related.nodes,
      edges: state.related.edges,
      selectedId: node.id,
    });
    const key = el("div", "relationship-key");
    for (const [name, category] of [
      ["Module imports", "proof"],
    ]) {
      const item = el("span", "", name);
      item.prepend(el("i", category));
      key.append(item);
    }
    root.append(key);
    for (const [label, ids, className, empty] of [
      [
        "BUILT FROM",
        state.related.upstream,
        "upstream",
        "No direct prerequisites in this release.",
      ],
      [
        "ENABLES",
        state.related.downstream,
        "downstream",
        "No direct consequences in this release.",
      ],
    ]) {
      root.append(el("h3", `section-label spaced ${className}`, label));
      if (!ids.size) root.append(el("p", "muted", empty));
      [...ids].forEach((id) =>
        root.append(nodeButton(state.model.byId.get(id))),
      );
    }
    const additional = state.related.nodes.filter(
      (n) =>
        n.id !== node.id &&
        !state.related.upstream.has(n.id) &&
        !state.related.downstream.has(n.id),
    );
    for (const [label, list] of [
      ["RELATED CONCEPTS", additional.filter((n) => n.kind === "truth")],
      ["DOCUMENT CONNECTIONS", additional.filter((n) => n.kind !== "truth")],
    ]) {
      if (!list.length) continue;
      root.append(
        el("h3", "section-label spaced", `${label} / ${list.length}`),
      );
      list.forEach((n) =>
        root.append(
          nodeButton(
            n,
            n.kind === "truth"
              ? "Structural / authored relationship"
              : "Blueprint document",
          ),
        ),
      );
    }
  }
  const audit = el("details", "article-audit");
  audit.append(
    el("summary", "", t("Source & declaration evidence")),
    el("p", "", node.repo_path || node.id),
    el("p", "", state.graph.source_snapshot.truth_release_digest),
  );
  audit.append(el("p", "", t("{0} checked declarations · {1} theorems", node.lean.declaration_count, node.lean.theorem_count)),
    el("p", "", t(node.lean.freeze_status === "frozen" ? "Frozen in this publication" : "Proven; awaiting freezing")),
    el("p", "", t("Module axiom union: {0}", node.lean.node_axiom_closure.join(", ") || "∅")),
    el("p", "", t("Lean source hash: {0}", node.lean.source_sha256)));
  audit.append(el("p", "declaration-legend", t("In this release, “Omega only · zero axioms” means the declaration has at least one measured library, all are OmegaInit or OmegaMath, and its measured axiom list is empty. Missing measurements are unknown.")));
  if (node.lean_declarations?.length) {
    const declarations = el("details", "declaration-receipts");
    declarations.append(el("summary", "", t("Inspect declaration evidence")));
    const measured = values => Array.isArray(values) ? values.join(", ") || "∅" : t("Unknown");
    declarations.addEventListener("toggle", async () => {
      await localeReady;
      if (!declarations.open || declarations.querySelector("ol")) return;
      const list = el("ol");
      for (const decl of node.lean_declarations) {
        const row = el("li");
        row.append(el("code", "", decl.name));
        if (omegaOnlyAxiomFree(decl)) row.append(el("span", "omega-only-badge", t("Omega only · zero axioms")));
        const strict = strictOmegaMeasurement(decl);
        if (strict?.axioms.length === 0)
          row.append(el("span", "omega-only-badge strict-omega-badge", t("Strict Omega backend · measured zero axioms")));
        row.append(el("p", "", `${decl.kind} · ${decl.statement_id}`),
          el("p", "", t(strict ? "Official measured libraries: {0}" : "Measured libraries: {0}", measured(decl.measurement?.libraries))),
          el("p", "", t(strict ? "Official measured axioms: {0}" : "Measured axioms: {0}", measured(decl.measurement?.axioms))),
          el("p", "", t("Strict Omega backend libraries: {0}", measured(strict?.libraries))),
          el("p", "", t("Strict Omega backend axioms: {0}", measured(strict?.axioms))),
          el("p", "", t("Lean report axioms: {0}", measured(decl.axioms))));
        list.append(row);
      }
      declarations.append(list);
    });
    audit.append(declarations);
  } else {
    audit.append(el("p", "", t("Declaration details are unavailable in this view.")));
  }
  const source = state.graph.source_snapshot;
  if (sourceUrl(node, source)) {
    const link = el("a", "research-link", t("Lean source at this release"));
    link.href = sourceUrl(node, source);
    audit.append(link);
  }
  root.append(audit);
  for (const slug of state.research?.byNode.get(node.id) || []) {
    const problem = state.research.problems.get(slug);
    const link = el("a", "research-link", problem.title);
    link.href = `research/${problem.slug}/`;
    link.append(icon("arrow-up-right"));
    root.append(link);
  }
  const research = el("a", "research-link", "Related research questions");
  research.href = `conjectures.html#node=${encodeURIComponent(node.id)}`;
  research.append(icon("arrow-up-right"));
  root.append(research);
}

let index, filter = "all", limit = 8;
const declarations = new Map();
let indexing = false;
async function indexDeclarations() {
  if (indexing || !state.loadDetails) return;
  indexing = true;
  const {detailShard} = await import("./atlas-startup-view.mjs?v=strict-omega-v1");
  const groups = new Map();
  for (const n of state.model.nodes) {
    if (declarations.has(n.id)) continue;
    const key = detailShard(n.id);
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(n.id);
  }
  for (const ids of groups.values()) {
    if (filter !== "lean" || $("#search-results").hidden) break;
    try {
      for (const id of ids) {
        const detail = await state.loadDetails(id);
        declarations.set(id, (detail.lean_declarations || []).map(d => d.name));
      }
    } catch { break; }
    const progress = $("#index-progress");
    if (progress) progress.textContent = format(declarations.size) + " / " + format(state.model.nodes.length);
  }
  indexing = false;
  if (filter === "lean" && !$("#search-results").hidden) showSearch();
}
function showSearch() {
  if (!state.model) return;
  const root = $("#search-results"),
    input = $("#concept-query");
  root.replaceChildren();
  const query = input.value.trim();
  root.hidden = !query;
  input.setAttribute("aria-expanded", String(Boolean(query)));
  if (!query) return;
  const choices = el("div","search-filters");
  for (const [key, name] of [["all","All"],["theorems","Theorems"],["definitions","Definitions"],["questions","Questions"],["lean","Lean"]]) {
    const button = action(t(name), "", () => {
      filter = key;
      limit = 8;
      showSearch();
      if (key === "lean") indexDeclarations();
      if (key === "questions" && !state.research) {
        const refresh = () => { if (!root.hidden && filter === key) showSearch(); };
        ensureResearch().then(refresh, refresh);
      }
    });
    button.setAttribute("aria-pressed", String(filter === key));
    choices.append(button);
  }
  root.append(choices);
  index ||= searchIndex(state.model);
  const matches = findModules(index, query, filter, filter === "lean" ? declarations : undefined);
  const terms = queryTerms(query);
  const questions = ["all","questions"].includes(filter) && state.research ?
    [...state.research.problems.values()].filter(p => terms.every(term => p.title.toLowerCase().includes(term))) : [];
  if (filter === "lean" && state.loadDetails && declarations.size < index.length) {
    const progress = el("p", "no-results", format(declarations.size) + " / " + format(index.length));
    progress.id = "index-progress";
    root.append(progress);
  } else if (filter === "questions" && !state.research)
    root.append(el("p", "no-results", t(state.researchError ? "Research catalog unavailable" : "Loading research catalog...")));
  else if (!matches.length && !questions.length)
    root.append(el("p", "no-results", t("No matching concepts")));
  for (const {node, declaration, uses} of matches.slice(0,limit)) {
    const row = nodeButton(node, declaration || node.human_abstract || t(familyFor(node).name));
    row.querySelector("span").append(el("small", "match-info", t("{0} theorems", node.lean?.theorem_count || 0) + " · " + t("{0} direct uses", uses)));
    root.append(row);
  }
  for (const q of questions.slice(0,limit)) root.append(route(q.title, "research/" + q.slug + "/", "concept-row"));
  if (matches.length > limit || questions.length > limit)
    root.append(action(t("More results"), "discovery-link", () => { limit += 20; showSearch(); }));
  icons();
}

async function load() {
  icons();
  const startup = await loadStartup(new URL("./", location.href));
  const { manifest } = startup;
  state.graph = startup.graph;
  state.graphDigest = manifest.atlas_graph_digest;
  state.startup = startup.timing;
  state.loadDetails = startup.loadDetails;
  state.model = createPublicModel(state.graph);
  // loadStartup has already validated the complete published topology.
  state.architecture = mathematicalArchitecture(state.model);
  state.reuseBands = reuseBands(state.architecture.metrics);
  state.flowPrimary = flowParents(state.architecture);
  state.scaffold = structuralScaffold(state.model, state.architecture);
  state.theory = theoryModel(state.model, state.architecture);
  state.branches = flowLineages(state.theory, state.architecture);
  state.isolatedNodes = state.model.nodes.filter(n => !state.theory.componentByNode.get(n.id).edgeCount);
  state.bundles = relationBundles(state.model);
  if (!state.model.nodes.length)
    throw new Error("Published declaration evidence is unavailable for this mathematical view. The complete source release remains available in the advanced workspace.");
  $("#loading-message").textContent = "Assembling the concept families";
  state.positions =
    startup.positions ||
    (await new Promise((resolve, reject) => {
      const worker = new Worker(
        new URL("./atlas-public-worker.mjs", import.meta.url),
        { type: "module" },
      );
      worker.onmessage = ({ data }) => {
        if (data.positions) {
          worker.terminate();
          resolve(data.positions);
        } else if (data.error) {
          worker.terminate();
          reject(new Error(data.error));
        } else
          $("#loading-detail").textContent =
            `${Math.round(data.progress * 100)}% / ${format(state.model.nodes.length)} concepts`;
      };
      worker.onerror = () => {
        worker.terminate();
        reject(new Error("The layout worker could not start."));
      };
      worker.postMessage(state.graph);
    }));
  state.structurePositions = state.positions;
  const flowStarted = performance.now();
  const cachedFlow = await fetch(new URL("./assets/atlas-flow-preview.v1.json", location.href))
    .then(response => { if (!response.ok) throw new Error("Flow layout unavailable"); return response.json(); })
    .then(layout => readFlowLayout(layout, state.theory, state.graphDigest))
    .catch(() => null);
  const flowPositions = cachedFlow || await new Promise((resolve, reject) => {
    const worker = new Worker(new URL("./atlas-flow-worker.mjs", import.meta.url), { type: "module" });
    $("#loading-message").textContent = t("Laying out the complete dependency DAG");
    worker.onmessage = ({data}) => { worker.terminate(); data.error ? reject(new Error(data.error)) : resolve(data.positions); };
    worker.onerror = () => { worker.terminate(); reject(new Error("Dependency layout worker failed.")); };
    worker.postMessage({
      theory: { components: state.theory.components, edges: state.theory.edges },
      architecture: { parents: state.architecture.parents, metrics: new Map([...state.architecture.metrics].map(([id, {depth, reach}]) => [id, {depth, reach}])) },
    });
  });
  state.startup.flowLayoutMs = Math.round(performance.now() - flowStarted);
  state.startup.flowLayoutSource = cachedFlow ? "matched-publication-cache" : "worker";
  state.theoryPositions = documentPositions(state.model, flowPositions);
  // Restore the independent Dependency view used before PR #125: retain
  // family composition horizontally and place modules by dependency depth.
  state.architecturePositions = architectureLayout(state.model, state.structurePositions, state.architecture);
  $("#release-state").textContent = t("Verified release");
  $("#release-state").disabled = false;
  $("#release-state").addEventListener("click", () => $("#release-change-note").click());
  $("#release-state").classList.add("is-ready");
  $("#release-note").textContent =
    state.graph.source_snapshot.truth_release_digest;
  $("#atlas-counts").textContent =
    t("{0} modules · {1} dependencies", format(state.model.nodes.length), format(state.model.edges.length));
  state.renderer = window
    .ForceGraph3D({
      controlType: "orbit",
      rendererConfig: {
        antialias: true,
        alpha: false,
        preserveDrawingBuffer: false,
      },
    })($("#graph"))
    .backgroundColor("#090c10")
    .showNavInfo(false)
    .nodeLabel(() => "")
    .nodeRelSize(1.7)
    .nodeResolution(7)
    .nodeOpacity(0.94)
    .nodeVisibility(false)
    .enablePointerInteraction(false)
    .linkOpacity(0.36)
    .linkResolution(3)
    .linkDirectionalArrowRelPos(0.84)
    .linkDirectionalArrowColor(edgeColor)
    .linkDirectionalParticleWidth(1)
    .linkDirectionalParticleColor(edgeColor)
    .linkDirectionalParticleSpeed(0.003)
    .warmupTicks(0)
    .cooldownTicks(0)
    .onNodeClick((node) => selectNode(node.id))
    .onNodeHover((node) => {
      state.hover = node?.id || null;
      $("#graph").style.cursor = node ? "pointer" : "grab";
      state.renderer.linkColor(edgeColor).linkWidth(nativeEdgeWidth).linkDirectionalArrowLength(arrowLength).linkDirectionalParticles(particles).linkVisibility(linkVisible);
      updateLabels();
    })
    .linkLabel(edge => {
      if (!["theory", "dependency"].includes(state.mode)) return "";
      const hint = el("div", "import-tooltip");
      hint.dataset.source = endpoint(edge.source);
      hint.dataset.target = endpoint(edge.target);
      hint.append(el("strong", "", title(state.model.byId.get(endpoint(edge.source)))),
        el("span", "", `→ ${title(state.model.byId.get(endpoint(edge.target)))}`),
        el("small", "", t("Module import · click to open dependent")));
      return hint.outerHTML;
    })
    .onLinkHover(edge => { $("#graph").style.cursor = edge ? "pointer" : state.hover ? "pointer" : "grab"; })
    .onLinkClick(edge => { if (["theory", "dependency"].includes(state.mode)) selectNode(endpoint(edge.target)); })
    .onNodeDrag(() => {
      state.dragging = true;
      state.layers?.setDragging(true);
      updateVisualLevel();
      stopRotation();
    })
    .onNodeDragEnd((node) => {
      state.dragging = false;
      state.layers?.setDragging(false);
      node.fx = node.x;
      node.fy = node.y;
      node.fz = node.z;
      state.positions[node.id] = { x: node.x, y: node.y, z: node.z };
      state.importCache = state.bundleCache = null;
      rebuildScene();
      buildLabels();
    })
    .onBackgroundClick(() => {
      if (performance.now() - state.overlayClickTime < 250) return;
      if (state.selected) state.branch ? focusBranch(state.branch) : returnToOverview();
    });
  state.renderer.renderer().setPixelRatio(Math.min(window.devicePixelRatio, 2));
  const controls = state.renderer.controls();
  controls.enableDamping = true;
  controls.dampingFactor = 0.1;
  controls.autoRotateSpeed = 0.35;
  controls.minDistance = 65;
  controls.maxDistance = 6500;
  controls.addEventListener("start", stopRotation);
  controls.addEventListener("start", () => wakeRenderer());
  controls.addEventListener("change", () => {
    wakeRenderer(250);
    updateVisualLevel();
    positionLabels();
  });
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) state.renderer.pauseAnimation();
    else wakeRenderer();
  });
  const initial = new URLSearchParams(location.hash.slice(1));
  if (initial.get("palette") === "reuse") state.palette = "reuse";
  if (state.reuseBands.some(b => b.id === initial.get("reuse"))) state.reuseFocus = initial.get("reuse");
  if (FAMILIES.some((f) => f.id === initial.get("family")))
    { state.family = initial.get("family"); state.mode = "structure"; }
  if (["theory", "structure", "dependency"].includes(initial.get("mode")))
    state.mode = initial.get("mode");
  if (state.mode === "theory" && state.branches.groups.some(group => group.id === initial.get("branch"))) state.branch = initial.get("branch");
  if (state.theory.components.some(c => c.id === initial.get("component"))) state.component = initial.get("component");
  if (
    state.mode === "structure" &&
    state.bundles.some((b) => b.key === initial.get("bundle"))
  )
    state.bundle = initial.get("bundle");
  if (Object.hasOwn(METRICS, initial.get("metric")))
    state.metric = initial.get("metric");
  $("#architecture-metric").value = state.metric;
  state.positions =
    state.mode === "theory"
      ? state.theoryPositions
      : state.mode === "dependency"
        ? state.architecturePositions
        : state.structurePositions;
  if (["1", "2", "all"].includes(initial.get("depth")))
    state.depth = initial.get("depth");
  state.context = initial.has("context") ? initial.get("context") !== "0" : false;
  if (initial.has("types"))
    state.types = initial
      .get("types")
      .split(",")
      .filter((type) => globalThis.TrureturingRelations.TYPES.includes(type));
  const resize = () => {
    wakeRenderer();
    document.documentElement.style.setProperty(
      "--atlas-header-height",
      `${$(".atlas-header").getBoundingClientRect().height}px`,
    );
    state.renderer
      .width($("#graph").clientWidth)
      .height($("#graph").clientHeight);
    updateVisualLevel();
    positionLabels();
  };
  resizeObserver = new ResizeObserver(resize);
  resizeObserver.observe($("#graph"));
  resizeObserver.observe($(".atlas-header"));
  let researchResize;
  window.addEventListener("resize", () => {
    clearTimeout(researchResize);
    if (state.mode === "frontier" || (["theory", "dependency"].includes(state.mode) && !state.selected && !state.branch && !state.component))
      researchResize = setTimeout(() => frameNodes(overviewNodes()), 100);
  });
  resize();
  renderGraph();
  renderWiki();
  $("#loading").hidden = true;
  state.startup.readyMs = performance.now();
  requestAnimationFrame(() => {
    frameNodes(overviewNodes());
    const initialNode = initial.get("node") || LEGACY_ROUTE_ANCHORS[initial.get("route")];
    if (initialNode) selectNode(initialNode, initial.get("tab"));
  });
  // Read-only telemetry for local rendering and interaction verification.
  window.atlasDiagnostics = ({ includeGraph = false } = {}) => ({
    ...(includeGraph ? {
      nodeIds: currentNodes.map(n => n.id),
      edgePairs: state.renderer.graphData().links.map(e => [e.source.id || e.source, e.target.id || e.target]),
    } : {}),
    nodes: currentNodes.length,
    edges: state.renderer.graphData().links.length,
    selected: state.selected,
    hover: state.hover,
    family: state.family,
    mode: state.mode,
    branch: state.branch,
    reuseFocus: state.reuseFocus,
    reuseBands: state.reuseBands.map(band => ({...band,count:currentNodes.filter(n=>reuseBand(n.id).id===band.id).length})),
    layout: state.mode === "theory" ? "atlas-connected-flow-preview-v1" : state.mode === "dependency" ? "atlas-stable-family-depth" : "published-concept-families",
    flowPrimary: includeGraph ? [...state.flowPrimary].map(([target,source])=>[source,target]) : undefined,
    lineages: includeGraph ? state.branches.groups.map(g=>({id:g.id,ids:g.ids})) : undefined,
    nativeCurves: includeGraph && state.selected ? state.renderer.graphData().links.filter(e=>e.__curve).map(e=>({source:endpoint(e.source),target:endpoint(e.target),midpoint:e.__curve.getPoint(.5)})) : undefined,
    performance: { modeTimings: state.modeTimings, topologyRevision: state.topologyRevision,
      render: {...state.renderer.renderer().info.render}, nativeNodes: state.renderer.graphData().nodes.filter(n => n.__threeObj?.visible).length },
    theory: { nodes: state.theory.nodes.length, edges: state.theory.edges.length, components: state.theory.components.length, largestComponent: state.theory.components[0]?.ids.length || 0, isolated: state.theory.isolated, roots: state.theory.roots, maxDepth: state.theory.maxDepth, component: state.component },
    admission: state.model.admission,
    visibleEdges: batchedImports() ? state.layers.diagnostics().batchedImports : state.renderer.graphData().links.filter(linkVisible).length,
    problem: state.problem,
    researchQuestions: state.research?.problems.size || 0,
    researchAnchors: state.research?.byNode.size || 0,
    researchError: state.researchError,
    startup: state.startup,
    visuals: {
      ...state.layers?.diagnostics({ includeGraph }),
      ...(includeGraph && batchedImports() ? { importSamples: state.layers.diagnostics({includeGraph:true}).importSamples.map(sample=>({...sample,screen:state.renderer.graph2ScreenCoords(sample.midpoint.x,sample.midpoint.y,sample.midpoint.z)})) } : {}),
      error: state.layerError,
      bundle: state.bundle,
      spineEdges: state.mode === "theory" ? state.flowPrimary.size : state.scaffold.spine.size,
      lod: state.lod,
      nodeResolution: state.nodeResolution,
    },
    changes: state.changes
      ? {
          kind: state.changes.kind,
          added: state.changes.added.size,
          changed: state.changes.changed.size,
          edgesAdded: state.changes.edgesAdded.size,
          active: state.showChanges,
        }
      : null,
    relatedNodes: state.related?.ids.size || 0,
    relatedEdges: state.related?.edges.length || 0,
    metric: state.metric,
    architecture: state.selected
      ? state.architecture.metrics.get(state.selected)
      : null,
    historySnapshots: state.history.length,
    positions: Object.fromEntries(
      state.renderer.graphData().nodes.map((n) => [
        n.id,
        {
          x: n.x,
          y: n.y,
          z: n.z,
          ...(includeGraph ? { reach: state.architecture.metrics.get(n.id)?.reach || 0, color: color(n), highlighted: reuseMatches(n.id) } : {}),
          ...(includeGraph && n.__threeObj ? { mesh: n.__threeObj.position.toArray(), meshColor: n.__threeObj.material?.color?.getHexString() } : {}),
          screen: state.renderer.graph2ScreenCoords(n.x, n.y, n.z),
        },
      ]),
    ),
    camera: state.renderer.camera().position.toArray(),
  });
  import("./atlas-scene.mjs?v=points-v1")
    .then(({ createAtlasScene }) => {
      state.layers = createAtlasScene(state.renderer, $("#graph"), {
        select(item) {
          state.overlayClickTime = performance.now();
          if (!item) { if (state.selected) returnToOverview(); return; }
          if (item.type === "node") selectNode(item.id);
          else if (item.type === "import") {
            if (state.hover) return;
            state.overlayClickTime = performance.now(); selectNode(endpoint(item.edge.target));
          }
          else if (item.type === "bundle") selectBundle(item.key);
          else if (item.type === "research") selectProblem(item.key);
        },
        hover(item, event) {
          if (!state.selected) {
            const hover = item?.type === "node" ? item.id : null;
            if (state.hover !== hover) { state.hover = hover; updateLabels(); }
          }
          const tooltip = $("#scene-tooltip");
          if (item?.type === "node") { tooltip.hidden = true; $("#graph").style.cursor = "pointer"; return; }
          if (item?.type === "import" && state.hover) item = null;
          tooltip.hidden = !item;
          if (!item) { $("#graph").style.cursor = state.hover ? "pointer" : "grab"; return; }
          if (item.type === "import") {
            tooltip.replaceChildren(el("strong", "", title(state.model.byId.get(endpoint(item.edge.source)))),
              el("span", "", `→ ${title(state.model.byId.get(endpoint(item.edge.target)))}`));
            tooltip.dataset.source = endpoint(item.edge.source); tooltip.dataset.target = endpoint(item.edge.target);
            $("#graph").style.cursor = "pointer";
          } else tooltip.textContent = `${item.title} / ${item.count} ${item.type === "research" ? "released foundations / research association" : "module imports"}`;
          const rect = $("#graph").getBoundingClientRect();
          tooltip.style.left = `${Math.min(Math.max(16, event.clientX - rect.x + 12), rect.width - 296)}px`;
          tooltip.style.top = `${Math.min(event.clientY - rect.y + 16, rect.height - 110)}px`;
        },
      });
      $("#toggle-bundles").disabled = false;
      rebuildScene();
      positionLabels();
    })
    .catch((error) => {
      state.layerError = error.message;
    });
  // The full explorer also defers archive work until a requested feature needs it.
  if (state.mode === "frontier") ensureResearch();
  $("#toggle-changes").disabled = false;
  $("#toggle-changes").title = "Load latest release changes";
  $("#release-change-note").textContent = "Release history";
}

let researchPromise = null, changesPromise = null, historyPromise = null;
function ensureNodeDetails(id) {
  if (state.detailLoading.has(id) || state.detailReady.has(id)) return;
  state.detailLoading.add(id);
  state.loadDetails(id).then(node => {
    Object.assign(state.graph.nodes.find(n => n.id === id), node);
    Object.assign(state.model.byId.get(id), node);
    state.detailReady.add(id);
  }).catch(error => state.detailErrors.set(id, error.message))
    .finally(() => {
      state.detailLoading.delete(id);
      if (state.selected === id) renderWiki();
    });
}
function ensureResearch() {
  if (state.research) return Promise.resolve(state.research);
  if (researchPromise) return researchPromise;
  state.researchError = null;
  researchPromise = loadResearch(new URL("./", location.href), state.model,
    state.graphDigest, state.graph.source_snapshot)
    .then(research => {
      state.research = research;
      if (state.problem && !research.problems.has(state.problem)) state.problem = null;
      return research;
    })
    .catch(error => { state.researchError = error.message; throw error; })
    .finally(() => {
      researchPromise = null;
      if (state.mode === "frontier") {
        renderGraph(); renderWiki();
        if (!state.selected) frameNodes(currentNodes);
      }
    });
  // Callers can report failure while rendering; no unhandled rejection on mode changes.
  researchPromise.catch(() => {});
  return researchPromise;
}
function ensureHistory() {
  if (state.historyLoaded) return Promise.resolve(state.history);
  if (historyPromise) return historyPromise;
  if (!state.history.length) state.history = [snapshotFromGraph(state.graph, state.graphDigest)];
  historyPromise = loadHistory(new URL("./", location.href),
    state.graph.source_snapshot.truth_release_digest, state.graphDigest)
    .then(snapshots => { if (snapshots.length) state.history = snapshots; state.historyLoaded = true; state.historyError = null; return state.history; })
    .catch(error => { state.historyError = `History verification failed: ${error.message}`; throw error; })
    .finally(() => { historyPromise = null; if (state.tab === "architecture") renderWiki(); });
  historyPromise.catch(() => {});
  if (state.tab === "architecture") renderWiki();
  return historyPromise;
}
function ensureChanges() {
  if (state.changes) return Promise.resolve(state.changes);
  if (changesPromise) return changesPromise;
  const control = $("#toggle-changes"); control.disabled = true;
  $("#release-change-note").textContent = "Loading latest changes…";
  changesPromise = Promise.all([
    loadHistory(new URL("./", location.href), state.graph.source_snapshot.truth_release_digest, state.graphDigest, {limit: 2}),
    ensureResearch(),
  ]).then(([snapshots,research]) => loadReleaseHighlights(snapshots, research.library))
    .then(changes => {
      state.changes = changes; state.changeError = null;
      $("#release-change-note").textContent = changes.kind === "comparable"
        ? `+${format(changes.added.size)} modules · ${format(changes.changed.size)} updated`
        : "No comparable previous release";
      return changes;
    })
    .catch(error => { state.changeError = error.message; $("#release-change-note").textContent = "Change history unavailable · retry"; throw error; })
    .finally(() => { changesPromise = null; control.disabled = Boolean(state.changes && state.changes.kind !== "comparable"); });
  return changesPromise;
}

function renderReleaseDiscover() {
  const changes = state.changes;
  const panel = $("#release-discover");
  panel.hidden = changes?.kind !== "comparable" ||
    !(changes.added.size || changes.changed.size || changes.edgesAdded.size);
  if (panel.hidden) return;
  const topics = addedTopics(changes, state.model);
  $("#release-discover-count").textContent = changes.added.size
    ? `+${changes.added.size} ${changes.added.size === 1 ? "concept" : "concepts"}`
    : changes.changed.size
      ? `${changes.changed.size} updated`
      : `+${changes.edgesAdded.size} import ${changes.edgesAdded.size === 1 ? "connection" : "connections"}`;
  const links = $("#release-discover-links");
  links.hidden = !changes.edgesKnown || !changes.edgesAdded.size ||
    !(changes.added.size || changes.changed.size);
  if (!links.hidden)
    links.textContent = `+${changes.edgesAdded.size} import ${changes.edgesAdded.size === 1 ? "connection" : "connections"}`;
  const root = $("#release-discover-topics");
  root.replaceChildren();
  for (const topic of topics) {
    const group = el("div", "release-topic");
    group.style.setProperty("--topic-color", topic.color);
    group.append(el("h3", "", `${topic.name} · ${topic.nodes.length}`));
    for (const node of topic.nodes)
      group.append(action(title(node), "release-node", () => selectNode(node.id)));
    root.append(group);
  }
  const expanded = false;
  $("#release-discover-toggle").setAttribute("aria-expanded", String(expanded));
  $("#release-discover-body").hidden = !expanded;
  icons();
}
function renderChanges(root) {
  const changes = state.changes;
  root.append(
    el("p", "eyebrow", t("Latest release")),
    el("h2", "", t("What changed")),
    el(
      "p",
      "wiki-intro",
      t("+{0} modules · {1} content updates · {2} dependencies", changes.added.size, changes.changed.size, changes.edgesKnown ? "+" + changes.edgesAdded.size : t("Unrecorded")),
    ),
  );
  for (const [label, ids] of [
    ["NEW CONCEPTS", changes.added],
    ["UPDATED CONTENT", changes.changed],
  ]) {
    root.append(el("h3", "section-label spaced", t(label) + " / " + ids.size));
    for (const id of ids) {
      const node = state.model.byId.get(id);
      if (node) root.append(nodeButton(node));
    }
  }
  if (!changes.contentKnown)
    root.append(
      el("p", "wiki-intro", "Comparable content history is unavailable."),
    );
  root.append(
    el(
      "p",
      "wiki-intro",
      `${changes.retired.size} concepts absent from this release / ${changes.edgesRemoved?.length ?? "Unknown"} removed dependencies`,
    ),
  );
  const evolution = el("a", "research-link", "Across releases");
  evolution.href = "evolution.html#view=time";
  const library = el("a", "research-link", "Content history");
  library.href = "library-history.html";
  root.append(evolution, library);
}

function selectComponent(id) {
  rememberView();
  state.reuseFocus = null;
  state.hover = null;
  state.component = id;
  state.branch = null;
  state.selected = null;
  state.family = null;
  state.bundle = null;
  state.changesPanel = false;
  state.mode = "theory";
  state.positions = state.theoryPositions;
  stopRotation();
  renderGraph(); renderWiki(); frameNodes(overviewNodes());
}
function focusIsolated() {
  rememberView();
  stopRotation();
  frameNodes(state.isolatedNodes);
}
function branchEntrances() {
  return state.branches.groups;
}
function focusBranch(id) {
  const group = state.branches.groups.find(group => group.id === id);
  if (!group) return;
  rememberView();
  state.branch = id; state.selected = null; state.component = null; state.family = null;
  state.hover = null; state.changesPanel = false;
  stopRotation(); renderGraph(); renderWiki(); frameNodes(overviewNodes());
}
function renderExplorePath() {
  const root = $("#explore-path"); root.replaceChildren();
  const branch = state.branches.groups.find(group => group.id === state.branch);
  root.append(action(t("Whole graph"), "", returnToOverview));
  if (branch) {
    root.append(el("span", "", " / "), action(t("Branch"), "", () => focusBranch(branch.id)));
  } else if (state.family) root.append(el("span", "", ` / ${t(FAMILIES.find(f=>f.id===state.family).name)}`));
  if (state.selected) root.append(el("span", "", ` / ${t("Module")}`));
  root.hidden = state.mode === "frontier";
}
function renderTheory(root) {
  const group = state.theory.components.find(c => c.id === state.component);
  let graphDetails = root, connections = root;
  if (group) {
    root.append(el("p", "eyebrow", t("THE PUBLISHED DEPENDENCY DAG")),
      el("h2", "", group.label),
      el("p", "wiki-intro", t("Published modules with checked declarations and their module imports. Follow branches, shared prerequisites and joins.")));
  } else {
    const introduction = atlasIntroduction.cloneNode(true);
    const explanation = introduction.querySelector(".atlas-explore");
    explanation.remove();
    discovery(root);
    const history = introduction.querySelector("#evolution");
    const evidence = el("p", "release-evidence", t("Source commit") + " · " + state.graph.source_snapshot.source_commit.slice(0,12));
    const declarations = state.model.nodes.reduce((n, item) => n + (item.lean?.theorem_count || 0), 0);
    evidence.append(el("br"), t("{0} theorems",format(declarations)));
    history.append(evidence);
    root.append(history);
    installGrowth(root);
    graphDetails = el("details", "atlas-details");
    graphDetails.append(el("summary", "", t("About this graph")),
      introduction, explanation);
    connections = el("details", "atlas-details");
    connections.open = false;
    connections.append(el("summary", "", t("Start with shared structures")),
      el("p", "wiki-intro", t("These are the modules reused by the largest number of later modules. Select one to see its direct neighborhood.")));
    root.append(graphDetails, connections);
  }
  const facts = el("dl", "dag-facts");
  for (const [value, label] of [[currentNodes.length, "Modules"], [state.renderer.graphData().links.length, "Dependencies"], [group ? 1 : state.theory.components.length, "Connected components"], [group ? Math.max(...currentNodes.map(n => state.architecture.metrics.get(n.id).depth)) : state.theory.maxDepth, "Maximum dependency depth"]]) {
    const item = el("div"); item.append(el("dt", "", t(label)), el("dd", "", format(value))); facts.append(item);
  }
  if (group) graphDetails.append(facts);
  else root.insertBefore(facts, root.querySelector(".atlas-details"));
  if (!group) {
    const scope = el("div", "dag-connectivity");
    scope.append(el("p", "", t("{0} components with imports · {1} unconnected modules", format(state.theory.components.length - state.theory.isolated), format(state.theory.isolated))));
    if (state.isolatedNodes.length) scope.append(action(t("Locate unconnected modules →"), "research-link", focusIsolated));
    graphDetails.append(scope);
  }
  graphDetails.append(el("p", "theory-scope", t("The opening camera frames the main connected structure. Fit entire graph includes the smaller components and unconnected modules; every module and import is loaded throughout.")));
  if (group) root.append(action(t("Return to the whole DAG"), "research-link", () => selectComponent(null)));
  else connections.append(action(t("Focus the largest connected component · {0} modules", format(state.theory.components[0].ids.length)), "research-link", () => selectComponent(state.theory.components[0].id)));
  connections.append(el("h3", "section-label spaced", t("SHARED PREREQUISITES")));
  rankedNodes(currentNodes, state.architecture, "reach").slice(0, 8).forEach(node => connections.append(nodeButton(node, t("{0} downstream modules · {1} direct dependents", state.architecture.metrics.get(node.id).reach, state.architecture.metrics.get(node.id).direct))));
  const components = el("details", "dag-components"); components.append(el("summary", "", t("Browse connected components")));
  components.addEventListener("toggle", () => {
    if (!components.open || components.childElementCount > 1) return;
    state.theory.components.filter(c => c.edgeCount).forEach(c => {
      const button = action("", "dag-component", () => selectComponent(c.id));
      button.append(el("strong", "", c.label), el("small", "", t("{0} modules · {1} imports · {2} joins", c.ids.length, c.edgeCount, c.joins.length)));
      components.append(button);
    });
  });
  connections.append(components);
  const joins = (group ? group.joins : state.theory.components.flatMap(c => c.joins)).slice(0, 8);
  if (joins.length) {
    connections.append(el("h3", "section-label spaced", t("IMPORT JOINS")),
      el("p", "wiki-intro", t("These modules import multiple prerequisites. Open Architecture to inspect their directed import paths.")));
    joins.forEach(id => connections.append(nodeButton(state.model.byId.get(id), t("{0} direct prerequisites", state.architecture.parents.get(id).size))));
  }
  const evolution = el("a", "research-link", t("See how the structure evolved →")); evolution.href = "#evolution";
  root.append(evolution);
}

function renderArchitectureOverview(root) {
  root.append(
    el("p", "eyebrow", "ARCHITECTURE / CURRENT RELEASE"),
    el("h2", "", "What the structure rests on."),
    el(
      "p",
      "wiki-intro",
      `${state.architecture.nodeCount.toLocaleString()} modules / ${state.architecture.domainCount} domains`,
    ),
  );
  const history = el(
    "a",
    "research-link",
    state.historyLoaded ? `Evolution / ${state.history.length} recorded observations` : "Evolution / browse release observations",
  );
  history.href = "evolution.html";
  root.append(history);
  root.append(
    el("h3", "section-label spaced", METRICS[state.metric].toUpperCase()),
  );
  const ranking = el("div", "architecture-ranking");
  const nodes = rankedNodes(currentNodes, state.architecture, state.metric);
  const rest = el("details");
  rest.append(el("summary", "", `All ranked modules / ${nodes.length}`));
  const rankRow = (node, index) => {
    const metrics = state.architecture.metrics.get(node.id);
    const button = action("", "architecture-rank", () => {
      selectNode(node.id);
      state.tab = "architecture";
      renderWiki();
    });
    const copy = el("span");
    copy.append(
      el("strong", "", title(node)),
      el(
        "small",
        "",
        `${metrics.reach} supported / ${metrics.coverage} domains`,
      ),
    );
    button.append(
      el("span", "", String(index + 1).padStart(2, "0")),
      copy,
      el("b", "", metrics[state.metric].toLocaleString()),
    );
    return button;
  };
  nodes.slice(0, 12).forEach((node, index) => ranking.append(rankRow(node, index)));
  rest.addEventListener("toggle", () => {
    if (!rest.open || rest.childElementCount > 1) return;
    nodes.slice(12).forEach((node, index) => rest.append(rankRow(node, index + 12)));
    icons();
  });
  ranking.append(rest);
  root.append(
    ranking,
    el(
      "p",
      "architecture-provenance",
      "Admitted module-import graph / recomputed view metrics / domain coverage from rendered imports",
    ),
  );
}

function renderArchitectureNode(root, node) {
  const metrics = state.architecture.metrics.get(node.id);
  metricFacts(root, metrics);
  root.querySelector(".architecture-share").textContent = t("Supports {0}% of the knowledge graph", (metrics.share * 100).toFixed(2));
  const prerequisites = [...state.architecture.parents.get(node.id)];
  if (prerequisites.length) {
    const imports = el("details", "dag-import-join");
    imports.append(el("summary", "", t("Direct prerequisites · {0}", prerequisites.length)));
    prerequisites.forEach(id => imports.append(nodeButton(state.model.byId.get(id))));
    root.append(imports);
  }
  const pathHost = el("div", "architecture-paths");
  domainDistribution(root, metrics, (domain) => {
    pathHost.replaceChildren(el("h3", "section-label", domain));
    const targets = [...state.architecture.descendants.get(node.id)].filter(
      (id) => (state.model.byId.get(id).domain || "Unclassified") === domain,
    );
    for (const id of targets) {
      const details = el("details");
      details.append(el("summary", "", title(state.model.byId.get(id))));
      details.addEventListener("toggle", () => {
        if (!details.open || details.querySelector("ol")) return;
        const path = directedPath(state.architecture, node.id, id);
        if (!path) return;
        const list = el("ol");
        for (const key of path) {
          const row = el("li");
          row.append(
            action(title(state.model.byId.get(key)), "", () => {
              selectNode(key);
              state.tab = "architecture";
              renderWiki();
            }),
          );
          list.append(row);
        }
        details.append(list);
      });
      pathHost.append(details);
    }
  });
  root.append(pathHost);
  if (state.historyLoaded) evolutionPanel(root, state.history, node.id, {
    metric: state.metric, error: state.historyError,
  });
  else {
    if (state.historyError) root.append(el("p", "architecture-provenance", state.historyError));
    const load = action(historyPromise ? "Loading release history…" : state.historyError ? "Retry release history" : "Load this module’s release history", "research-link", () => { ensureHistory(); });
    load.disabled = Boolean(historyPromise);
    root.append(load);
  }
  const history = el("a", "research-link", "Open evolution workspace");
  history.href = `evolution.html#node=${encodeURIComponent(node.id)}&metric=${state.metric}`;
  const wiki = el("a", "research-link", "Open concept Wiki");
  wiki.href = node.knowledge_page;
  root.append(
    history,
    wiki,
    el(
      "p",
      "architecture-provenance",
      "Reuse counts each dependent module once, including indirect dependencies.",
    ),
  );
}

$("#architecture-metric").addEventListener("change", (event) => {
  state.metric = event.target.value;
  renderGraph();
  renderWiki();
});
$("#previous-view").addEventListener("click", previousView);
$("#toggle-bundles").addEventListener("click", () => {
  state.showBundles = !state.showBundles;
  $("#toggle-bundles").setAttribute("aria-pressed", String(state.showBundles));
  updateVisualLevel();
  positionLabels();
});
function showChangesPanel() {
  rememberView();
  const wasTheory = state.mode === "theory";
  if (wasTheory) {
    state.mode = "dependency";
    state.component = null;
    state.family = null;
    state.positions = state.architecturePositions;
  }
  state.showChanges = true;
  state.changesPanel = true;
  state.selected = null;
  state.bundle = null;
  $("#toggle-changes").setAttribute("aria-pressed", "true");
  renderGraph();
  renderWiki();
  if (wasTheory) frameNodes(currentNodes);
}
$("#toggle-changes").addEventListener("click", async () => {
  if (!state.changes) {
    try { await ensureChanges(); }
    catch { return; }
  }
  if (state.changes?.kind !== "comparable") {
    $("#release-change-note").textContent = "No comparable previous release";
    return;
  }
  if (!state.showChanges || !state.changesPanel) {
    showChangesPanel();
    return;
  }
  state.showChanges = false;
  state.changesPanel = false;
  $("#toggle-changes").setAttribute("aria-pressed", "false");
  renderGraph();
  renderWiki();
});
$("#release-discover-toggle").addEventListener("click", () => {
  const toggle = $("#release-discover-toggle");
  const expanded = toggle.getAttribute("aria-expanded") !== "true";
  toggle.setAttribute("aria-expanded", String(expanded));
  $("#release-discover-body").hidden = !expanded;
});
$("#release-discover-all").addEventListener("click", () => {
  if (state.changes?.kind !== "comparable") return;
  showChangesPanel();
});

document
  .querySelectorAll("[data-mode]")
  .forEach((button) =>
    button.addEventListener("click", () => setMode(button.dataset.mode)),
  );
$("#zoom-in").addEventListener("click", () => zoom(0.76));
$("#zoom-out").addEventListener("click", () => zoom(1.3));
$("#release-change-note").addEventListener("click", event => {
  event.preventDefault();
  if (!state.model) return;
  if (!$("#evolution")) selectComponent(null);
  const section = $("#evolution");
  section.open = true;
  section.scrollIntoView({block: 'nearest'});
});
function returnToOverview() {
  if (state.mode === "theory") { selectComponent(null); return; }
  rememberView();
  state.reuseFocus = null;
  state.branch = null;
  state.hover = null;
  if (state.mode === "dependency") {
    state.selected = null; state.family = null; state.component = null;
    state.bundle = null; state.changesPanel = false;
    stopRotation(); renderGraph(); renderWiki(); frameNodes(overviewNodes());
  }
  else setFamily(null);
}
$("#fit-all").addEventListener("click", () => {
  if (!state.renderer) return;
  rememberView(); state.branch = null; state.hover = null;
  renderGraph(); renderWiki(); stopRotation(); frameNodes(currentNodes); buildLabels();
});
$("#reset-camera").addEventListener("click", returnToOverview);
$("#back-to-all").addEventListener("click", () => {
  if (state.selected && state.branch) focusBranch(state.branch);
  else returnToOverview();
});
$("#close-wiki").addEventListener("click", () =>
  state.selected && state.branch ? focusBranch(state.branch) : ["theory", "dependency"].includes(state.mode) ? returnToOverview() : state.selected ? setFamily(state.family) : setFamily(null),
);
$("#rotate-camera").addEventListener("click", () => {
  if (!state.renderer) return;
  state.rotating = !state.rotating;
  state.renderer.controls().autoRotate = state.rotating;
  wakeRenderer();
  $("#rotate-camera").setAttribute("aria-pressed", String(state.rotating));
});
$("#about-atlas").addEventListener("click", () => {
  $("#map-note").hidden = !$("#map-note").hidden;
});
$("#close-note").addEventListener("click", () => {
  $("#map-note").hidden = true;
});
$("#concept-query").addEventListener("input", () => { limit = 8; showSearch(); });
$("#concept-query").addEventListener("focus", showSearch);
$("#concept-query").addEventListener("keydown", (event) => {
  if (event.key === "ArrowDown") {
    const first = $("#search-results .concept-row");
    if (first) {
      event.preventDefault();
      first.focus();
    }
  }
});
$("#search-results").addEventListener("keydown", (event) => {
  const buttons = [...$("#search-results").querySelectorAll("button, a")],
    index = buttons.indexOf(document.activeElement);
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    buttons[
      (index + (event.key === "ArrowDown" ? 1 : buttons.length - 1)) %
        buttons.length
    ]?.focus();
  }
});
$("#concept-search").addEventListener("submit", (event) => {
  event.preventDefault();
  if (!state.model) return;
  showSearch();
  $("#search-results .concept-row")?.click();
});
document.addEventListener("pointerdown", (event) => {
  if (!event.target.closest(".search")) {
    $("#search-results").hidden = true;
    $("#concept-query").setAttribute("aria-expanded", "false");
  }
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    const searching = !$("#search-results").hidden;
    $("#search-results").hidden = true;
    $("#concept-query").setAttribute("aria-expanded", "false");
    $("#map-note").hidden = true;
    if (!searching && state.selected) $("#close-wiki").click();
  }
});
const legacyView = new URLSearchParams(location.hash.slice(1));
if (legacyView.get("mode") === "frontier") openQuestions(legacyView.get("problem"));
else load().catch((error) => {
  $("#loading").classList.add("is-error");
  $("#loading-message").textContent = "The Atlas is unavailable";
  $("#loading-detail").textContent = error.message;
  const link = el("a", "", "Open the static Library");
  link.href = "knowledge/";
  $("#loading").append(link);
  $("#release-state").textContent = "Unavailable";
  $("#wiki-content").replaceChildren(
    el("h2", "", "Concept wiki unavailable"),
    el("p", "muted", "The published graph could not be loaded."),
  );
  console.error(error);
});
