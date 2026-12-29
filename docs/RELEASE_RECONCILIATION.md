# Release ingestion reconciliation (Step 1c)

`lib.reconcile_releases` finds published Base releases missing from the Library.
It uses the existing `pages.yml` projection/deployment pipeline and
`living_library.build_library` archive implementation. It does not run the Base
producer, Lean, or topology while planning.

The internal [status diagnostic](VERSION_STATUS.md) projects this same planner,
Library history and served receipt evidence into `data/version-status.v1.json`.
It distinguishes publication, atomic reception/verification/generation, and
deployment, with a last-good fallback and explicit observation timestamps.

## Rebuild the currently deployed release

Pages code and UI changes can be published without waiting for another Base
release. Dispatch the existing `pages.yml` on `dev` with `rebuild_current=true`:

```bash
gh workflow run pages.yml --repo the-omega-institute/trureturing-pages \
  --ref dev -f rebuild_current=true
```

In the Actions UI, choose **Run workflow**, branch **dev**, and enable
`rebuild_current`. This explicit mode takes precedence over both `reconcile` and
`truth_release_digest`, including the default `mock`. It uses real content from
the served release; it does not select a missing release or create a mock site.
With `rebuild_current=false` (the default), all existing selection behavior is
unchanged, including an already ingested requested digest remaining a no-op.

The selection step calls `plan --rebuild-current --previous-url …`. It reads the
served `data/library-history.v1.json` with a cache-busting query, resolves
`current_truth_release_digest` to its history entry, and validates that entry's
immutable `source_commit`. A local `_site` candidate cannot override the served
coordinate. The plan returns `mode: "rebuild"`, `should_build: true` and exactly
one `selected` release; GitHub outputs include `rebuild=true`, `should_build=true`,
`release_digest` and `source_commit`. This remains possible when every missing
release is blocked. It does not need the release listing or missing-release
ancestry ordering, because it is re-rendering the already admitted current
coordinate. `--requested-digest` and `--rebuild-current` are mutually exclusive
CLI modes, and rebuild requires `--limit 1`.

The deploy job uses the same acquire → verify → build-basic → topology/Atlas →
repair-history → ingest → finalize → version-status → freshness → upload →
deploy sequence. Rebuild skips completed-site cache restore/save, so each refresh
reacquires the digest-addressed bundle and `build-basic` copies the current
`site/`, including new pages. Acquisition rechecks the served coordinate and
compares the verified bundle source with the planned commit. No new deployment
job, artifact publication shortcut or freshness exception is introduced.

`ingest --rebuild-current` re-verifies the bundle and projected source, then calls
the existing Library builder in explicit rebuild mode. The builder still runs
the exact source checkout checks, #48 resolution/Frozen gate, Atlas binding and
archive digest checks. It restores the original snapshots and timeline, renders
Library/research routes using the current Pages code, and stages the original
history entries and receipt rows. It creates no snapshot coordinate or receipt,
and preserves receipt bindings, timestamps and `deployed` values. Ordinary
`build_library` calls retain their existing same-release no-op behavior.

Missing/invalid current history, missing immutable source identity, unreadable
remote state, source/digest mismatch and damaged archives all fail closed. A
fresh site without a current release must use its initial ingestion path first.
Rebuild also requires a complete existing receipt ledger; it fails rather than
manufacturing recovery receipts. The existing explicit duplicate-history repair
still runs before ingestion and keeps its original correction/recovery rules;
those repairs are separate from the rebuild's no-append behavior.

Read-only offline selection example (the committed history is the authority):

```bash
/tmp/pagesvenv/bin/python -m lib.reconcile_releases plan --rebuild-current \
  --dry-run --history tests/fixtures/reconciliation/library-history.v1.json
```

## Read-only audit

From the Pages repository:

```bash
/tmp/pagesvenv/bin/python -m lib.reconcile_releases --dry-run --limit 1 \
  --previous-url https://the-omega-institute.github.io/trureturing-pages/
```

The `plan` subcommand is optional. Planning is always read-only, including without
`--dry-run`: it never downloads bundles, runs builds, dispatches workflows or
creates receipts. JSON goes to stdout. `--limit N` bounds the `selected` list,
defaults to 1, accepts 0 for an audit without selections, and rejects negatives.
`pending` lists **all** missing releases, including items beyond the limit.

