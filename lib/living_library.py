"""Release-bound content, problem dossiers, and a repairable Library projection."""
from __future__ import annotations

import argparse
from collections.abc import Iterable, Iterator
import hashlib
import gzip
from functools import lru_cache
from http.client import IncompleteRead
import io
from itertools import chain
import json
import os
import re
import subprocess
import time
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urljoin, urlsplit
from urllib.request import Request, urlopen

import yaml
from markdown_it import MarkdownIt
from mdit_py_plugins.texmath import texmath_plugin

from lib.knowledge_pages import esc, render_knowledge_site, retire_archived_knowledge_routes, site_header, stable_file_name, write
from lib.literature import problem_source_url, validate_http_url

SCHEMA = "pages-library-history.v1"
SNAPSHOT = "pages-library-snapshot.v1"
DIGEST = re.compile(r"sha256:[a-f0-9]{64}\Z")
SECTIONS = ("Problem", "Motivation", "Gap", "Route", "Falsifier", "Evidence", "Triage", "ASSUMED-UNVERIFIED")
PROBLEM_SOURCES = ("doi", "arxiv_id", "url")
MARKDOWN = MarkdownIt("commonmark", {"html": False}).use(texmath_plugin, delimiters="brackets")
REMOTE_USER_AGENT = "trureturing-pages/1.0"
NATIVE_ARCHIVE = ['cargo', 'run', '--quiet', '--locked', '--manifest-path',
                  str(Path(__file__).resolve().parents[1] / 'tools/publication-control/Cargo.toml'),
                  '--bin', 'pages-archive-cache', '--']


@lru_cache(maxsize=1)
def native_archive_binary():
    """Build once, then reuse the executable for every immutable object."""
    manifest = Path(__file__).resolve().parents[1] / 'tools/publication-control/Cargo.toml'
    metadata = json.loads(subprocess.check_output(['cargo', 'metadata', '--locked', '--no-deps',
        '--format-version', '1', '--manifest-path', str(manifest)]))
    subprocess.run(['cargo', 'build', '--quiet', '--locked', '--manifest-path', str(manifest),
                    '--bin', 'pages-archive-cache', '--bin', 'pages-archive-store'], check=True)
    return str(Path(metadata['target_directory']) / 'debug/pages-archive-cache')


def render_math(renderer, tokens, idx, options, env):
    block = tokens[idx].type != "math_inline"
    tag = "div" if block else "span"
    return f'<{tag} class="math-{ "display" if block else "inline" }">{esc(tokens[idx].content)}</{tag}>'


for math_rule in ("math_inline", "math_block", "math_block_eqno"):
    MARKDOWN.add_render_rule(math_rule, render_math)


class CatalogLoader(yaml.BaseLoader):
    def construct_mapping(self, node, deep=False):
        keys = [key.value for key, _ in node.value]
        if len(set(keys)) != len(keys):
            raise ValueError("Duplicate problem metadata key.")
        mapping = super().construct_mapping(node, deep)
        # Only source fields treat YAML null as absent. Keep all other metadata,
        # including numeric-looking arXiv identifiers, in BaseLoader's text form.
        for key, value in node.value:
            if key.value in PROBLEM_SOURCES and value.tag == "tag:yaml.org,2002:null":
                mapping[key.value] = None
        return mapping


CatalogLoader.add_implicit_resolver(
    "tag:yaml.org,2002:null", re.compile(r"(?:~|null|Null|NULL|)\Z"), ["~", "n", "N", ""])


def digest(raw: bytes) -> str:
    return "sha256:" + hashlib.sha256(raw).hexdigest()


def compress(raw: bytes) -> bytes:
    buffer = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=buffer, mtime=0) as stream:
        stream.write(raw)
    return buffer.getvalue()


def archive_json(entry: dict, raw: bytes) -> dict:
    return json.loads(gzip.decompress(raw) if entry["path"].endswith(".gz") else raw)


def write_bytes(path: Path, content: bytes):
    path.parent.mkdir(parents=True, exist_ok=True)
    temp = path.with_name(path.name + ".tmp")
    temp.write_bytes(content)
    temp.replace(path)


def git(repo: Path, *args: str) -> bytes:
    return subprocess.check_output(["git", "-C", str(repo), *args])


def read_source_blobs(repo: Path, paths: list[str], objects: dict[str, str]) -> dict[str, str]:
    """Read the exact tree objects in request order, independent of the checkout."""
    ids = [objects[path] for path in paths]
    raw = subprocess.check_output([native_archive_binary(), "read-source-blobs", str(repo)],
                                  input=json.dumps(ids).encode())
    return dict(zip(paths, map(json.loads, io.BytesIO(raw)), strict=True))


