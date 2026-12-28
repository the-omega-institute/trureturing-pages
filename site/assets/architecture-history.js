import { archivedNodeURL } from './library-routes.mjs';
import { SUBJECTS } from './mathematical-subjects.mjs';
import { t } from './i18n.mjs';
import { growthHistory } from './evolution-growth.mjs?v=history-v2';
import { mountGrowth } from './evolution-growth-view.mjs';
import { mountReleaseChanges } from './evolution-changes.mjs';
import { annotateScene, readableName, groupContext, releaseInsights } from "./evolution-labels.mjs";
import {
  METRICS,
  loadHistory,
  snapshotFromGraph,
  sha256,
} from "./architecture-core.mjs?v=history-v2";
import {
  metricFacts,
  domainDistribution,
  evolutionPanel,
} from "./architecture-ui.mjs";
import { FAMILIES } from "./atlas-public-core.mjs";
import {
  dependencyScene,
  releaseDelta,
  lineageIds,
} from "./evolution-core.mjs";
import { mountEvolution } from "./evolution-map.js";
import { loadLibrary } from "./library-core.mjs?v=archive-storage-v1";

const $ = (s) => document.querySelector(s),
  initial = new URLSearchParams(location.hash.slice(1));
const el = (tag, text, className) => {
  const n = document.createElement(tag);
  if (text !== undefined) n.textContent = text;
  if (className) n.className = className;
  return n;
};
let snapshots = [],
  nodes = [],
  selected = initial.get("node"),
  observation = 0,
  mode = initial.get("view") === "dependency" ? "dependency" : "time",
  growth,
  expanded = null,
  scene,
  universe = [],
  changesOnly = true,
  player = null;
const metric = Object.hasOwn(METRICS, initial.get("metric"))
  ? initial.get("metric")
  : "reach";