The script paginates the public GitHub releases API, ignores drafts, prereleases
and unrelated tags, and accepts only `truth-release-<64 lowercase hex>` tags.
Base's publication workflow binds `target_commitish` to its full `source_commit`;
a mutable branch name fails. This metadata is a scheduling coordinate. The worker
subsequently verifies the bundle and checks that its publication source matches
the selected source.

The planner pins the current Base `dev` SHA and checks actual ancestry using the
GitHub compare API. Publication dates and list order do not determine ingestion
order. An existing local Base checkout can provide the same checks without
network ancestry queries:

```bash
/tmp/pagesvenv/bin/python -m lib.reconcile_releases --dry-run --limit 3 \
  --source-repo ../trureturing --source-ref dev \
  --previous-url https://the-omega-institute.github.io/trureturing-pages/
```

This reads Git objects only; it does not fetch, check out files or invoke the
producer. A missing commit or a stale local `dev` fails the check. Anonymous API
reads work without a token; optional `GH_TOKEN` raises the API rate allowance.
HTTP errors and rate limits fail the audit instead of becoming an empty list.

For local state, omit `--previous-url`: history and receipts are read from
`--output _site` by default. `--history PATH` and `--receipts PATH` select explicit
input files; a missing explicitly named file is an error. The repository root
does not contain production `data/`: those files belong to the built/deployed
site.

An offline reproducible audit is included:

```bash
/tmp/pagesvenv/bin/python -m lib.reconcile_releases --dry-run --limit 1 \
  --releases-file tests/fixtures/reconciliation/releases.json \
  --history tests/fixtures/reconciliation/library-history.v1.json \
  --ancestry-file tests/fixtures/reconciliation/ancestry.json
```

It reports 3 published releases, 1 ingested, 2 missing, and selects `sha256:bbb…`.
The fixture deliberately reverses publication dates relative to ancestry. These
are fixture counts, not measurements of the live Base repository.

## Ordering and fail-closed behavior

History digests are skipped before any download, even when their receipts are
missing. Receipts must bind to an existing history entry; a receipt without that
entry stops processing and requires restoration of the matching history. Both
JSON indexes reject corrupt coordinates and duplicate receipt digests.

Missing sources must be ancestors of the pinned `dev` and form a single ancestry
chain. Divergent sources and competing digests at the same source commit fail.
Releases at or before the archived tip appear in `blocked` with
`source_at_or_before_archived_tip`; they never get appended after a newer release.
Safe successors can still be selected. Such older gaps require historical replay
from a suitable baseline; normal ingestion does not insert them behind the tip
or pretend those gaps were ingested. The duplicate-coordinate repair below is a
separate, bounded correction to the Pages read model.

An explicit `--requested-digest` is admitted only if already ingested (a no-op)
or the oldest eligible missing release. It cannot jump over the queue.

A release can become visible between selection and acquisition as the Pages CDN
converges after publication. The acquisition adapter reports that duplicate to
the Rust publication controller with a distinct exit code. The controller
independently reads the public deployment manifest, Library history and receipt
ledger, and requires an exact release/source binding and a matching deployed
receipt. It waits at most the advertised 600-second Pages index cache lifetime
for these files to agree. Only then does the request complete without another build or upload.
Conflicting, incomplete or unavailable evidence remains a failure. Explicit
`rebuild_current` requests continue through the existing verified rebuild path.
Duplicate requests skip translation dispatch and do not extend the publication
queue. A successful no-op still cannot clear an unrelated failed build; a real
successful deployment supplies that recovery evidence.

An individual `Problems/*.md` parse failure is quarantined by the existing
Library builder, so an immutable release with one malformed dossier can still
be ingested. The public `data/library-history.v1.json` records each release's
`quarantined_problems` list, with filename-derived `slug`, source `path` and exact
failure `reason`. The same list is stored in the content-addressed snapshot at
that entry's `path`; its digest binds the audit record to the release. An empty
list means no problems were quarantined in that build, and `problem_count`
excludes quarantined dossiers. See [Living knowledge](LIVING_KNOWLEDGE.md) for
the data contract and legacy archive behavior.