def parse_problem(text: str, filename: str) -> dict:
    parts = text.split("\n---\n", 1)
    if not text.startswith("---\n") or len(parts) != 2:
        raise ValueError(f"Missing problem frontmatter: {filename}")
    meta = yaml.load(parts[0][4:], Loader=CatalogLoader)
    if not isinstance(meta, dict):
        raise ValueError(f"Invalid problem metadata: {filename}")
    slug = meta.get("slug", "")
    if not isinstance(slug, str) or not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", slug) or filename != slug + ".md":
        raise ValueError(f"Invalid problem slug: {filename}")
    if meta.get("triage") not in ("theorem", "window", "wall"):
        raise ValueError(f"Invalid problem triage: {slug}")
    source = {key: meta[key] for key in PROBLEM_SOURCES if meta.get(key) is not None}
    if not source:
        raise ValueError(f"At least one problem source (doi, arxiv_id or url) is required: {slug}")
    if "doi" in source:
        if not isinstance(meta["doi"], str) or not re.fullmatch(r"10\.\d{4,9}/[^\s<>\"]+", meta["doi"]):
            raise ValueError(f"Invalid DOI source: {slug}")
    if "arxiv_id" in source:
        if not isinstance(meta.get("arxiv_id"), str) or not re.fullmatch(r"\d{4}\.\d{4,5}(?:v\d+)?", meta["arxiv_id"]):
            raise ValueError(f"Invalid arXiv source: {slug}")
    if "url" in source:
        try:
            validate_http_url(meta["url"])
        except ValueError as error:
            raise ValueError(f"Invalid URL source: {slug}") from error
    gids = meta.get("motivation_gids")
    if not isinstance(gids, list) or not gids or any(not isinstance(gid, str) or not gid for gid in gids) or len(set(gids)) != len(gids):
        raise ValueError(f"Invalid problem anchors: {slug}")
    tokens = MARKDOWN.parse(parts[1])
    title, sections, current = None, {}, None
    # CommonMark headings give section boundaries without mistaking fenced examples for headings.
    for i, token in enumerate(tokens):
        if token.type != "heading_open":
            continue
        heading = tokens[i + 1].content
        if token.tag == "h1" and title is None:
            title = heading
        if token.tag == "h2":
            if heading in sections:
                raise ValueError(f"Duplicate problem section: {slug}/{heading}")
            sections[heading] = {"start": token.map[1]}
            if current:
                sections[current]["end"] = token.map[0]
            current = heading
    if set(sections) != set(SECTIONS):
        raise ValueError(f"Problem sections differ from catalog contract: {slug}")
    # A missing display heading does not invalidate source-bound mathematics.
    title = title or slug.replace("-", " ")
    lines = parts[1].splitlines()
    content = {name: "\n".join(lines[item["start"]:item.get("end", len(lines))]).strip() for name, item in sections.items()}
    if any(not value for value in content.values()):
        raise ValueError(f"Empty problem section: {slug}")
    result = {"slug": slug, "title": title, "bibkey": str(meta.get("bibkey", "")), **source, "triage": meta["triage"], "motivation_gids": gids, "sections": content, "source_digest": digest(text.encode()), "literature_status": "not-rechecked", "last_literature_check": None, "route_status": "proposed"}
    return result


def source_material(repo: Path, commit: str) -> tuple[list[dict], dict[str, str], list[dict]]:
    """Read valid dossiers, blobs and quarantined dossiers from one exact commit.

    Quarantined records retain bound resolutions until the caller runs the same
    formalization gate on both lists; only their audit fields may be published.
    """
    if not re.fullmatch(r"[a-f0-9]{40}", commit):
        raise ValueError("Research source must be an exact commit.")
    objects = {}
    for record in git(repo, "ls-tree", "-rz", commit).split(b"\0"):
        if not record:
            continue
        meta, path = record.split(b"\t", 1)
        mode, kind, object_id = meta.decode().split()
        if kind == "blob" and mode in ("100644", "100755"):
            objects[path.decode()] = object_id
    problems, quarantined = [], []
    problem_paths = sorted(path for path in objects
                           if path.startswith("Problems/") and path.count("/") == 1 and path.endswith(".md"))
    # Source acquisition and decoding must succeed before the individual parse boundary.
    for path, text in read_source_blobs(repo, problem_paths, objects).items():
        filename = Path(path).name
        try:
            problem = parse_problem(text, filename)
        except Exception as error:
            quarantined.append({"slug": Path(path).stem, "path": path, "reason": str(error)})
        else:
            problems.append(problem)
    try:
        matches = git(repo, "grep", "-l", "-z", "-F", "scribe-open-problem-resolution-v", commit, "--", "Blueprint/*.md")
    except subprocess.CalledProcessError as error:
        if error.returncode != 1:
            raise
        matches = b""
    blueprint_paths = [match.decode().removeprefix(commit + ":") for match in matches.split(b"\0") if match]
    blueprints = read_source_blobs(repo, blueprint_paths, objects)
    from lib.problem_resolutions import bind_resolutions
    # The filename is the catalog's slug coordinate, even if metadata cannot be
    # parsed. Keep all binding/Frozen checks, including for withheld resolutions.
    bound = bind_resolutions(problems + quarantined, blueprints, objects)
    return bound[:len(problems)], objects, bound[len(problems):]


