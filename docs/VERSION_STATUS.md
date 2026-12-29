# Version status contract and publication

Operational diagnostics are machine-readable data for synchronization and deployment.
The public version-status page and its navigation entries have been removed.
`write_status` writes JSON, removes a retired cached HTML page, and leaves display
assets and translation dictionaries alone.

The generated artifact is **`_site/data/version-status.v1.json`**, served at
`data/version-status.v1.json`, beside Library history and ingestion receipts.
Production `data/` is a build output, not checked-in production state. Its
schema is `contracts/pages-version-status.v1.schema.json`, discriminator
`pages-version-status.v1`; the contract uses the repository's existing Python
schema validator and requires no additional dependencies.

## Evidence and fields

| Field | Meaning |
| --- | --- |
| `observed_at` | UTC time of the last complete, valid observation. Preserved on refresh failure; null if none exists. |
| `observation` | `state`: `fresh`, `last-good`, or `unavailable`; `checked_at`: latest attempt; `halt_stage` and `reason`: observation refresh failure, separately from release progress. |
| `publication` | `observed` or `on-deploy`. The latter is conditional on atomic site publication; an artifact/cache is never proof of deployment. |
| `counts` | `published`, `received`, `verified`, `generated`, `deployed`, `pending`, `blocked`, `quarantined`. Unknown is null, never a fabricated zero. |
| `head.current_truth_release_digest` | Current live/last-good history tip, confirmed by a matching served receipt with `deployed: true`. Null if no live coordinate is confirmed. |
| `head.upstream_latest_digest` | Last published release in the existing planner's source ancestry order, independent of GitHub listing order or publication dates. |
| `head.behind` | Number of published successors after live in that order. With no deployed history, all published releases are ahead. Null if the live coordinate cannot be placed, such as a mock/deleted release. Older pre-tip gaps are reported in blocked/pending, not counted as successors. |
| `upstream.latest_published_at` | Most recent actual publication timestamp, which can belong to an older source commit. It does not order releases. |
| `upstream.stale_after_seconds`, `stale` | Configurable publication inactivity signal (default 604800 seconds / 7 days). A signal, not proof of an upstream assembly failure; unknown without a publication timestamp. |
| `halt` | Earliest unresolved release's halt in ancestor order, used to highlight the stage that needs completion. Every release retains its own halt as well. |
| `releases[]` | One row per published release: `digest`, `source_commit`, `published_at`, five boolean `stages`, `furthest_stage`, `bundle_asset`, `halt`, `quarantined_count`. |

Stage counts are cumulative over the published release set, not counts of rows
at each furthest stage. `furthest_stage` is exactly one of `published`,
`received`, `verified`, `generated`, `deployed`.

1. **Published**: `reconcile_releases.GitHub.releases()` is the only GitHub
   reader. `plan_releases()` supplies the accepted publication set, missing,
   blocked and selected computation. A second call with empty history obtains
   the complete source ancestry order from that same planner. There is no new
   GitHub reader, tag parser or release-order algorithm. Drafts, prereleases,
   mutable source commits and unsafe ancestry retain existing semantics.
2. **Received / Verified / Generated**: a validated Library history entry is
   the atomic evidence for all three, so their booleans and counts agree. This
   preserves bundle verification, the #48 resolution gate, and Library snapshot
   generation. Downloaded bytes or workflow success alone are not history
   entries. A failed verification can be reported as a halt at `verified` while
   the release's furthest *proven* stage remains `published`; no intermediate
   received-only evidence is invented. An ingestion step outcome alone cannot
   distinguish its internal verification/build gates, so it reports
   `atomic-ingestion-failed`, not an invented exact failure.
3. **Deployed**: served receipt coordinates must match served Library entry
   digests and have `deployed: true`. In normal observation mode the builder
   reads live history/receipts through the existing `read_state` in an empty
   temporary directory, preventing local staged receipts from winning its
   local-file precedence rule. A local build with history but no live receipt
   therefore stops at `generated`, with `generated-not-deployed`.

