# trureturing-pages

`trureturing-pages` presents a living, release-bound mathematical knowledge system:

- Explore: the spatial Atlas and concept-family structure.
- Library: concept Wiki, authored content, and immutable release versions.
- Evolution: dependency lineage and changes across verified releases.
- Research: source-backed questions, missing bridges, proposed routes, and development activity.

The site is plain HTML, CSS, and client-side JavaScript. It has no frontend build step.

## Public Atlas preview

`site/atlas.html` opens with the complete published module dependency DAG and its
concept Wiki. Every mathematical node and dependency is present. Vertical position
follows dependency depth; horizontal positions follow actual connections and
connected components. Dependencies adds support metrics; Structure provides the
concept-family view. `atlas-explorer.html` is a compatibility alias.
`site/dag.html` retains the advanced analysis console. The primary navigation
also links directly to [Visualize](https://www.trureturing.org/visualize/),
the companion collection of interactive explanations, and to
[Mathesis](https://mathesis-omega-research.apps.chrono-ai.fun/) for paper review.
The legacy `/review` URL redirects directly to Mathesis. Library retains the
module texts, sources and release history. To preview against a
verified copy of the current published release, run:

```bash
python3 -m venv /tmp/pages-venv
/tmp/pages-venv/bin/pip install -r requirements.txt
/tmp/pages-venv/bin/python tools/serve_atlas.py --port 8765
```

Open `http://127.0.0.1:8765/atlas.html`. See [Public Atlas](docs/PUBLIC_ATLAS.md)
for the visualization decisions, local-data boundary, and verification commands.
First paint uses a compact, digest-addressed read model containing every node
and relation, plus precomputed coordinates rounded to 0.001 world units. Full
node records load in verified shards when selected. The generator verifies the
canonical graph before producing these artifacts; the canonical archive remains
available and older startup indexes still work. Article shards and release
history are outside the initial loading path.

Visualize is served at `/visualize/` from a pinned copy of its existing Pages
publication. All 59 interactive pages and their scripts, images, datasets and
Three.js runtime are hosted under this domain. The source publication and its
file digests are recorded in `vendor/visualize/publication.v1.json`; the original
files stay intact. `lib/visualize.py` mounts the collection during both production
and preview assembly and adds the Pages navigation/language adapter. See
`vendor/visualize/README.md` for refresh instructions.
The preview generates the Library and all concept Wiki pages locally, including
complete relationship maps and the shared site theme. Open
`http://127.0.0.1:8765/knowledge/` to browse them.
The Dependencies mode ranks architectural support and cross-domain reuse.
`http://127.0.0.1:8765/evolution.html` tracks verified release observations; the
publication workflow preserves historical snapshots across deployments. See
[Architecture evolution](docs/ARCHITECTURE_EVOLUTION.md) for metric scope and
the distinction between module imports and theorem-use counts. Preview startup
requires Python 3, Node.js 20 or later, and the sibling `trureturing` checkout
containing the published source commit. Research is generated at `research.html`;
content history is at `library-history.html`. See [Living knowledge](docs/LIVING_KNOWLEDGE.md)
for the two update clocks, archive format, research evidence boundaries, and tests.

Outreach supplies a separate, selected public `research-updates.v1` feed. Papers
update Research; brief research exchanges and confirmed collaborations appear
there and on matching conjectures. Optional `notes[]` links each explicit problem
ID to the exact short-note revision, its published Zenodo DOI/PDF/source and its
public Mathesis paper. Private submissions, reserved DOI drafts and correspondence
are excluded. The deployed `assets/publication-index.json` exposes the same links
for readback. Missing notes remain coverage work in Outreach, never invented links.

## Public page analytics

GA4 接入代码已准备，当前默认关闭，不加载 Google 代码或发送统计请求。发布时仅为允许的阅读页面添加本地入口。跳转页、登录回调和上传工具不加载统计入口。启用后生成页面只上报固定栏目名称，GPC 或 DNT 开启时跳过。

The GA4 integration is prepared but disabled by default: it loads no Google code and sends no analytics requests. Staging adds a local entry point to selected readers only. Redirects, sign-in callbacks and the upload site stay excluded. When enabled, generated readers report fixed section names. GPC and DNT opt out.

当前实现始终拒绝统计存储和广告授权。请求发送成功、未产生 GA Cookie，不代表 GA4 报表可用；Google 的行为建模需要足够的授权流量。启用前必须确认统计与同意方案，并以实际报表验收页面浏览及来源。参见 [Google 行为建模条件](https://support.google.com/analytics/answer/11161109?hl=en)。

This implementation always denies analytics storage and advertising consent. Successful cookieless requests do not establish usable GA4 reports; Google's behavioral modeling requires sufficient consented traffic. Before enabling, confirm the measurement and consent approach and verify actual page-view and referrer reports. See [Google's modeling eligibility criteria](https://support.google.com/analytics/answer/11161109?hl=en).

保持数据流的增强型衡量关闭。`site/assets/analytics-config.mjs` 中的 `enabled` 控制是否加载统计；修改后需重新发布。

Keep enhanced measurement off for this stream. `enabled` in `site/assets/analytics-config.mjs` controls whether analytics loads; changes require republishing.

## Truth boundary

The site only consumes manually approved, frozen truth from trureturing, represented by a `source-snapshot.v1` input. It must not become a second source of truth: prose, node state, conclusions, and provenance stay owned by the frozen upstream snapshot.

**Real truth is now injected.** `site/data/truth-graph.v1.json` holds the real projected DAG (670 kernel-frozen / 12 open nodes / 669 dependency edges) for the blessed `source-snapshot.v1` at `trureturing@90059eb` (`synthetic: false`, real provenance). Every real closed/open/tail Lean node and every edge between those nodes is retained. Nodes carry tower layer and domain grouping derived from their GID path. The projection is a deterministic, read-only step in [`lib/truthgraph_project.py`](lib/truthgraph_project.py) — it does not edit or re-author upstream truth. (The `theory/` renderer still uses smoke-test fixtures.)

## Publication lifecycle (fkst host package)

The projection is driven by a real fkst host package, [`.fkst/local-packages/pages-publish`](.fkst/local-packages/pages-publish/README.md): an `observe → act` chain that watches the pinned blessed input (`content/source/source-snapshot.v1.blessed.json` + `content/source/truth-graph.raw.v1.json`), reprojects `site/data/` only when the blessed `truth_graph_sha256` differs from what the site already publishes, verifies the output read-only, and appends a receipt to the append-only host-file ledger `site/data/publications.jsonl` — publish and record are one atomic step. The chain is written for at-least-once delivery: act fails loud on projector/verify failure (so it retries, never silent-acks), acks and drops a trigger superseded by a newer blessing, refuses to publish a stale projection (the projector is bound to the event digest), and records idempotently. It passes `fkst-framework conformance` (7/7) and `test` (32 unit tests over the pure logic). This replaces the earlier `trureturing-reasoning` stub.

## Site layout

```text
site/
|-- index.html                  # overview and live snapshot metadata
|-- dag.html                    # interactive 3D dependency DAG
|-- conclusions.html            # curated conclusion slots
|-- theory/
|   |-- index.html              # index of the 11 upstream theory documents
|   `-- render.html             # client-side Markdown rendering shell
|-- assets/
|   |-- dag.js                  # graph loading, layout, filtering, and focus controls
|   `-- style.css               # shared presentation and graph workspace styles
`-- data/
    |-- truth-graph.v1.json     # real projected DAG (682 nodes / 669 edges @90059eb)
    `-- theory/
        `-- _example.md         # renderer smoke fixture only
```

Serve `site/` with any simple local static HTTP server to inspect the site because browsers commonly restrict `fetch()` from `file://` pages. The DAG is rendered by a dependency-free SVG view, so it has no runtime CDN dependency. Nodes are enriched during the Pages workflow by joining `trureturing/Blueprint` at `dev`: Blueprint H1/Abstract/theorem fields are copied when present and all other nodes receive a domain-prefixed path label.

Until the upstream publication exists, the exact `certified-topology.v1` consumer is exercised
against `tests/fixtures/certified-topology.v1.json`. The fail-closed adapter validates the input
against the vendored upstream schema, preserves integers and gcd-reduced rationals, and enriches
the existing DAG rather than reconstructing metrics:

```bash
python -m lib.certified_topology site/data/truth-graph.v1.json \
  certified-topology.v1.json site/data/certified-topology-view.v1.json
```

The renderer prefers that generated view when present and otherwise keeps serving the current
truth-graph projection.

## Vertical deployment smoke

`Deploy truth-release DAG to GitHub Pages` accepts a `truth_release_digest` dispatch input.
Use `mock` (the default) for the committed seven-artifact fixture. A real digest resolves
the immutable release mirror produced by base PR #3346. The workflow verifies the bundle,
renders the basic DAG, runs the exact `Trureturing.Topology` `0.2.0-alpha.1` NuGet package,
renders the enriched DAG through the Python consumer, enforces monotonic freshness, writes
the deployment manifest, and deploys the unified site artifact.

See [`docs/VERTICAL_SMOKE.md`](docs/VERTICAL_SMOKE.md) for the package invocation choice,
security bounds, freshness rule, package authorization gate, and measurement procedure.

On an explicit dispatch, `.github/workflows/pages.yml` builds and uploads the unified site
state and deploys it with the official GitHub Pages actions. Repository Pages settings must
select GitHub Actions as the source before the deployment can publish at
`https://the-omega-institute.github.io/trureturing-pages/`.

## Deferred decisions

- Real `source-snapshot.v1` projection + injection is **done** (`lib/truthgraph_project.py`, deterministic, tested); a newly delivered blessed upstream snapshot is the remaining data input.
- The `highlights.v1` (conclusions) contract is TBD.
- Large theory-document delivery, including chunking or lazy loading for `PZG_BEDC.md`, is TBD.
- The production Markdown library and vendoring policy are TBD.

The previous L2 reasoning substrate is retained temporarily for reversibility. See [`DEPRECATED.md`](DEPRECATED.md); it is not part of the new site architecture.


## Verified release DAG consumer

The next-generation C# consumer is intentionally separated from the upstream wire. An
upstream adapter, which is still pending and is not wired in this repository, will verify a
`truth-release.v1` bundle and emit the Pages-owned
`pages-truth-release-port.v1`. The Pages core then builds:

- a repository/module topology layer;
- an exact frozen-proof prerequisite layer;
- bounded per-node neighborhood artifacts;
- release-to-release learning deltas;
- an optional, visibly advisory Intuition overlay.

The port and projector live under `src/Trureturing.Pages.Core`; the CLI lives under
`src/Trureturing.Pages.Cli`. See [`docs/TRUTH_RELEASE_CONSUMPTION.md`](docs/TRUTH_RELEASE_CONSUMPTION.md).
The legacy Python projection remains a migration oracle until the upstream adapter is
wired, and it does not own the new consumption contract.

Publication admission is a native Rust control in `tools/publication-control`.
The existing exclusive Pages workflow checks actual `github-pages` deployments
before preparing another build, admits fewer than ten created deployments in a
rolling hour and refuses admission when the inventory cannot be verified. No
force override can bypass the gate. A deferred run leaves the current deployment
intact; the existing reconciliation/presentation timers supply the next wake-up.
The shared display monitor also pins the Rust observation and incident-admission
implementation. Content acquisition, reconciliation and projection still have
Python implementations; these are an explicit remaining migration, not hidden
behind a Rust wrapper.

The Pages-owned pipeline observer also runs in Rust. It checks new deployment
failures independently of the currently served site, observes synchronization,
translation and refresh heartbeats, and records upstream publication failures
separately. See [the operational contract](docs/VERSION_STATUS.md).
Release metadata acquisition also runs in Rust, using ten-item pages so large
upstream module-cache releases fit within the existing response byte limit.
The Python command adapters require Cargo and the package's supported Rust
toolchain to invoke this provider.

English is the default interface at clean page URLs such as `/research`.
Chinese uses `?lang=zh-CN`; choosing English removes that parameter, and legacy
`?lang=en` links normalize without losing their other query or fragment state.