def create_snapshot(graph: dict, graph_digest: str, problems: list[dict], blobs: dict[str, str], *, quarantined_problems: list[dict] | None = None) -> dict:
    fields = ("id", "gid", "title", "human_title", "human_abstract", "human_theorem", "kind", "domain", "layer", "state", "status", "repo_path", "true_depth", "depth", "literature", "blueprint_path")
    nodes = []
    for original in sorted(graph["nodes"], key=lambda n: n["id"]):
        node = {key: original[key] for key in fields if key in original}
        node["source_blob"] = blobs.get(node.get("repo_path"))
        content = {key: node.get(key) for key in ("title", "human_title", "human_abstract", "human_theorem", "repo_path", "source_blob", "state", "status")}
        if node.get("literature"):
            content["literature"] = node["literature"]
        node["content_digest"] = digest(json.dumps(content, sort_keys=True, ensure_ascii=False).encode())
        nodes.append(node)
    edges = [{key: edge[key] for key in ("source", "target", "layer", "status") if key in edge} for edge in graph["edges"]]
    return {"schema_version": SNAPSHOT, "truth_release_digest": graph["source_snapshot"]["truth_release_digest"], "atlas_graph_digest": graph_digest, "graph": {"source_snapshot": graph["source_snapshot"], "nodes": nodes, "edges": edges}, "problems": problems, "quarantined_problems": list(quarantined_problems or [])}


def validate_index(index: dict) -> dict:
    if index.get("schema_version") != SCHEMA or not isinstance(index.get("entries"), list) or not index["entries"]:
        raise ValueError("Invalid Library history index.")
    seen = set()
    for entry in index["entries"]:
        if not all(isinstance(entry.get(k), str) and DIGEST.fullmatch(entry[k]) for k in ("digest", "truth_release_digest", "atlas_graph_digest")):
            raise ValueError("Invalid Library release coordinate.")
        if entry["path"] not in (f'data/library/{entry["digest"][7:]}.json', f'data/library/{entry["digest"][7:]}.json.gz') or entry["digest"] in seen:
            raise ValueError("Invalid Library archive path or duplicate snapshot.")
        seen.add(entry["digest"])
    if index.get("current_truth_release_digest") != index["entries"][-1]["truth_release_digest"]:
        raise ValueError("Library history does not end at current release.")
    return index


def read_remote(base: str, path: str, optional=False) -> bytes | None:
    parsed = urlsplit(base)
    if parsed.scheme != "https" and not (parsed.scheme == "http" and parsed.hostname in ("localhost", "127.0.0.1")):
        raise ValueError("Previous Library deployment must use HTTPS.")
    url = urljoin(base.rstrip("/") + "/", path)
    archive_cache = os.environ.get('PAGES_ARCHIVE_CACHE')
    if (archive_cache and base.rstrip('/') == 'https://www.trureturing.org'
            and re.fullmatch(r'data/library/[a-f0-9]{64}\.json(?:\.gz)?', path)):
        cached = subprocess.run([native_archive_binary(), 'read', archive_cache, path], capture_output=True)
        if cached.returncode == 0:
            return cached.stdout
        if cached.returncode != 3:
            raise ValueError(cached.stderr.decode(errors='replace'))
    if (base.rstrip('/') == 'https://www.trureturing.org'
            and re.fullmatch(r'data/library/[a-f0-9]{64}\.json(?:\.gz)?', path)):
        result = subprocess.run([str(Path(native_archive_binary()).with_name('pages-archive-store')),
            'fetch', base.rstrip('/') + '/', path], capture_output=True)
        if result.returncode == 0:
            return result.stdout
        raise ValueError(result.stderr.decode(errors='replace'))
    for attempt in range(3):
        try:
            request = Request(url, headers={"User-Agent": REMOTE_USER_AGENT})
            with urlopen(request, timeout=30) as response:
                return response.read()
        except HTTPError as error:
            if optional and error.code == 404:
                error.close()
                return None
            if error.code not in {500, 502, 503, 504} or attempt == 2:
                raise
            error.close()
        except (URLError, TimeoutError, ConnectionError, IncompleteRead):
            if attempt == 2:
                raise
        # Recover a transient Pages read without treating unavailable history as
        # empty. Each attempt starts a fresh response, including after a partial read.
        time.sleep(attempt + 1)