This exception applies only to dossier parsing. Bundle verification,
truth-export contracts, resolution binding and formalization/Frozen checks,
Atlas/manifest and archive digests still fail closed, including checks on
resolutions attached to quarantined dossiers. Those resolutions are withheld
from display after the checks succeed. Quarantine uses the existing snapshot,
history and receipt path; it does not change release ordering, idempotency,
receipt recovery or duplicate-history repair.

## Workflow and resource bounds

`reconcile-truth-releases.yml` runs hourly at minute 17 UTC and can be dispatched
manually. It only requests `pages.yml` on `dev` with `reconcile=true`. Its
acknowledgement is not an ingestion receipt. `receive-truth-release.yml` uses the
same request after validating the notification; the digest is a wake-up hint.

`pages.yml` keeps its existing workflow-wide concurrency group, so preflight,
build and publication share the same serialized boundary. Its new `prepare` job
reads current history/receipts and computes the plan with **`--limit 1`**. No
missing eligible release means the build job is skipped. All jobs use GitHub's
`ubuntu-latest` runners, with no work sent to a Mac Studio or self-hosted producer.
The default `truth_release_digest=mock` fixture path remains available. Explicit
real digest dispatches now perform the same skip and oldest-first checks.

For the selected release, the existing worker does the following:

1. Rechecks history/receipts before downloading. Downloads one bounded archive,
   calls `vertical_smoke.extract_archive` and `vertical_smoke.verify_bundle`, and
   checks the selected source against the verified publication.
2. Runs the existing Pages/Topology projection and exact source checkout steps.
3. Calls `reconcile_releases repair-history` to remove legacy duplicate Library
   coordinates and align receipts in `_site`, then calls `reconcile_releases
   ingest` on the final Atlas. Ingestion reuses bundle
   verification, calls `build_library`, then appends the receipt. The optional
   `previous_index` argument pins the already inspected index; historical
   snapshots still use `build_library`'s original digest/contract verification.
4. Finalizes and caches the complete `_site` before attempting deployment.
5. Runs the original freshness check and deploys the site atomically.

Only the planner exposes `--limit N`; the scheduled worker deliberately consumes
one selection per run. A final `pages.yml` job checks its exact run, attempt and
completed prerequisite jobs in Rust. It explicitly dispatches health observation
after every completed attempt, and requests one more bounded reconciliation only
after successful publication and observation. A skipped deploy (empty queue or
deployment budget deferral) or failed build stops continuation; the hourly timer
remains the recovery wake-up. No-op runs cannot create a dispatch loop. A dispatch
acknowledgement remains distinct from a served receipt.

Health observation explicitly dispatches public display inspection after its own
observe job finishes, including failed results. Both children validate and await
their exact parent run before reading conclusions. These handoffs use the existing
`workflow_dispatch` interface; completion does not depend on a bot-initiated run
producing another `workflow_run` event. Only the fixed Pages, health and display
workflows on `dev` can be dispatched. Writes are never replayed after uncertain
transport, and scheduled wake-ups recover a missed handoff. The health observer's
notification job has its own `actions: write` permission; the observation job
retains read-only Actions access.

Pages publication polls the deployment ID returned by its own creation response,
accepting the documented string/numeric forms. A returned ID takes priority;
optional status URL metadata is not consumed or followed in that case. Only when
the ID is absent does the publisher parse a status URL, accepting named or numeric
repository paths bound to this exact Pages repository.
Unknown or briefly absent transition states remain pending within the existing
ten-minute bound; only `succeed` confirms publication, and explicit service
failures remain terminal. Every observed status is logged before classification
so a new server state does not disappear behind a generic failure message.

Automatic research and translation display updates use `refresh_current=true`.
The Rust queue controller consumes the planner's oldest eligible selection first;
only a valid empty selection falls back to the existing rebuild-current path.
Presentation inputs are refreshed in both cases, so repeated display wake-ups
also advance publication instead of starving it. Historical releases blocked
before the archived tip remain blocked. An explicit `rebuild_current=true` still
selects exactly the served release for deliberate operator rebuilds.