When the observation directory has no local history or receipts, the planner
and the deployment check share one served pair. During a Pages rollout a new
receipt can appear before its history entry. For the production site only,
`pages-observation-read --recover-served-pair` handles one extra deployed
receipt after an exact matching prefix. It re-reads the public history and
receipt ledger up to three times, waiting five and then ten seconds between
transient failures. Each request has a 15-second timeout and a 4 MiB response
limit. All reads stay on the public HTTPS origin without credentials or redirects.

On December 29 the same old history sometimes survived all three reads even
with distinct query strings. If the history still equals the observed old
document, the reader also checks `data/library-history/<key>.json` before
re-reading the ledger. Pages staging copies the public history there verbatim.
The key is the lowercase SHA-256 hex digest of the complete receipt ledger
serialized as compact, key-sorted JSON by Rust. A changed ledger gets a new
path. A missing copy leaves the normal retry in place. A missing canonical
index or a conflicting copy fails the observation.

The full original receipt ledger must remain unchanged. The returned history
must retain every prior entry and append exactly the release and snapshot
named by the trailing receipt. The ordinary receipt and history validators
check the result again. Conflicts and exhausted reads follow the existing
`last-good` or `unavailable` path. Recovery never rewrites an index, promotes a
staged candidate or changes release selection.

The `--for-deployment` mode projects the staged history and receipt ledger into
the complete site that will be uploaded atomically. Like the existing ingestion
flag of that name, its deployed claims are conditional until those bytes are
served. `publication: on-deploy` makes this explicit to artifact readers. Failed
run diagnostics use normal observation mode and re-read the served ledger.
An unpublished `on-deploy` local JSON is never used as last-good fallback;
only reading it from the served URL turns it into observed publication evidence.
Neither mode changes any receipt, history entry, archive or ingest decision.

The final publisher receives the artifact ID returned by the existing
`upload-pages-artifact` step. The Rust `pages-deploy` command reads that artifact's
public REST metadata and verifies its name, nonempty size, expiry, repository,
workflow run, branch and source SHA before requesting an Actions OIDC token.
It then uses the existing GitHub Pages deployment API and requires the service's
explicit `succeed` status. It keeps GitHub's ten-minute publication bound and cancels
pending work on timeout or an unknown status. GET requests have bounded retries;
deployment creation is never retried after an ambiguous write response.
`--verify-only` performs just the public artifact identity check.

This replaces name discovery through the artifact service's intermediate list:
production runs 47164323261 and 47176015790 reported no `github-pages` artifact
while REST exposed the completed upload; a rerun also encountered two same-name
artifacts. Passing the uploaded ID makes those lists irrelevant to selection.
The change affects the final step of the canonical `pages.yml` deployment job,
including manual and automatic calls on `dev`. The existing exclusive group,
admission, freshness, ingestion, permissions and environment remain in force.

Release inventory acquisition runs in the Rust `pages-release-inventory` provider.
It requests 50 releases per page. If a page exceeds 16 MiB, the reader discards
it without parsing and resumes at the same offset with ten releases per page
for the rest of that observation. The offset counts every previously accepted
release ID, including unrelated cache releases. A ten-release response over
16 MiB fails. Each observation allows 1,000 page reads including the oversized
response, fewer than 10,000 raw releases and 128 MiB of retained metadata.
All asset metadata for retained releases is preserved. The release reader must
have authenticated access to list more than GitHub's first 1,000 public results.
If new releases shift pagination offsets, Rust discards the partial observation
and restarts from page one with a new observation nonce, for at most three
complete attempts. Invalid metadata and exhausted observations still fail.

The upstream's module-cache releases made a 100-release page exceed 16 MiB.
Replaying the December 28, 2026 inventory of 1,949 upstream releases took 39 reads
instead of 195, with identical retained records and order.
Transient requests have three attempts and a 30-second timeout. Invalid JSON,
duplicate object keys, persistently repeated release IDs and exhausted bounds fail the
observation. The existing release selection, provenance and ingestion gates
consume the complete result.