def page_shell(title: str, root: str, body: str, active="Research", appearance=None) -> str:
    theme = " research-editorial" if appearance == "editorial" else ""
    color = "#f7f8fa" if appearance == "editorial" else "#090c10"
    critical = '<style>html,body{background:#f7f8fa;color:#232629}body{transition:background-color .24s ease,color .24s ease}</style>' if appearance == "editorial" else ''
    if appearance == "editorial":
        critical += f'<link rel="stylesheet" href="{root}assets/research-editorial.css">'
    return f'''<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="theme-color" content="{color}"><title>{esc(title)} | trureturing</title>{critical}
<link rel="stylesheet" href="{root}assets/site-theme.css"><link rel="stylesheet" href="{root}assets/relation-map.css"><link rel="stylesheet" href="{root}assets/vendor/katex/katex.min.css"><link rel="stylesheet" href="{root}assets/living-library.css">
<script defer src="{root}assets/vendor/lucide.min.js"></script><script defer src="{root}assets/vendor/d3.min.js"></script><script defer src="{root}assets/vendor/katex/katex.min.js"></script><script defer src="{root}assets/graph-relations.js"></script><script defer src="{root}assets/relation-map.js"></script><script type="module" src="{root}assets/living-library.js?v=archive-storage-v1"></script></head><body class="site-themed living-page{theme}" data-site-root="{root}">{site_header(root, active)}{body}<footer class="site-footer">TRURETURING / LIVING MATHEMATICS <a href="{root}dag.html">Analysis console</a></footer></body></html>'''