The native pipeline observer keeps `healthy=false`, `downstream_ok=false` and
the exact release gap until a fresh observation confirms zero lag. A valid gap
can nevertheless be an expected `recovering` transition: a canonical production
job must be running its exact attempt, with successful prerequisite jobs and no
failed jobs or steps. Admission/preparation have ten-minute bounds; deployment
has fifty minutes and the active run has eighty from the admission job's actual
start; time in the shared pending slot does not spend that window. The first outstanding eligible
release starts a ninety-minute progress window, extended only by an actual
successful deployment; newer releases cannot keep a stuck consumer deferred.
An otherwise healthy deployment gets the advertised 600-second Pages index
cache lifetime for public CDN propagation. A last-good zero-lag observation can
qualify only when it predates that real deployment and a subsequent refresh
failed at receipt/history acquisition. Its raw observation remains last-good;
the ten-minute window is anchored to the real publication and cannot be renewed
by no-ops. Active failed jobs or steps remain actionable. Queued-only jobs,
unknown identities, stale observations, expired bounds and unresolved failures
do not qualify.

During that evidenced transition the health workflow reports a notice with the
run, stage and deadline. The display monitor consumes that workflow outcome for
progress policy while retaining its independent HTTP, JSON, freshness and real
browser probes. Its local readiness job rechecks current publication progress
without writes, so a previously green health run cannot extend an expired
transition. The independent public probes still run when that recheck fails.
A nonzero release gap with no bounded active progress still
fails both observers. This avoids reporting every normal full build as a new
incident without treating its unserved successor as already published.

## Repairing legacy duplicate Library coordinates

`data/library-history.v1.json` is a Pages consumption projection that can be
regenerated from authoritative Base releases. Its repair does not edit the Base
append-only frozen ledger. Normal `build_library` still rejects a history that
contains multiple entries for the same `truth_release_digest`; ingestion does
not silently weaken that guard.

The explicit repair command keeps the **first entry in the original history
order for each release digest**, retaining that entry's exact snapshot digest
and metadata. Later entries for the same release are removed from the index.
Distinct releases keep their relative order, and `current_truth_release_digest`
is set to the surviving tip. The command verifies retained snapshot bytes and
release bindings with the same loader as `build_library`, then rebuilds the
content timeline with the existing timeline generator so its observation indexes
refer to the shortened history. Content addressed snapshot files are retained;
the correction is to their index, and can be reversed from the original state.

For a local site or downloaded projection (including its referenced snapshots):

```bash
/tmp/pagesvenv/bin/python -m lib.reconcile_releases repair-history \
  --output _site > /tmp/library-history-repair.json
```

To read missing inputs from the deployed site and stage the repaired projection:

```bash
/tmp/pagesvenv/bin/python -m lib.reconcile_releases repair-history \
  --output _site \
  --previous-url https://the-omega-institute.github.io/trureturing-pages/ \
  --for-deployment > /tmp/library-history-repair.json
```

JSON stdout uses `pages-library-history-repair.v1` and includes `changed`,
`before_count`, `after_count`, `removed_entries` and `removed_receipts`. Output
contains the clean `data/library-history.v1.json`, aligned
`data/ingestion-receipts.v1.json`, retained snapshots and the rebuilt timeline.
The command stages Library data; `pages.yml` completes the successor release's
Atlas, pages, manifest and deployment. A standalone repaired index is not a
complete site, and its retained tip can have a different Atlas digest from the
currently served manifest. Keep the original projection when preparing a manual
repair for review or rollback.

Receipts pointing to removed entries are deleted, including legacy ledgers that
contain receipts for both copies of a release. Surviving receipts retain their
binding, timestamps and `deployed` value. Missing receipts for retained entries
are restored using the existing ingestion recovery path: `ingested_at: null`,
with the recovery time in `recorded_at`. An unrelated orphan receipt aborts a
duplicate repair before either index changes; it may be evidence of CDN lag and
is not discarded as a duplicate. Normal planning/ingestion still reject duplicate
receipt ledgers, so those must first be repaired locally before planning from
that local output.