function selectGroup(group) {
  stop();
  if (group.observation !== undefined && group.observation !== observation) {
    observation = group.observation;
    $("#lineage-release").value = observation;
    renderMap();
  }
  const candidates = group.changedNodes?.length ? group.changedNodes : group.nodes;
  const current = new Set(snapshots[observation].nodes.map(n => n.id));
  const node = candidates.filter(n => current.has(n.id)).sort((a,b) => b.reach-a.reach)[0];
  if (node) selectNode(node.id);
}
const renderer = mountEvolution($("#evolution-map"), {onSelect: selectGroup});
const growthRenderer = mountGrowth($('#evolution-growth'), {
  onSelect: selectGroup,
  onGroupChange: () => renderDetail(),
  onObserve: index => { $('#lineage-release').value=index; $('#lineage-release').oninput(); },
});
const activeRenderer = () => mode === 'time' ? growthRenderer : renderer;
function stateURL() {
  history.replaceState(
    null,
    "",
    `#${new URLSearchParams({ view: mode, observation: String(observation), ...(selected ? { node: selected } : {}), metric })}`,
  );
}
function search() {
  const q = $("#evolution-search").value.trim().toLowerCase(),
    root = $("#evolution-nodes");
  root.replaceChildren();
  root.hidden = !q;
  if (!q) {
    $("#evolution-results").textContent = "";
    return;
  }
  const matches = nodes.filter((n) =>
    `${n.id} ${n.title} ${n.domain}`.toLowerCase().includes(q),
  );
  $("#evolution-results").textContent = `${matches.length} matching modules`;
  for (const node of matches) {
    const b = el("button", node.title);
    b.type = "button";
    b.setAttribute("aria-pressed", String(node.id === selected));
    b.onclick = () => selectNode(node.id);
    root.append(b);
  }
}
function showGroup(group) {
  const root = $("#lineage-group");
  const version = ++groupVersion, snapshot = snapshots[observation];
  const context = groupContext(group,snapshot);
  if (group.changedNodes?.length) context.examples=group.changedNodes.slice(0,3);
  const family = FAMILIES.find(f => f.id === group.family);
  root.replaceChildren(el("h3", `${t(group.title || readableName(group.domain))} · ${group.nodes.length} modules`));
  root.append(el("p", group.subject ? [...new Set(group.nodes.map(n=>n.domain))].join(' · ') : family?.name || 'Source group', "architecture-provenance"));
  for (const n of context.examples) {
    const button=el('button',n.title,'group-module');button.onclick=()=>selectNode(n.id);root.append(button);
  }
  const explanation=el('p','Loading a representative module’s explanation…','group-explanation');root.append(explanation);
  explanationSnapshot(snapshot).then(data => {
    if(version!==groupVersion || snapshots[observation]!==snapshot || !explanation.isConnected)return;
    const exemplar = context.examples.map(n=>data.graph.nodes.find(x=>x.id===n.id)).find(n=>n?.human_abstract);
    explanation.textContent=exemplar ? `${exemplar.human_title || exemplar.id}: ${exemplar.human_abstract}` : 'No authored explanation is archived for these examples. Open a module to inspect its source.';
  }).catch(()=>{if(version===groupVersion && explanation.isConnected)explanation.textContent='An explanation for this exact observation is unavailable. Module titles and dependencies above remain available.';});
  for (const [label,rows] of [['Builds on',context.incoming],['Supports',context.outgoing]]) {
    const section=el('div',undefined,'group-connections');section.append(el('strong',label));
    for(const item of rows.slice(0,3)) {
      const button=el('button',`${readableName(item.domain)} (${item.ids.length})`,'group-module');
      button.onclick=()=>selectNode(item.ids[0]);section.append(button);
    }
    if(!rows.length)section.append(el('small',context.edgesKnown?'No direct connections outside this group.':'Dependencies were not archived for this observation.'));
    root.append(section);
  }
  if (mode === "dependency" && group.nodes.length > 1) {
    const b = el("button", "Expand domain");
    b.onclick = () => {
      expanded = group.domain;
      renderMap(true);
      renderDetail();
    };
    root.append(b);
  }
  const list = el("details"),
    summary = el("summary", "Modules in this group");
  list.append(summary);
  for (const node of group.nodes.slice().sort((a, b) => b.reach - a.reach)) {
    const b = el("button", node.title, "group-module");
    b.onclick = () => selectNode(node.id);
    list.append(b);
  }
  root.append(list);
}
function selectNode(id) {
  selected = id;
  renderDetail();
  renderMap();
  search();
  stateURL();
}
let detailVersion = 0, groupVersion = 0, libraryPromise;
let contentUpdated = new Set(), contentObservation = -1;
const explanationSnapshot = async (snapshot) => {
  const library = await (libraryPromise ||= loadLibrary(new URL('./', location.href)).catch(error => {libraryPromise=null;throw error;}));
  const index = library.index.entries.findIndex(e => e.truth_release_digest === snapshot.truth_release_digest && e.atlas_graph_digest === snapshot.atlas_graph_digest);
  if (index < 0) throw Error('No matching explanation snapshot');
  return library.snapshot(index);
};
const contentChanges = mountReleaseChanges($('#release-content-changes'), {
  loadSnapshot: explanationSnapshot,
  onChange: (change, index) => {
    if (observation!==index)return;
    contentUpdated = new Set(change.changed.map(n=>n.id));
    contentObservation = index;
    renderMap();
  },
  onSelect: id => {
    selectNode(id);
    $(mode==='time'?'#evolution-growth':'#evolution-map').scrollIntoView({block:'start',behavior:'smooth'});
  },
});
async function renderDetail() {
  const version = ++detailVersion,
    root = $("#evolution-detail"),
    current = snapshots[observation],
    node = current.nodes.find((n) => n.id === selected),
    known = nodes.find((n) => n.id === selected);
  root.replaceChildren();
  if (node) {
    const cohort = mode === 'time' && growthRenderer.groupFor(selected);
    const group = cohort
      ? {...cohort, nodes: current.nodes.filter(n => cohort.presence.get(observation)?.has(n.id))}
      : scene.nodes.find(g=>g.nodes.some(n=>n.id===selected));
    if(group)showGroup(group);
    else {groupVersion++; $("#lineage-group").replaceChildren();}
  } else {groupVersion++; $("#lineage-group").replaceChildren();}
  if (!known) {
    root.append(
      el("h2", "Most reused in this observation"),
      el(
        "p",
        `${current.nodes.length.toLocaleString()} modules / ${current.domain_count} source domains`,
        "architecture-provenance",
      ),
    );
    for (const n of current.nodes
      .slice()
      .sort((a, b) => b.reach - a.reach || a.id.localeCompare(b.id))
      .slice(0, 6)) {
      const button = el("button", undefined, "architecture-rank"),
        label = el("span");
      label.append(
        el("strong", n.title),
        el("small", `${n.coverage} domains / downstream support`),
      );
      button.append(label, el("b", n.reach));
      button.onclick = () => selectNode(n.id);
      root.append(button);
    }
    return;
  }
  root.append(
    el(
      "p",
      node ? "SELECTED OBSERVATION" : "ABSENT FROM THIS OBSERVATION",
      "eyebrow",
    ),
    el("h2", known.title),
  );
  if (node) metricFacts(root, node);
  const links = el("div", undefined, "lineage-detail-links");
  const atlas = el("a", "Current Atlas");
  atlas.href = `atlas.html#${new URLSearchParams({ mode: "dependency", node: selected, metric })}`;
  const research = el("a", "Related research");
  research.href = `conjectures.html#${new URLSearchParams({ node: selected })}`;
  const wiki = el("a", node ? "Release Library" : "Content history");
  wiki.href = node
    ? archivedNodeURL(current.truth_release_digest, selected)
    : `library-history.html#node=${encodeURIComponent(selected)}`;
  if (version !== detailVersion) return;
  links.append(atlas, wiki, research);
  root.append(links);
  evolutionPanel(root, snapshots, selected, { metric, observation, onObserve:index=>{
    $('#lineage-release').value=index;$('#lineage-release').oninput();
  } });
  if (node) domainDistribution(root, node);
  root.append(el("p", selected, "architecture-provenance"));
}
function releaseSummary() {
  const snapshot = snapshots[observation],
    delta = releaseDelta(snapshots[observation - 1], snapshot);
  $("#lineage-release-label").textContent =
    `Observation ${observation + 1} of ${snapshots.length} · ${snapshot.truth_release_digest.slice(7, 19)}`;
  $("#release-change-summary").textContent =
    delta.kind === "baseline"
      ? `Archive baseline / ${snapshot.nodes.length.toLocaleString()} modules / no earlier observation`
      : delta.kind === "analysis-changed"
        ? "Analysis profile changed / structural comparison interrupted"
        : `${delta.added.length ? `+${delta.added.length}` : "0"} modules · ${delta.edgesAdded === null ? "?" : `+${delta.edgesAdded.length}`} imports`;
  if (!snapshot.dependency_edges && mode === "dependency")
    $("#release-change-summary").textContent +=
      " / dependency edges not archived";
  $("#previous-observation").disabled=observation===0;
  $("#next-observation").disabled=observation===snapshots.length-1;
  renderChanges(snapshot);
  contentChanges.update(snapshots[observation - 1], snapshot, observation, snapshots.length);
  const root = $("#release-events");
  root.replaceChildren();
  if (delta.kind === "comparable")
    for (const [name, ids] of [
      ["Added modules", delta.added],
      ["Absent modules", delta.retired],
    ])
      if (ids.length) {
        const d = el("details"),
          summary = el("summary", `${name} (${ids.length})`);
        d.append(summary);
        for (const id of ids) {
          const button = el(
            "button",
            nodes.find((n) => n.id === id)?.title || id,
          );
          button.onclick = () => selectNode(id);
          d.append(button);
        }
        root.append(d);
      }
}
function renderChanges(snapshot) {
  const info=releaseInsights(snapshots[observation-1],snapshot),root=$('#release-insights');root.replaceChildren();
  $('#release-comparison').textContent=observation ? `${observation} → ${observation+1}` : 'Baseline';
  $('#lineage-release').setAttribute('aria-valuetext',$('#release-comparison').textContent);
  if(info.kind!=='comparable') {
    root.append(el('p',info.kind==='baseline' ? 'Starting inventory. Earlier growth cannot be inferred from this archive.' : 'The analysis method changed. This step cannot be used to measure structural growth.'));return;
  }
  const sections=[['Expanded areas',info.areas,'No newly present modules.'],['Foundations gaining reuse',info.reuse,info.edgesKnown?'No existing module gained direct consumers.':'Earlier imports were not archived; reuse changes are unknown.'],['New connections between areas',info.bridges,info.edgesKnown?'No new pair of source domains was connected.':'Earlier imports were not archived; new connections are unknown.']];
  for(const [title,items,empty] of sections) {
    const box=el('section');box.append(el('h3',title));
    for(const item of items.slice(0,3)) {
      let label,id;
      if(item.nodes) {label=`${readableName(item.domain)} · +${item.nodes.length} modules`;id=item.nodes[0].id;}
      else if(item.pairs) {label=`${readableName(item.from)} → ${readableName(item.to)} · ${item.pairs.length} imports`;id=item.pairs[0][1];}
      else {label=`${item.title} · ${item.before} → ${item.after} direct consumers`;id=item.id;}
      const button=el('button',label);button.onclick=()=>selectNode(id);box.append(button);
    }
    if(!items.length)box.append(el('p',empty));
    if(items.length>3)box.append(el('small',`Top 3 of ${items.length}; select a node to explore its connections.`));
    root.append(box);
  }
}

