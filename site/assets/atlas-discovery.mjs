import { title } from "./atlas-public-core.mjs?v=lean-admission-v2";

export const fibonacci = "D5/S1/Recurrence/GoldenFibDivisibility";
export function hasFormula(node) {
  return node?.id === fibonacci && node.lean?.source_sha256 ===
    "sha256:24a13beb6173da3792c9eaff99ff6648d0214a7feb261b0f74bb3d285c070f70";
}

export function sourceUrl(node, source) {
  if (!/^[\w.-]+\/[\w.-]+$/.test(source.source_repo || "") ||
      !/^[a-f0-9]{40}$/.test(source.source_commit || "") ||
      !node.repo_path?.endsWith(".lean") || node.repo_path.split("/").includes("..")) return null;
  return "https://github.com/" + source.source_repo + "/blob/" + source.source_commit +
    "/" + node.repo_path.split("/").map(encodeURIComponent).join("/");
}

export function viewHash(state) {
  // Legacy Spaces opens the unfiltered dependency view at the canonical home URL.
  if (!state.selected && !state.family && !state.component && !state.bundle &&
      !state.branch && !state.reuseFocus && state.palette !== "reuse") return "";
  const params = new URLSearchParams();
  if (state.selected) {
    params.set("node", state.selected);
    if (state.tab !== "overview" || state.mode === "dependency") params.set("tab", state.tab);
    if (state.depth !== "1") params.set("depth", state.depth);
    if (state.context) params.set("context", "1");
    if (state.types.join(",") !== globalThis.TrureturingRelations?.TYPES?.join(","))
      params.set("types", state.types.join(","));
  }
  if (state.mode !== "theory") params.set("mode", state.mode);
  if (state.mode === "dependency") params.set("metric", state.metric);
  for (const key of ["family", "component", "bundle", "branch"])
    if (state[key]) params.set(key, state[key]);
  if (state.reuseFocus) params.set("reuse", state.reuseFocus);
  if (state.palette === "reuse") params.set("palette", "reuse");
  return params.size ? "#" + params : "";
}

const aliases = new Map([
  ["φ", "golden"], ["ϕ", "golden"], ["黄金比例", "golden"], ["ζ", "zeta"],
  ["ζ(s)", "zeta"], ["黎曼", "riemann"], ["素数", "prime"], ["质数", "prime"],
  ["斐波那契", "fibonacci"], ["f_n", "fibonacci"], ["fₙ", "fibonacci"],
  ["熵", "entropy"], ["量子", "quantum"], ["格", "lattice"], ["模形式", "modular form"],
]);
const normalize = text => text.toLowerCase().replace(/[._/\\-]+/g, " ").trim();

export function queryTerms(query) {
  const raw = query.trim().toLowerCase();
  return normalize(aliases.get(raw) || raw).split(/\s+/).filter(Boolean);
}

export function searchIndex(model) {
  return model.nodes.map(node => ({
    node, name: normalize(title(node)), id: normalize(node.id),
    words: normalize([node.domain, node.human_abstract, hasFormula(node) ? "fib_dvd_iff" : ""].join(" ")),
    uses: model.children.get(node.id)?.size || 0,
  }));
}

export function findModules(index, query, filter = "all", extra = new Map()) {
  const terms = queryTerms(query);
  if (!terms.length || filter === "questions") return [];
  const key = terms.join(" ");
  const rows = [];
  for (const {node, name, id, words, uses} of index) {
    if (filter === "theorems" && !node.lean?.theorem_count) continue;
    if (filter === "definitions" && node.lean?.theorem_count) continue;
    const names = extra.get(node.id) || node.lean_declarations?.map(d => d.name) || [];
    const declaration = names.find(value => terms.every(term => normalize(value).includes(term)));
    if (filter === "lean" && !declaration && !id.includes(key)) continue;
    const score = name === key || id === key ? 0 : declaration ? 1 :
      name.startsWith(key) ? 2 : name.includes(key) ? 3 :
      terms.every(term => name.includes(term) || id.includes(term) || words.includes(term)) ? 4 : 9;
    if (score < 9) rows.push({node, declaration, score, uses});
  }
  return rows.sort((a,b) => a.score - b.score || Number(hasFormula(b.node)) - Number(hasFormula(a.node)) ||
    b.uses - a.uses || a.node.id.localeCompare(b.node.id));
}