The Rust `pages-observation-read` reader makes up to three attempts on
transient HTTP and transport failures when reading the diagnostic branch.
It preserves explicit 404 handling. Python adapts the command response.
Diagnostic writes are never retried after an ambiguous response.

`pending` is exactly the existing planner's entire missing list, **including**
blocked releases; `blocked` is its pre-tip subset, not an additional disjoint
count. `quarantined` counts release/problem occurrences across published history
entries, not distinct problem slugs across time. A missing legacy
`quarantined_problems` is treated as an empty list. Quarantine does not halt an
otherwise verified release or weaken resolution checks.

## Halt reasons

Each halt has `stage` (the next incomplete/observed failing stage), `reason` and
`suspected_upstream_failure`. The furthest proven stage is recorded separately.

| Reason | Evidence and display |
| --- | --- |
| `bundle-missing` | Published tag has an assets list but lacks a nonempty uploaded archive with the exact expected name. Remains published; suspected upstream assembly failure. |
| `awaiting-ingestion` | No history entry; bundle exists or assets metadata is unknown. Does not claim acquisition or verification success/failure. |
| `bundle-download-failed`, `bundle-invalid` | An explicit digest-bound worker observation. Download failure may be a network problem. |
| `acquisition-failed` | Existing acquire step failed; its download/verification substep is not independently recorded. |
| `atomic-ingestion-failed` | Existing atomic ingest failed; internal gate is not independently recorded. |
| `verification-failed`, `generation-failed` | Explicit observed failure at the named stage; never creates history evidence. |
| `generated-not-deployed` | Complete Library entry, but no matching served deployment evidence; downstream succeeded without deployment. |
| `pre-tip-replay-required` | Planner's `source_at_or_before_archived_tip`; needs historical replay, never an append behind the tip. |
| `status-refresh-failed` | Status observation failed. Kept separate from release halts and never treated as an empty release listing. |

Archive presence is metadata, not archive verification. The status builder does
not download archives, run topology, inspect Base CI logs or produce proofs.
DOI-null/OEIS handling remains in the existing reader/verification/ingestion
path and is not duplicated in this read model.

## Fail-soft behavior and its static-site boundary

The builder validates the complete observation before replacing status output.
If a source is missing, corrupt or unreachable, it keeps a validated last-good
snapshot with its original counts, digests and `observed_at`, and records the
failed refresh stage/time. With no valid snapshot it emits explicit unavailable
state and null counts. It never substitutes zero for a failed network read.

The `pages-sync-status` branch retains validated observations independently of
content deployment. These observations do not create receipts, confirm unserved
candidates, or bypass freshness/admission gates. A successful polling workflow
can still be waiting for upstream CI or a compatible resource publication.
Source metadata and report-specific CI remain separate from the moving dev head.

The Pages display monitor checks the served snapshot's schema and `head.behind`
without aging its on-deploy timestamp: an unchanged site can legitimately keep
that snapshot. A separate `publication-observer` probe checks the public
`pages-sync-status` branch's latest commit that changes `data/version-status.v1.json`,
using GitHub's path-filtered commit listing and checking its observation-writer
message, with a three-hour maximum age. Other diagnostic files share the branch
and their writes do not replace this heartbeat. This checks whether the existing
observer is still publishing. The commit timestamp is an observer heartbeat,
not evidence that a new release was deployed or that an observation is fresh;
those facts remain in the validated status content and served receipts.

`pipeline-health.yml` runs the Pages-owned Rust `pages-pipeline-health` binary
hourly and after each completed Pages deployment workflow. Completion wakes the
display monitor; its independent timer also detects a stopped health observer.
It publishes `data/pipeline-health.v1.json` to the existing diagnostic branch,
independently of the public deployment. It checks the latest decisive completed
run for deployment, upstream consumption, reconciliation, translation and
presentation refresh. Cancelled/skipped runs cannot mask a preceding failure,
and an in-progress retry does not clear it. Hourly workers have a three-hour
heartbeat; the six-hour presentation refresh has an eight-hour heartbeat.
It also checks failed/timed-out prepare and deploy jobs against the last
successful `github-pages` deployment: a later successful no-op reconciliation
cannot clear a failed presentation build. It bounds deployment history at ten
records and each failure inventory at 100 runs; insufficient coverage fails
closed rather than claiming recovery.
The reader resolves each workflow filename to a checked active workflow ID,
then reads the latest unfiltered run list and validates branch, completion and
source identity locally in Rust. GitHub's branch/status-filtered listings were
observed to lag the unfiltered run list. The display monitor also uses the
unfiltered numeric route and verifies the observer's path. A native readiness
check defers display inspection while a normal observation is running; work
stuck beyond fifteen minutes remains an anomaly. This avoids false repair
sessions during a queued or running observation.
Reads use three attempts, a 20-second timeout, 4 MiB response bounds and at most
three pages of workflow history. Unknown or stale evidence is unhealthy.

