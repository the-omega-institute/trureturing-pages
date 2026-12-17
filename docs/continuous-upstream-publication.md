# Continuous publication from upstream CI

Pages follows successful **push CI runs on upstream `dev`**. It does not run Lean,
install a Lean toolchain, require a self-hosted runner, or independently review
whether a formal theorem settles an informal mathematical question. Those are
upstream responsibilities.

`sync-upstream.yml` polls hourly (minute 7) on GitHub-hosted Ubuntu ARM.
It selects the newest **CI-admitted** protected-dev source by ancestry from
upstream's existing `lean-cache-v2-*` and `lean-cache-verify-v1-*` publications.
Both carry a checked-report `lean-release-seed-v3` or `lean-release-seed-v4` contract. The former
requires a successful scheduled `lean-cache-publish.yml` producer on `dev`; the
latter requires a successful `ci-publication-verify.yml` push producer on `dev`
or an `integration-*` branch, with the manifest source ref matching that branch.
In either case the exact report commit must be a protected-dev ancestor and its
canonical `ci-current.yml` dev push run's `required` aggregate must have
succeeded. A verification seed supplies transport, not a replacement CI verdict.
Removed workflow files
cannot borrow a historical green workflow record.

When upstream retires those report-cache publications and publishes complete
native `truth-release-*` bundles instead, the adapter delegates to the existing
`pages.yml` consumer. It checks protected-dev ancestry and the exact uploaded
archive inventory, records `native-truth-release-published`, and skips report
download, exporter execution and duplicate Pages-owned publication. The normal
reconciliation action still selects the oldest missing release and performs all
bundle, digest, provenance, Library and deployment checks. This adapter outcome
means an upstream bundle is published; it does not claim it has been deployed.
Missing native bundles, invalid identities and absent report/native inputs
remain errors.

A newer report whose exact CI is pending, absent, or failed does not starve an
older successful report. Selection keeps the newer report's source and exact CI
diagnostic, then tries the next report in source order. If none has successful
canonical CI, it records `awaiting-upstream-ci` or `upstream-ci-failed` without
claiming a publication. API and identity errors still fail closed.

The consumer verifies the cache manifest, asset inventory, per-part and whole
archive SHA-256, then extracts only the checked report and its four sidecars.
The required `raw-lean-report.json.materials.zip` sidecar is streamed to disk
and bounded at 4 GiB. The raw report is bounded at 3 GiB and the remaining report members at 2 GiB. The cache
archive has 32 GiB compressed and 64 GiB expanded bounds. An oversized
member diagnostic includes its name, size and limit. Extra producer cache
members, including the optional `.reuse.json` and report logs, are ignored.
It checks out the exact source/tree and builds that source's .NET exporter with
locked dependencies. It never runs Lean or reconstructs formal evidence.

New exporters require a published `scribe-resources-*` pack. Pages checks the
exporter contract at the selected immutable source before downloading the cache.
When the source delegates its exporter to `trureturing-tools`, Pages consumes the
exact version and archive SHA-256 in that source's `Meta/tools-release.json`.
Current paired PR pins also retain `source_sha` and `previous_pin`; the full source
must match the PR version's commit suffix. Historical two-field and workflow pins
remain supported. The upstream source installer owns adoption verification, and
Pages verifies the selected checkout's complete pin again before installing it.
Tools releases that provide only `truth-release` keep that native report-consumer
path; absence of a separate `truth-export` is supported. The tools pin's explicit
source SHA supplies the exporter producer identity, independently of the
mathematical source commit.
A usable pack must declare an immutable protected-dev source as its release
target and its Git tag must resolve to that source. The archive SHA-256 is
transport evidence; the tag's
64-hex suffix is the distinct logical resource digest supplied as
`--scribe-pack-digest`. The source's native `resources verify` checks every entry
before the report consumer uses it via `--scribe-pack`. The current executable is
`StrataLint.Scribe`; older sources retain the `StrataLint.Scribe.Documents` path.

The existing resource contract identifies definition bytes by logical digest;
it does not require the pack publication and checked report to share a commit.
Pages prefers an exact-source pack. Otherwise, it verifies the original pack
natively, compares each published definition's `.scribe.cs` Git blob between
the resource source and report source, and copies only unchanged definitions
into a content-addressed subset. Changed and absent scripts are excluded. A
document is excluded if it references another excluded document; exclusions
propagate until the subset's document references are closed. Entire original
definition bytes are copied or omitted, never edited. No Scribe scripts or Lean
tools run. The subset passes native `resources verify`
and the selected native report-consumer checks. Those interfaces support absent
document definitions; Pages does
not invent descriptions for unpublished scripts. Metadata retains the original
release/source/digest, consumed digest, copied count and excluded/unpublished
GIDs. A zero-resource adaptation is rejected.