function renderMap(reset = false) {
  if (!snapshots.length) return;
  scene = dependencyScene(snapshots[observation], expanded, universe);
  const updated = contentObservation===observation ? contentUpdated : new Set();
  scene = annotateScene(scene, releaseDelta(snapshots[observation - 1], snapshots[observation]), observation, updated);
  $('#evolution-map').hidden = mode === 'time';
  $('#evolution-growth').hidden = mode !== 'time';
  document.body.dataset.evolutionView = mode;
  $('#lineage-key').replaceChildren();
  for(const family of mode==='time'?SUBJECTS.filter(s=>!s.auxiliary):FAMILIES) {
    const item=el('span',t(family.name));item.style.setProperty('--family-color',family.color);$('#lineage-key').append(item);
  }
  $('#graph-color-help').textContent=mode==='time'?'Color = mathematical field':'Color = source group';
  if (mode === 'time') growthRenderer.update(growth, observation, selected);
  else {
    const insight=releaseInsights(snapshots[observation-1], snapshots[observation]);
    renderer.update(scene, { selectedId: selected, ids: lineageIds(snapshots[observation], selected), reset,
      changesOnly:changesOnly && insight.kind==='comparable' && (insight.changedIds.length>0 || updated.size>0),
      changedIds:new Set([...insight.changedIds,...updated]), reusedIds:new Set(insight.reuse.map(n=>n.id)) });
  }
  document
    .querySelectorAll("[data-lineage]")
    .forEach((b) =>
      b.setAttribute("aria-pressed", String(b.dataset.lineage === mode)),
    );
  $("#lineage-axis-label").textContent =
    mode === "time"
      ? "Releases →"
      : "Prerequisites → consumers";
  $("#lineage-collapse").hidden = !expanded || mode !== "dependency";
  $("#lineage-clear").disabled = !selected;
  document.getElementById("lineage-guide-mode").textContent = mode === "time"
    ? "Prerequisite → consumer"
    : "Prerequisite → consumer";
  releaseSummary();
  stateURL();
}
function stop() {
  clearTimeout(player);
  player = null;
  $("#release-play").setAttribute("aria-label", "Play release evolution");
  $("#release-play").title = "Play release evolution";
  $("#release-play").innerHTML = '<i data-lucide="play"></i>';
  window.lucide?.createIcons();
}
$("#release-play").onclick = () => {
  if (player) {
    stop();
    return;
  }
  $("#release-play").setAttribute("aria-label", "Pause release evolution");
  $("#release-play").title = "Pause release evolution";
  $("#release-play").innerHTML = '<i data-lucide="pause"></i>';
  window.lucide?.createIcons();
  if (observation === snapshots.length - 1) observation = -1;
  const step = () => {
    observation++;
    $("#lineage-release").value = observation;
    renderMap();
    renderDetail();
    if (observation === snapshots.length - 1) stop();
    else player = setTimeout(step, 1600);
  };
  step();
};
$("#lineage-release").oninput = () => {
  stop();
  observation = Number($("#lineage-release").value);
  $("#lineage-group").replaceChildren();
  renderMap();
  renderDetail();
};
$('#show-changes').onchange = () => { changesOnly=$('#show-changes').checked;renderMap(); };
$('#previous-observation').onclick=()=>{if(observation>0){$('#lineage-release').value=observation-1;$('#lineage-release').oninput();}};
$('#next-observation').onclick=()=>{if(observation<snapshots.length-1){$('#lineage-release').value=observation+1;$('#lineage-release').oninput();}};
$("#evolution-search").oninput = search;
$("#lineage-fit").onclick = () => activeRenderer().fit();
$("#lineage-focus-changes").onclick = () => activeRenderer().fitChanges();
$("#lineage-clear").onclick = () => {
  selected = null;
  $("#lineage-group").replaceChildren();
  renderMap();
  renderDetail();
  search();
};
$("#lineage-zoom-in").onclick = () => activeRenderer().zoomBy(1.3);
$("#lineage-zoom-out").onclick = () => activeRenderer().zoomBy(1 / 1.3);
$("#lineage-collapse").onclick = () => {
  expanded = null;
  renderMap(true);
  renderDetail();
};
document.querySelectorAll("[data-lineage]").forEach(
  (b) =>
    (b.onclick = () => {
      mode = b.dataset.lineage;
      renderMap(true);
      renderDetail();
    }),
);
window.addEventListener("pagehide", () => {
  stop();
  renderer.destroy();
  growthRenderer.destroy();
});
document.addEventListener("visibilitychange", () => {
  if (document.hidden) stop();
});