def render_research(snapshot: dict, output: Path, entry: dict):
    from lib.research_updates import load_feed, pages_feed
    from lib.reading_views import research_followups
    feed_path = output / 'assets/research-updates.json'
    feed = pages_feed(load_feed(feed_path if feed_path.exists() else None))
    generated_assets = snapshot.get("schema_version") == SNAPSHOT and (output / "assets/research-news.json").exists()
    if generated_assets:
        from lib.research_catalog import write_catalog
        from lib.research_news import append_verified
        assets = output / "assets"
        write_catalog(snapshot, assets / "research-catalog.json")
        append_verified(snapshot, assets / "research-news.json")
    graph, problems = snapshot["graph"], snapshot["problems"]
    nodes = {n["id"]: n for n in graph["nodes"]}
    snap = graph["source_snapshot"]
    commit = snap.get("source_commit", "")
    repo = "https://github.com/the-omega-institute/trureturing"
    rows = []
    triage = {"theorem": "Focused target", "window": "Exploratory", "wall": "Long horizon"}
    for problem in problems:
        slug = problem["slug"]
        source_label = problem.get("doi") or ("arXiv:" + problem["arxiv_id"] if problem.get("arxiv_id") else problem["url"])
        source_url = problem_source_url(problem)
        resolution = problem.get("resolution")
        from lib.problem_resolutions import is_kernel_verified, resolution_members
        verified = is_kernel_verified(resolution)
        route_label = "Source-recorded " + resolution["kind"] if verified else "Proposed route"
        status_label = "Repository record: " + resolution["kind"] if verified else "Our route: proposed"
        resolution_link = "".join(
            f'<a href="{repo}/blob/{commit}/{member["source_path"]}">Resolution source: {esc(member["declaration_gid"])}</a>'
            for member in resolution_members(resolution)) if verified else ""
        anchors = [nodes[gid] for gid in problem["motivation_gids"] if gid in nodes]
        families = sorted({str(n.get("domain", "Unclassified")) for n in anchors})
        rows.append(f'<a class="problem-row" href="research/{slug}/" data-triage="{problem["triage"]}" data-gids="{esc(json.dumps(problem["motivation_gids"]))}" data-search="{esc((problem["title"] + " " + " ".join(families) + " " + problem["sections"]["Problem"] + " " + source_label).lower())}"><span class="problem-number">{len(rows)+1:02}</span><div><p class="eyebrow">{esc(" / ".join(families[:3]))}</p><h2>{esc(problem["title"])}</h2><p>{esc(triage[problem["triage"]])} <span class="route-chip">{esc(route_label)}</span></p></div><span class="problem-anchor-count">{len(anchors)}<small>released anchors</small></span><i data-lucide="arrow-up-right"></i></a>')
        root = "../../"
        links = []
        for gid in problem["motivation_gids"]:
            node = nodes.get(gid)
            url = root + f"knowledge/node/{stable_file_name(gid)}/" if node else repo + f"/blob/{commit}/{quote(gid, safe='/')}.lean"
            links.append(f'<li><a href="{url}">{esc(node.get("human_title") or node.get("title") or gid) if node else esc(gid)}</a><small>{"Released anchor" if node else "Absent from this graph"}</small></li>')
        sections = []
        labels = {"Problem": "The question", "Motivation": "Our foothold", "Gap": "Missing bridges", "Route": "Proposed approach", "Falsifier": "What would falsify this route", "Evidence": "Evidence to collect", "Triage": "Scope assessment", "ASSUMED-UNVERIFIED": "Unverified assumptions"}
        for name in SECTIONS:
            section_id = name.lower()
            sections.append(f'<section id="{section_id}" class="dossier-section"><p class="eyebrow">{esc(name)}</p><h2>{labels[name]}</h2><div class="prose">{MARKDOWN.render(problem["sections"][name])}</div></section>')
        body = f'''<main class="dossier-layout"><aside class="dossier-toc"><a href="{root}conjectures.html">All conjectures</a><p class="eyebrow">PROBLEM DOSSIER</p><nav aria-label="Problem sections">{''.join(f'<a href="#{name.lower()}">{labels[name]}</a>' for name in SECTIONS)}</nav><a href="{root}atlas.html#evolution">Library growth</a></aside><article class="dossier-main"><header class="dossier-heading"><p class="eyebrow">RESEARCH / {esc(triage[problem['triage']])}</p><h1>{esc(problem['title'])}</h1><div class="dossier-status"><span>Literature status: not rechecked</span><span>{esc(status_label)}</span></div><div class="dossier-source">{resolution_link}<a href="{esc(source_url)}">{esc(source_label)}</a><a href="{repo}/blob/{commit}/Problems/{slug}.md">Source dossier</a><a href="{root}library-history.html#release={snapshot['truth_release_digest']}">Release {snapshot['truth_release_digest'][7:19]}</a></div></header><section class="bridge-section"><div class="section-heading"><div><p class="eyebrow">RELEASED FOUNDATIONS / PROPOSED CONNECTION</p><h2>Research connections</h2></div><span>{len(anchors)} released anchors</span></div><div class="research-map" data-problem-map="{slug}" data-snapshot-path="{entry['path']}" data-snapshot-digest="{entry['digest']}"></div><details><summary>All source anchors ({len(links)})</summary><ul class="anchor-list">{''.join(links)}</ul></details></section>{''.join(sections)}<section class="dossier-section" id="research-history"><h2>Dossier &amp; anchor history</h2><div data-problem-history="{slug}">Loading release observations...</div></section></article></main>'''
        body = body.replace('</header>', '</header>' + research_followups(slug, feed), 1)
        write(output / "research" / slug / "index.html", page_shell(problem["title"], root, body, active="Conjectures"))
    body = f'''<main class="site-main research-home"><header class="page-heading"><div><p class="eyebrow">TRURETURING / RESEARCH FRONTIER</p><h1>Conjectures</h1><p class="lede">Open questions. Missing bridges. The next proof.</p></div><a class="console-link" href="research.html">Research news <i data-lucide="arrow-up-right"></i></a></header><div class="research-stats"><div><strong>{len(problems)}</strong><span>Source-backed dossiers</span></div><div><strong>{len({gid for p in problems for gid in p['motivation_gids'] if gid in nodes})}</strong><span>Released foundations</span></div><div><strong>{snapshot['truth_release_digest'][7:19]}</strong><span>Truth release</span></div></div><div class="research-browser"><aside><label for="research-search">Find a question</label><input type="search" id="research-search" placeholder="Problem, field, or source"><label for="research-triage">Research scope</label><select id="research-triage"><option value="">All targets</option><option value="theorem">Focused target</option><option value="window">Exploratory</option><option value="wall">Long horizon</option></select><p id="research-count" role="status">{len(problems)} dossiers</p><a id="research-clear-node" href="conjectures.html" hidden>All conjectures</a><div class="research-activity"><p class="eyebrow">DEVELOPMENT</p><a href="{repo}/commits/dev/">Daily Lean activity <i data-lucide="arrow-up-right"></i></a><small>Source branch activity / not a Truth release</small></div><a href="library-history.html">Release archive</a></aside><section class="problem-list" aria-label="Research questions">{''.join(rows) or '<p>No research dossiers in this source release.</p>'}<p id="research-empty" hidden>No questions match these filters.</p></section></div></main>'''
    from lib.research_news import render_news
    from lib.research_results import render_followups
    destinations = '<nav class="conjecture-destinations" aria-label="Open question views"><a class="is-current" href="#open-problems">Open problems</a><a href="conjectures.html#results">Completed results</a><a href="discover.html">Explore connections</a><a href="https://the-omega-institute.github.io/trureturing-mdbook/open-problems.html">mdBook dossiers <i data-lucide="arrow-up-right"></i></a></nav>'
    body = body.replace('</header>', '</header>' + destinations, 1)
    body = body.replace('</main>', render_followups(snapshot) + '</main>', 1)
    body = body.replace('class="research-browser"', 'id="open-problems" class="research-browser"', 1)
    bank = page_shell("Conjectures", "", body, active="Conjectures", appearance="editorial").replace('</head>', '<link rel="stylesheet" href="assets/research-news.css"></head>')
    write(output / "conjectures.html", bank)
    render_news(output, snapshot, page_shell, output / "assets/research-news.json" if generated_assets else None)
    from lib.discovery import render_discovery
    render_discovery(output, snapshot, page_shell, output / "assets" if generated_assets else None)
    # Discovery also emits source pages after render_news has applied its shell.
    from lib.reading_views import common_shell
    for path in [output / 'discover.html', output / 'oeis/index.html', output / 'api/index.html', *output.glob('oeis/*/index.html')]:
        if path.exists():
            path.write_text(common_shell(path.read_text(), '../' * (len(path.relative_to(output).parts) - 1)), encoding='utf-8')
    history_body = '<main class="site-main"><header class="page-heading"><div><p class="eyebrow">LIBRARY / CONTENT ARCHIVE</p><h1>Library history</h1><p id="library-history-status" class="lede" role="status">Verifying release archive...</p></div><a href="knowledge/">Current Library</a></header><div class="archive-toolbar"><label for="archive-release">Release</label><select id="archive-release" disabled></select><label for="archive-search">Find a concept</label><input id="archive-search" type="search" placeholder="Title, domain, or ID" disabled></div><div id="archive-summary"></div><div id="archive-nodes" class="archive-list"></div><button id="archive-more" type="button" hidden>Show more</button></main>'
    write(output / "library-history.html", page_shell("Library history", "", history_body, "Library"))