When no resource publication is available, selection reports
`awaiting-scribe-publication` and skips downloading and building. This is a
successful polling attempt with a **blocked publication**, not a synchronized
source. Pages records the report source and reason on its diagnostic branch;
the internal status JSON records the wait even when the workflow is green.
Changed script content is never substituted by a published older definition.

For state-table sources with the existing `truth-export` interface, Pages runs
`truth-export --candidate-lean-report` and `dag-render --scribe-pack` from the
exact report revision. `truth-export` validates report materials, Lean closure,
all Frozen records, statement identities and declaration projections.
`dag-render` validates the dependency graph and published document definitions
against that report. Both consume precomputed evidence without running Lean.
Pages does not require a second full upstream `truth-release` issuance, event
ledger artifacts, or a whole-tree Scribe publication check to display an
already published report.

The resulting bundle explicitly uses the **Pages-owned**
`pages-report-projection.v1` manifest, `pages-source-snapshot.v1` snapshot and
`pages-source-publication.v1` coordinate. Stable transport filenames allow
existing reconciliation and topology readers to consume the native graph.
`report-provenance.v1.json` binds the original report bytes and sidecar hashes,
transport manifest, exact CI and producer attempts, source commit/tree, source
exporter revision, consumed Scribe identity and Pages adapter revision. The
bundle verifier checks these identities and all artifact hashes. The Living
Library still verifies every resolution, including quarantined dossier
candidates, against the native V2 truth export.

Historical exporters retain their native `truth-release` path and its ledger,
Scribe and frontier checks. An explicit Frozen/report mismatch on either path
records `content-validation-rejected`; no bundle is published. Legacy semantic
issuance refusals retain their diagnostic classifications. The next poll
suppresses only a rejection with the same source/tree, report archive, Scribe
identity, projection contract and adapter revision. Network, restore, build,
process termination and unknown export errors remain retryable failures.

Successful bundles are published in **the Pages repository**, under
`pages-source-<source commit>`. Structured release notes retain exact source/tree,
CI and report-producer run attempts, report manifest, Scribe asset and logical
identity, and bundle digest. Notes have a 16,384-character budget and contain
only publication coordinates. Full resource inventories remain inside the
checksum-bound `report-provenance.v1.json`, referenced by file and SHA-256 in
the notes; historical rejections remain on the diagnostic branch. Neither is
duplicated into GitHub's length-limited release body. A draft becomes public
only after upload; a public
source publication is never overwritten. These durable bundles are consumed
alongside historical upstream truth releases through the existing source,
ancestry, Library history and atomic ingestion checks.

The retained `raw-lean-report.json` has the same 3 GiB bound during report
acquisition, bundle verification and archive extraction. The declaration
catalog `truth-export.v1.json` has a 1 GiB limit. Other bundle files retain a
512 MiB per-file bound. All files share a 4 GiB expanded budget. The compressed
Pages bundle remains limited to 512 MiB. Large declaration catalogs use the
same ordered, digest-checked 64 MiB archive parts as Atlas evidence. Artifact hashes,
source identity and provenance are verified after extraction.

For a stalled publication, inspect the Pages selection summary first:

- `awaiting-scribe-publication`: no published resource input is available.
  Upstream already has `scribe-release-publish.yml` with a `ref`
  input; the upstream publication owner can publish the displayed report commit
  using that existing operation. This downstream task does not dispatch it or
  change upstream CI. Once matching inputs exist, the next Pages poll retries.
- `awaiting-upstream-ci` / `upstream-ci-failed`: inspect the exact report CI run,
  rather than the newest moving-dev run. An older verified report can still be
  published; the newer unresolved source remains visible after that update.
- `content-validation-rejected`: read the linked native diagnostic. Upstream must
  publish corrected content through its normal process. Do not relabel ledger
  states downstream, reuse an incompatible pack, or bypass native checks.
- `publication-failed`: inspect the failing acquisition/build/validation/upload
  step and retry the downstream workflow after resolving that measured failure.

Reconciliation continues to serve the last verified bundle while inputs wait or
are rejected. Published-data lag and upstream source distance are shown
separately; zero published-data lag does not confirm that latest source is live.