(async () => {
  const response = await fetch("data/pages-atlas-manifest.v1.json", {
    cache: "no-store",
  });
  if (!response.ok) throw new Error(`Atlas manifest HTTP ${response.status}`);
  const manifest = await response.json();
  if (manifest.schema_version !== "pages-atlas-manifest.v1")
    throw new Error("Unsupported Atlas manifest.");
  snapshots = await loadHistory(
    new URL("./", location.href),
    manifest.truth_release_digest,
    manifest.atlas_graph_digest,
  );
  if (!snapshots.length || !snapshots.at(-1).dependency_edges) {
    const response = await fetch("data/pages-atlas-view.v1.json");
    if (!response.ok) throw new Error(`Atlas graph HTTP ${response.status}`);
    const text = await response.text();
    if ((await sha256(text)) !== manifest.atlas_graph_digest)
      throw new Error("Atlas graph digest mismatch.");
    const graph = JSON.parse(text);
    if (
      graph.source_snapshot?.truth_release_digest !==
      manifest.truth_release_digest
    )
      throw new Error("Atlas graph release mismatch.");
    const current = snapshotFromGraph(graph, manifest.atlas_graph_digest);
    if (!snapshots.length) snapshots = [current];
    else snapshots[snapshots.length - 1] = current;
  }
  observation = Math.max(
    0,
    Math.min(
      snapshots.length - 1,
      Number(initial.get("observation") ?? snapshots.length - 1) || 0,
    ),
  );
  growth = growthHistory(snapshots);
  // dependencyScene uses only the union of (domain, depth, id) slots.
  // Retain moves across releases without rescanning every repeated module per frame.
  const slots = new Map();
  for (const snapshot of snapshots) {
    for (const node of snapshot.nodes) {
      const key = JSON.stringify([node.domain, node.depth, node.id]);
      if (!slots.has(key)) slots.set(key, node);
    }
  }
  universe = [...slots.values()];
  const byId = new Map();
  snapshots.forEach((s) => s.nodes.forEach((n) => byId.set(n.id, n)));
  nodes = [...byId.values()].sort(
    (a, b) => b[metric] - a[metric] || a.id.localeCompare(b.id),
  );
  $("#evolution-search").disabled = false;
  $("#lineage-release").max = snapshots.length - 1;
  $("#lineage-release").value = observation;
  $("#lineage-release").disabled = snapshots.length < 2;
  $("#release-play").disabled = snapshots.length < 2;
  $("#evolution-status").textContent =
    `${snapshots.length} verified observations / ${new Set(snapshots.map((s) => s.truth_release_digest)).size} Truth releases / ${nodes.length.toLocaleString()} tracked modules`;
  window.lucide?.createIcons();
  renderMap(true);
  await renderDetail();
  window.architectureHistoryDiagnostics = () => ({
    snapshots: snapshots.length,
    selected,
    nodes: nodes.length,
    observation,
    mode,
    growth: growthRenderer.diagnostics(),
    sceneNodes: scene.nodes.length,
    sceneEdges: scene.edges.length,
  });
})().catch((error) => {
  $("#evolution-status").textContent = `History unavailable: ${error.message}`;
});