Repair takes the same ingestion and receipt locks as the worker, prepares and
validates the cleaned ledger, writes receipts first, and replaces history last.
If interrupted between the replacements, cleaned receipts still match entries
in the old history, and retry completes the correction without changing their
times. An already clean history is a no-op: index/artifact bytes and modification
times are preserved, no snapshots are downloaded, and missing legacy receipts
remain the responsibility of normal ingestion recovery.

After this change reaches `dev`, a normal `pages.yml` dispatch with
`reconcile=true` selects at most one oldest eligible missing release. Its deploy
job runs repair immediately before ingestion and publishes both repaired history
and receipts with the complete successor site. The repair report is included in
the job summary. Completed cache restores skip both steps because repair already
preceded the cached ingestion. When no release is eligible, preflight still skips
the deploy job; the standalone command remains available to prepare a correction.

## Receipts and recovery

Successful ingestion generates `data/ingestion-receipts.v1.json` beneath the site
output, with schema `pages-ingestion-receipts.v1` and an `entries` array:

```json
{
  "release_digest": "sha256:<64 hex>",
  "library_entry_digest": "sha256:<64 hex>",
  "ingested_at": "2026-09-11T03:00:00Z",
  "recorded_at": "2026-09-11T03:00:00Z",
  "deployed": false
}
```

`library_entry_digest` is the existing Library entry's `digest`, not the Atlas
graph digest. Each release has at most one immutable receipt. File replacement is
atomic under a local lock; retries preserve existing rows and their times.
Changing an existing receipt's Library binding is rejected. The explicit legacy
repair described above can remove a receipt for an entry being removed and then
recover a missing receipt for the retained entry; normal append never rebinds it.

Local ingestion records `deployed: false`. `pages.yml` uses `--for-deployment` to
stage new `deployed: true` rows in the candidate site that will be published as a
unit with its history. **Only the served site's ledger confirms publication**;
a candidate directory or cache is not evidence that deployment succeeded. A
failed deployment leaves the served ledger unchanged. Existing receipt rows are
never edited to toggle status: `deployed` describes their original publication
context, not an independently mutable deployment monitor.

`build_library` writes its history index last. If execution stops after that
write but before the new receipt, the next ingestion attempt uses the local
history, skips bundle verification/building, and appends the missing receipt.
The original ingestion time is unknowable for a legacy entry or a lost receipt,
so recovery records `ingested_at: null` and the actual recovery time in
`recorded_at`. Prior remote receipts are preserved before the Library commit
point so that recovery retains their original timestamps. Missing legacy
receipts are also recovered when the next release is ingested.

The workflow caches completed generation by truth-release digest, generation
input fingerprint, and Pages commit. The release/fingerprint prefix also permits
reuse across presentation revisions, including `rebuild_current`. Generation
inputs include Python/C# producers, build configuration, the publication workflow,
non-presentation site data, and transitive local JavaScript imports of offline
tools. New truth releases or changed generation inputs use the normal build path.

`lib.pages_incremental` seals every output file's SHA-256 and the source inventory.
On restore it verifies the complete inventory, Library/Atlas bindings, and the
**freshly fetched served** history and receipt prefixes. Changed presentation
files are copied or deleted; generated artifacts keep their bytes and mtimes.
If a changed source path was overwritten by a generator, or a new source would
collide with generated content, restoration declines and the full build runs.
The reviewed Chinese cache has an explicit projection path: Rust re-admits it
against the saved English source bound to this exact cached deployment. Updating
that projection preserves topology, layouts and archives even when generation
previously removed translations for other sources from the shared cache.
Corrupt output or stale history fails closed. The deployment manifest is rebound
to the current Pages commit/tree. Version status and deployment freshness still
run on every publication.

The completed site is saved **before** archive publication and Pages deployment,
so a publication retry can skip bundle acquisition, source checkout, projection,
topology, and Library generation. The complete checkpoint retains every original
history object. GitHub Pages receives a complete, smaller public artifact after
immutable history has been published separately.

### Incremental immutable archive publication