def content_timeline(archived: Iterable[tuple[dict, dict, bytes]]) -> dict:
    nodes, problems, previous_nodes, previous_problems = {}, {}, {}, {}
    for index, (_, snapshot, _) in enumerate(archived):
        current_nodes = {n["id"]: n for n in snapshot["graph"]["nodes"]}
        for node_id in sorted(set(previous_nodes) | set(current_nodes)):
            before, after = previous_nodes.get(node_id), current_nodes.get(node_id)
            if index == 0 or not before or not after or before["content_digest"] != after["content_digest"]:
                node = after or before
                event = "Baseline" if index == 0 else "Appeared" if not before else "Absent" if not after else "Content changed"
                nodes.setdefault(node_id, []).append({"observation": index, "event": event, "title": node.get("human_title") or node.get("title") or node_id, "present": bool(after), "source_changed": bool(before and after and before.get("source_blob") != after.get("source_blob"))})
        current_problems = {p["slug"]: p for p in snapshot["problems"]}
        for slug in sorted(set(previous_problems) | set(current_problems)):
            before, after = previous_problems.get(slug), current_problems.get(slug)
            problem = after or before
            changed = [gid for gid in problem["motivation_gids"] if previous_nodes.get(gid, {}).get("content_digest") != current_nodes.get(gid, {}).get("content_digest")]
            dossier_changed = bool(before and after and before["source_digest"] != after["source_digest"])
            resolution_changed = bool(before and after and before.get("resolution") != after.get("resolution"))
            if index == 0 or not before or not after or changed or dossier_changed or resolution_changed:
                event = "Baseline" if index == 0 else "Added" if not before else "Absent" if not after else "Resolution changed" if resolution_changed else "Dossier changed" if dossier_changed else "Anchors changed"
                review = "Source-recorded " + after["resolution"]["kind"] if after and after.get("resolution") else "Reassessment needed" if index and after and (changed or resolution_changed) else "Proposed route"
                problems.setdefault(slug, []).append({"observation": index, "event": event, "present": bool(after), "changed_anchors": changed if index else [], "review": review})
        previous_nodes, previous_problems = current_nodes, current_problems
    return {"schema_version": "pages-content-timeline.v1", "nodes": nodes, "problems": problems}


def iter_archives(entries: list, output: Path, previous_url: str | None = None, *,
                  restore: bool = False, latest_only: bool = False) -> Iterator[tuple[dict, dict, bytes]]:
    """Verify and optionally restore every snapshot, yielding all or just the tip."""
    verified = set()
    cache = os.environ.get("PAGES_ARCHIVE_CACHE")
    if (latest_only and len(entries) > 1 and cache
            and (previous_url or "").rstrip("/") == "https://www.trureturing.org"):
        candidates = [i for i, entry in enumerate(entries[:-1]) if not (output / entry["path"]).exists()]
        if candidates:
            result = subprocess.run([native_archive_binary(), "verify-cached-snapshots", cache],
                                    input=json.dumps([entries[i] for i in candidates]).encode(),
                                    capture_output=True)
            if result.returncode:
                raise ValueError("Archived Library snapshot failed verification. "
                                 + result.stderr.decode(errors="replace"))
            verified = {candidates[i] for i in json.loads(result.stdout)}
    for index, entry in enumerate(entries):
        local = output / entry["path"]
        # Match the reconciler's local checkpoint precedence over a stale CDN.
        data = local.read_bytes() if local.exists() or not previous_url else read_remote(previous_url, entry["path"])
        if digest(data) != entry["digest"]:
            raise ValueError("Archived Library snapshot failed verification.")
        if index in verified:
            item = None
        elif latest_only and index < len(entries) - 1:
            result = subprocess.run([native_archive_binary(), "verify-snapshot", entry["path"],
                                     entry["truth_release_digest"], entry["atlas_graph_digest"]],
                                    input=data, capture_output=True)
            if result.returncode:
                raise ValueError("Archived Library snapshot failed verification. "
                                 + result.stderr.decode(errors="replace"))
            item = None
        else:
            item = archive_json(entry, data)
            if item.get("schema_version") != SNAPSHOT or item.get("truth_release_digest") != entry["truth_release_digest"] or item.get("atlas_graph_digest") != entry["atlas_graph_digest"] or item["graph"]["source_snapshot"]["truth_release_digest"] != entry["truth_release_digest"]:
                raise ValueError("Archived Library snapshot failed verification.")
        if restore and not local.exists():
            write_bytes(local, data)
        if item is not None:
            yield entry, item, data