`research-news.json` and `research-catalog.json` are generated in the deployed site
from the same current Library snapshot. New upstream-verified resolutions appear
automatically without committing an editorial row, a result story, or a claim audit.
The generated result set follows the current snapshot, so withdrawn results are
removed from current listings while historical snapshots remain archived.
Matching editorial title/category/summary/PR links may enrich a result, but its
kind, declaration, source version and exact scope follow upstream. A PR link alone
is not evidence of Lean verification. `publications` remain editorial records.

Manual refresh: run `sync-upstream.yml` on `dev`. Presentation-only refresh: run
`pages.yml` with `rebuild_current=true`. Plain `pages.yml` dispatch defaults to real
publication reconciliation; the fixture requires an explicit `mock` input.

Dossier presentation accepts multiple valid source identifiers (for example, a
DOI plus an arXiv URL), preserving each value and validating every supplied field.
The existing primary-link preference is DOI, then arXiv, then URL. A missing H1
uses the validated dossier slug as its display title; required sections, source
hashes, declaration binding and the verified-resolution gate still apply.

GitHub metadata reads carry a unique observation parameter and request cache
revalidation. Moving dev references and run/release lists must not reuse a stale
intermediary response across polling runs: an old dev head would otherwise reject
new successful CI sources as non-ancestors. Immutable artifact digests and source
identity checks remain the admission evidence.

Before public display inspection, the existing Rust `--monitor-ready` entry
checks the publication observer's commit and the latest completed dev health
run through the repository-scoped authenticated GitHub reader. The exact
observer commit message, workflow/repository/branch identity, successful
conclusion and three-hour freshness bounds remain required. Missing, failed,
foreign, stale or unavailable evidence stops inspection. The shared public
monitor checks the four site endpoints and browser reader; it receives no API
credential. These two GitHub checks no longer consume anonymous API allowance.

Architecture history reads use the Rust `pages-history-read` helper. It retries
HTTP 429/500/502/503/504, transport failures and interrupted bodies up to three
total attempts, with one- and two-second delays. Reads are restricted to the
canonical public history index and content-addressed snapshots, with redirects
disabled, a 30-second request timeout and a 16 MiB response bound. The existing
renderer still verifies the original snapshot bytes, SHA-256, schema and release
binding before preserving history. An exhausted read or invalid snapshot stops
deployment; it never becomes an empty archive.

Generated-site caches can seed the next release even when the release or
generator fingerprint changes. The Rust `pages-archive-cache` helper moves only
digest-addressed Architecture and Library objects out of the old tree before
it is discarded. Every retained object and every subsequent cache read checks
SHA-256; corrupt bytes stop the build. Mutable history indexes, receipts and
source coordinates still come from the current public deployment. Old pages,
layouts and manifests are not copied across releases. A missing object uses the
normal bounded remote read; a warm cache downloads only new immutable objects.

Library timeline append uses the already verified previous timeline and only
the previous/current snapshot transition in Rust. It preserves earlier events
and observation numbers, including absence, anchor and resolution changes.
Bootstrap or explicit legacy history repair can still replay the archive.
Historical snapshot hashes and release bindings remain checked before output.
The Rust generation-input classifier also excludes the independent health,
publication and translation runtime sources from the render fingerprint;
renderer, archive, layout, package and schema changes still invalidate it.
The PR reading preview restores the same existing generated-site cache and
reuses input bytes only when they match a digest from the fresh public indexes
and manifest. It downloads missing or changed inputs and retains its existing
384 MiB network budget and complete browser assertions. This avoids downloading
the unchanged history and Atlas details on every presentation review.

When a presentation wake-up has no eligible release, Rust compares the prepared
generation and source-file fingerprints with `data/pages-render-inputs.v1.json`,
bound to the served deployment manifest. Identical inputs report
`unchanged-render-inputs` and skip the deploy job before restoring the full
generated cache or building/uploading a site. Changed inputs still refresh;
an absent proof bootstraps it once through a normal refresh. Malformed or
unavailable evidence fails rather than claiming no change. Explicit
`rebuild_current=true` remains a forced recovery operation.

The report consumer retries transient metadata-read disconnects, timeouts and
GitHub 500/502/503/504 responses up to three total attempts, with one- and
two-second delays. Authorization, missing-input, validation and malformed
identity errors fail immediately. These retries apply only to read requests;
release and outcome writes retain their existing behavior.

The projection subprocess does not inherit the Pages workflow's GitHub event,
SHA, run ID, output files, API token, or CI planning variables. The checked
upstream source, report and explicit export arguments supply provenance. The
source repository identity remains explicit.