The publication observation must itself be fresh and confirm the current served
digest matches the newest published digest. A separate upstream result reads the
existing upstream `truth-release-publish.yml` workflow and the contract's
seven-day inactivity threshold. It reports upstream failure without admitting
an unrelated downstream model repair. A later actual publication for the exact
failed source supersedes that producer failure; a historical backfill cannot.
These are operational JSON and Action summaries;
they add no public navigation or status page and do not mutate upstream.

The downstream monitor checks the health workflow's conclusion and heartbeat;
the workflow summary and diagnostic JSON retain exact run/failed-step evidence.
The workflow fails for downstream faults and warns separately for upstream faults.
Recovery scope includes
the existing preview, integration and rendering modules, their regression tests
and the native publication controls. Workflow/security configuration remains
outside automatic model edits. The shared incident/model limits are unchanged.

## Workflow and offline use

`pages.yml` observes status after preflight even if no release is eligible, and
retains `version-status-reconciliation`. After ingestion/finalization/cache save,
it stages version status in `_site` before the existing freshness check and
`upload-pages-artifact`; this also runs on cache restores. Status, current indexes
and receipts travel in the Pages artifact. Immutable Library and Architecture
history bytes are published incrementally in the repository's isolated archive
reference and resolved through `data/pages-archive-locations.v1.json`, preserving
their original digests and validation. The Rust publisher enforces the official
1 GB site limit before upload; the deployment wait remains bounded at ten
minutes. No public status HTML is generated.
Large public JSON uses an immutable, digest-checked gzip transport described by
`data/pages-public-inputs.v1.json`; logical data identities and the bytes returned
to consumers are preserved. Current static concept pages remain in Pages, while
frozen duplicates use the existing verified Library version reader. The full
checkpoint retains original JSON and rendered pages for recovery.
On failure, a diagnostic observation reads local completed history against the
actual served ledger and is retained as `version-status-build`. No new deployment
is attempted on failure. The completed ingestion cache remains owned by the
existing pipeline, and status is regenerated on each publication attempt.

No-op/failed observations do not constitute deployment receipts. All original
ingestion, ordering, checkpoint and freshness checks remain fail closed.

Offline example using the committed reconciliation fixtures:

```bash
mkdir -p /tmp/pages-version-status/data
cp tests/fixtures/reconciliation/library-history.v1.json /tmp/pages-version-status/data/
/tmp/pagesvenv/bin/python -m lib.version_status \
  --output /tmp/pages-version-status \
  --releases-file tests/fixtures/reconciliation/releases.json \
  --ancestry-file tests/fixtures/reconciliation/ancestry.json
```

This fixture has 3 published, 1 received/verified/generated and 0 confirmed
deployed releases; it is not a live measurement. Assets metadata is absent, so
its bundle status is unknown, not missing. Explicit missing fixture paths fail
soft without initiating replacement network reads. To record a known failure,
provide all of `--failure-digest`, `--failure-stage` and `--failure-reason`.

```bash
/tmp/pagesvenv/bin/python -m unittest discover -s tests -p 'test_version_status.py'
node --test tests/js/version-status.test.mjs
/tmp/pagesvenv/bin/python -m unittest discover -s tests -p 'test_*.py'
node --test tests/js/*.test.mjs tests/js/*.test.js tests/research-workbench.test.mjs
```