def write_timeline(archived: Iterable[tuple[dict, dict, bytes]], output: Path) -> dict:
    return write_timeline_value(content_timeline(archived), output)


def write_timeline_value(value: dict, output: Path) -> dict:
    timeline = json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n"
    data = compress(timeline.encode())
    key = digest(data)
    path = f"data/library/{key[7:]}.json.gz"
    write_bytes(output / path, data)
    return {"path": path, "digest": key}


def append_timeline(prior: dict, archived: Iterable[tuple[dict, dict, bytes]], snapshot: dict,
                    output: Path, previous_url: str | None) -> dict:
    """Existing archive checks remain; Rust appends only the new transition."""
    latest = None
    for _, latest, _ in archived:
        pass
    coordinate = prior['timeline']
    key = coordinate.get('digest')
    if (not isinstance(key, str) or not DIGEST.fullmatch(key)
            or coordinate.get('path') not in (f'data/library/{key[7:]}.json', f'data/library/{key[7:]}.json.gz')):
        raise ValueError('Invalid Library timeline coordinate.')
    local = output / coordinate['path']
    raw = local.read_bytes() if local.exists() or not previous_url else read_remote(previous_url, coordinate['path'])
    if digest(raw) != key:
        raise ValueError('Archived Library timeline failed verification.')
    # Transfer only fields read by the timeline contract, after the existing
    # complete snapshot validation. Prose, edges and dossier bodies are not diff inputs.
    def projection(item):
        return {'schema_version': item['schema_version'],
                'graph': {'nodes': [{key: node[key] for key in
                    ('id', 'title', 'human_title', 'content_digest', 'source_blob') if key in node}
                    for node in item['graph']['nodes']]},
                'problems': [{key: problem[key] for key in
                    ('slug', 'motivation_gids', 'source_digest', 'resolution') if key in problem}
                    for problem in item['problems']]}
    request = {'timeline': archive_json(coordinate, raw), 'before': projection(latest), 'after': projection(snapshot),
               'observation': len(prior['entries'])}
    result = subprocess.run([native_archive_binary(), 'append-timeline'],
                            input=json.dumps(request, ensure_ascii=False).encode(), capture_output=True)
    if result.returncode:
        raise ValueError(result.stderr.decode(errors='replace'))
    return write_timeline_value(json.loads(result.stdout), output)