[GitHub Pages limits](https://docs.github.com/en/pages/getting-started-with-github-pages/github-pages-limits)
require a published site no larger than 1 GB and limit deployment to ten minutes.
The December archive had grown beyond that site limit; extending the publisher's
polling timeout cannot extend GitHub's service limit. The Rust archive publisher
checks the public site's byte count before writing remote objects and enforces
the 1,000,000,000-byte limit before upload.

For planning and publication, `public_bytes` counts the public content before
the two generated maps, the HTML adapter and the optional Library history
copy. `public_upper_bound_bytes` reserves
the archive location map's 12 MiB maximum, the public input map's 4 MiB maximum
and at most one adapter tag per public HTML file at its actual directory depth.
The publisher replaces both maps, so their presence in a retry or staging input
does not consume a second reserve.

If both indexes fit the observer's 4 MiB per-file limit and there is room
after those reserves, the upper bound also includes `history_copy_bytes`.
Staging writes one copy of the current Library index for
[public receipt confirmation](VERSION_STATUS.md#evidence-and-fields).
Only the current publication carries this copy. It stays out of the build
cache and archive. If it would exceed the budget, this field is zero and
the observer continues using the canonical indexes. Staging validates both
maps and reports the actual `public_bytes` written, including all additions.

Content-addressed Library and Architecture objects are appended to the isolated
`refs/notes/pages-archives` Git reference in this repository. Ordinary development
branch fetches do not fetch this reference or its blobs. Each push contains at
most 32 new objects and 256 MiB of original bytes; a temporary bare, shallow
`blob:none` partial clone holds only that batch and is removed after use. Existing
objects are reused after exact Git-blob and SHA-256 checks. Pushes never force an
update or delete old objects. A completed batch remains recoverable if the next
batch or the final Pages deployment fails.

When the small root index changes, the publisher retains the verified bytes it
already read and seeds that one old blob into the final temporary batch. Git can
then use it as a thin-pack delta base without lazy-fetching history blobs. The
index is limited to 32,000 objects, 10,000 public input catalog entries and
12 MiB. The size bound covers the longest permitted paths and the complete
catalog at that object count. A retry reuses objects from completed batches.

The publisher reads the pinned root tree, `data/` and its five allowed
directories by Git tree SHA. This avoids the [7 MB recursive tree response
limit](https://docs.github.com/en/rest/git/trees#get-a-tree) as release-specific
Atlas shards accumulate. A truncated directory, a mismatched SHA or an
unexpected path stops publication before any upload.

The reference's `archive-index.v1.json` binds each object to its stable commit,
Git blob, SHA-256 and byte count. The public site carries
`data/pages-archive-locations.v1.json`; readers resolve canonical history paths to
credential-free, CORS-enabled `raw.githubusercontent.com` URLs at those commits.
Canonical index paths, original compressed bytes, content digests, schema checks,
source identity and release bindings remain unchanged. The map is a transport
adapter, not a replacement history or receipt authority.

After archive publication, `pages-archive-store stage` verifies that every
omitted history object has a matching published location and stages the remaining
public files outside `_site`. It retains the complete `_site` for checkpoint
validation and recovery. Initial backfill can use the manual
`archive-bootstrap.yml` workflow, which restores an existing complete production
cache and publishes only missing objects without deploying Pages. Both workflows
use the existing repository token; no new credential or upstream output is
required. Bootstrap and normal publication should run sequentially; a stale
concurrent writer fails closed rather than overwriting the archive reference.

The size gate also measured 3,316,170,875 bytes outside Library/Architecture
history in the December production cache. This included three identical
270,493,527-byte graph files, 339,596,405 bytes of Lean evidence, and 566,499,790
bytes of current frozen Wiki output. Moving history alone was insufficient.

The same Rust publisher now includes existing content-addressed startup and
Spaces objects. Large JSON under `data/`, and release relation indexes, retain
their original bytes in the complete checkpoint. Their immutable gzip objects
are deduplicated by original SHA-256 and published to `data/public-inputs/` in the
archive reference. A durable catalog reuses the previous encoding without
downloading or recompressing it. The public `data/pages-public-inputs.v1.json`
maps logical paths to original digests, expanded sizes and immutable gzip
coordinates. Browser and native transport adapters verify compressed and
original digests and expansion bounds before returning the original bytes to
the existing consumers. Public `/api/v1/` resources remain in the Pages artifact.

Current static concept pages remain served directly. Each page uses its linked
prerequisites and consequences as the static dependency diagram. When the
relationship data passes verification, the interactive map reuses those lists
in the two-column view. The static links remain usable without JavaScript or
when the relationship data fails validation. The knowledge index retains the
same JSON fields and uses compact separators.

Frozen per-node duplicates use the existing 404 route to the verified Library
version reader. Staging requires their original release in Library history and
the reader to be present.
The complete cache keeps those original rendered files. The public staging copy
loads the transport adapter before page scripts, without altering cached HTML.
PR reading previews exercise the same gzip adapter locally while retaining all
original inputs. The manual bootstrap workflow accepts `measure_only=true` on a
candidate branch; archive publication itself still requires reviewed `dev`.

Metadata planning and status observations share an immutable ancestry cache,
persisted between workflow runs and passed from preparation to deployment.
Only comparisons of two full commit SHAs are reused; dev HEAD, release listings,
workflow metadata, and served ledgers remain fresh reads. Positive ancestry facts
can establish transitive ancestry when dev advances. Negative facts apply only
to the exact compared pair; a force push cannot establish a new positive path.
For one observation, the Rust reader uses proven paths from the current Library
tip to rule out the reverse comparisons for its strict descendants. It never
writes these deductions to the cache. A missing path leaves the comparison
unresolved and the planner still checks for earlier releases and forks.

GitHub caches are evictable. An interrupted build without a complete checkpoint,
an evicted checkpoint, or a generation input revision may require
recomputation. The deployed history and receipts remain the durable source of
truth for deduplication; the cache is a recovery optimization. HTTP errors never
reset that state, and state-index reads use a cache-busting query to avoid reusing
an older CDN response during queued runs.

### September 26 deployment diagnosis

Run [36247258592](https://github.com/the-omega-institute/trureturing-pages/actions/runs/36247258592)
failed in `actions/deploy-pages` after ten minutes of GitHub reporting
`syncing_files`, ending with `Timeout reached, aborting!`. The archive was
294,350,617 bytes. The preceding successful run
[36174920508](https://github.com/the-omega-institute/trureturing-pages/actions/runs/36174920508)
uploaded 294,271,266 bytes and completed the final deployment in seven seconds.
This does not establish archive growth as the cause of the timeout.

Both runs also spent minutes repeatedly recomputing metadata status. The failed
run spent 5m39s in preparation status and 5m36s staging status, then another
observation after failure. Generation and Library ingestion added roughly four
minutes. Immutable ancestry reuse addresses those repeated comparisons; generated
site reuse addresses presentation refreshes and retries. Earlier 3–5 minute
samples 35549992189 and 35567622023 skipped the deploy job, so they are not full
publication baselines. First use after this change requires warming the caches;
cache eviction and new generation inputs still require cold work.

If publication times out after a complete build, retry the failed deployment job
of that run while it is still the intended revision. Keep the existing freshness
checks and inspect the served deployment manifest afterwards. An uploaded artifact
or a saved cache alone does not mean the site was published.

## Verification

```bash
/tmp/pagesvenv/bin/python -m unittest discover -s tests -p 'test_reconcile_releases.py'
/tmp/pagesvenv/bin/python -m unittest discover -s tests -p 'test_repair_history.py'
/tmp/pagesvenv/bin/python -m unittest discover -s tests -p 'test_rebuild_current.py'
/tmp/pagesvenv/bin/python -m unittest discover -s tests -p 'test_pages_incremental.py'
/tmp/pagesvenv/bin/python -m unittest discover -s tests -p 'test_*.py'
```

Tests cover metadata pagination and anonymous reads, missing sets, ancestor
ordering, limits, history skips, receipt append/idempotency and rebinding,
interrupted writes, checkpoint corruption and stale history, the existing
verifier's rejection of damaged bundle bytes, and workflow bounds/reuse. Repair
tests cover duplicate coordinates and receipts, stable first-entry retention,
byte/mtime idempotency, timeline observation indexes, resumed ingestion through
the real bundle verifier and existing Library builder, damaged snapshots,
unrelated orphan receipts, interrupted replacement, local/CDN precedence, CLI
artifacts and deployment ordering.
Real API counts must be obtained with the live dry-run command; failed network
access must never be reported as zero missing releases.