def build_library(graph_path: Path, manifest_path: Path, output: Path, source_repo: Path | None = None, previous_url: str | None = None, *, previous_index: dict | None = None, rebuild_current: bool = False):
    raw = graph_path.read_bytes()
    graph, manifest = json.loads(raw), json.loads(manifest_path.read_bytes())
    graph_hash = digest(raw)
    release = graph["source_snapshot"]["truth_release_digest"]
    if manifest.get("schema_version") != "pages-atlas-manifest.v1" or manifest.get("atlas_graph_digest") != graph_hash or manifest.get("truth_release_digest") != release or not DIGEST.fullmatch(release):
        raise ValueError("Library input does not match verified Atlas manifest.")
    index_path = output / "data/library-history.v1.json"
    if previous_index is not None:
        # Reconciliation already read this index; keep that exact append base.
        prior = validate_index(previous_index)
    else:
        if index_path.exists():
            prior_raw = index_path.read_bytes()
        elif previous_url:
            prior_raw = read_remote(previous_url, "data/library-history.v1.json", True)
        else:
            prior_raw = None
        prior = validate_index(json.loads(prior_raw)) if prior_raw else None
    if prior:
        release_coordinates = [entry["truth_release_digest"] for entry in prior["entries"]]
        if len(set(release_coordinates)) != len(release_coordinates):
            raise ValueError("Library history contains duplicate truth release digest")
    if rebuild_current and (not prior or prior["current_truth_release_digest"] != release
                            or prior["entries"][-1].get("source_commit") != graph["source_snapshot"].get("source_commit")):
        raise ValueError("Library rebuild requires the current release and its exact source_commit")
    if graph.get("synthetic"):
        problems, blobs, quarantined = [], {}, []
    elif source_repo:
        problems, blobs, quarantined = source_material(source_repo, graph["source_snapshot"]["source_commit"])
        # Formalization gate: no resolution renders as solved unless its exact declaration is a
        # kernel-verified node in this same published truth-release. The bundle's truth-export is
        # the sole authority; a resolution the release does not attest fails the build closed.
        from lib.problem_resolutions import index_truth_export, verify_resolutions
        resolution_candidates = problems + quarantined
        if any(problem.get("resolution") for problem in resolution_candidates):
            truth_export = json.loads((graph_path.parent / "truth-export.v1.json").read_bytes())
            verify_resolutions(resolution_candidates, index_truth_export(truth_export))
    else:
        raise ValueError("A real Library release requires its exact source checkout.")
    entries = list(prior["entries"]) if prior else []
    is_current = bool(entries and entries[-1]["truth_release_digest"] == release)
    archived = iter_archives(entries, output, previous_url, restore=rebuild_current or not is_current,
                             latest_only=is_current or bool(prior and prior.get("timeline")))
    # A release coordinate is immutable even when a repeated build would render
    # a different snapshot.  The reconciler normally short-circuits before
    # calling us; keeping the guard here protects direct callers and stale-run
    # retries after the existing archive has been verified.
    if is_current:
        for _, latest, _ in archived:
            pass
        if rebuild_current:
            # A fresh build-basic tree has none of the deployed Library files.
            # Restore immutable bytes, but render routes using today's Pages code.
            timeline = prior.get("timeline")
            timeline_raw = None
            if timeline is not None:
                key = timeline.get("digest")
                if (not isinstance(key, str) or not DIGEST.fullmatch(key)
                        or timeline.get("path") not in (f"data/library/{key[7:]}.json", f"data/library/{key[7:]}.json.gz")):
                    raise ValueError("Invalid Library timeline coordinate.")
                local = output / timeline["path"]
                timeline_raw = local.read_bytes() if local.exists() or not previous_url else read_remote(previous_url, timeline["path"])
                if digest(timeline_raw) != key or archive_json(timeline, timeline_raw).get("schema_version") != "pages-content-timeline.v1":
                    raise ValueError("Archived Library timeline failed verification.")
            for coordinate in entries[:-1]:
                retire_archived_knowledge_routes(coordinate["truth_release_digest"], output)
            render_knowledge_site(graph, output)
            render_research(latest, output, entries[-1])
            if timeline_raw is not None:
                write_bytes(output / timeline["path"], timeline_raw)
            if not index_path.exists():
                write(index_path, json.dumps(prior, indent=2) + "\n")
        return prior
    # Withheld resolutions were checked above but must never enter display data.
    quarantine_audit = [{key: item[key] for key in ("slug", "path", "reason")} for item in quarantined]
    snapshot = create_snapshot(graph, graph_hash, problems, blobs, quarantined_problems=quarantine_audit)
    data = compress((json.dumps(snapshot, ensure_ascii=False, sort_keys=True, separators=(",", ":")) + "\n").encode())
    key = digest(data)
    if any(entry["truth_release_digest"] == release for entry in entries):
        raise ValueError("Incoming Library release is older than the archived tip.")
    entry = {"digest": key, "path": f"data/library/{key[7:]}.json.gz", "truth_release_digest": release, "atlas_graph_digest": graph_hash, "source_commit": graph["source_snapshot"].get("source_commit"), "node_count": len(graph["nodes"]), "problem_count": len(problems), "quarantined_problems": quarantine_audit}
    index = validate_index({"schema_version": SCHEMA, "current_truth_release_digest": release,
                            "entries": [*entries, entry]})
    if prior and prior.get('timeline'):
        index['timeline'] = append_timeline(prior, archived, snapshot, output, previous_url)
    else:
        # Bootstrap/legacy recovery is the only path that replays history.
        index["timeline"] = write_timeline(chain(archived, [(entry, snapshot, data)]), output)
    write_bytes(output / entry["path"], data)
    # Rebuild old Wiki routes from immutable content; publish the new index only after all output succeeds.
    for coordinate in entries:
        retire_archived_knowledge_routes(coordinate["truth_release_digest"], output)
    render_knowledge_site(graph, output)
    render_research(snapshot, output, entry)
    write(index_path, json.dumps(index, indent=2) + "\n")
    return index


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("graph", type=Path)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--source-repo", type=Path)
    parser.add_argument("--previous-url")
    args = parser.parse_args()
    result = build_library(args.graph, args.manifest, args.output, args.source_repo, args.previous_url)
    print(f"Library: {len(result['entries'])} verified observations")
