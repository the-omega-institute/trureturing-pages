# Independent Chinese translation agent

Pages operates two separate downstream workers. Display health and maintenance
inspects public pages and can prepare bounded code repairs. The Chinese
translation agent consumes released research prose and publishes reviewed
translations. Their workflows, concurrency groups, model secrets and cost records
are independent. Neither requires a local operator loop.

The complete translation pipeline is the Rust executable in
`tools/translation-agent`: source/cache admission, notation protection, provider
integration, independent model review, selection, durable reservations,
cooldown/attempt limits, two-item concurrency, atomic result checkpoints and
compare-and-swap publication. Its Cargo lockfile and Rust 1.95.0 toolchain are
pinned. Production jobs require no Python runtime. The old Python coordinator
remains a compatibility reference for historical tests; no Action invokes it.
PR checks use a separate concurrency group from production.

A successful Pages deployment dispatches `research-translations.yml` with its
exact release digest. Before any model work, the agent checks the served source
and deployment manifest against that coordinate. An hourly check at minute 47
recovers a delayed CDN update, a missed dispatch or a remaining bounded batch.
If valid public files have not reached the dispatched coordinate after the
bounded source check, `prepare` reports `awaiting-served-release` and defers
without reading or changing reservations or calling a model. Invalid source or
manifest data and transport failures still fail. A source check without an
expected release also fails if the source and manifest remain inconsistent.
Healthy checks and already translated sources use no model calls. Accepted text
is reused by the existing source-bound cache; publication refreshes the current
site through `pages.yml`. That refresh wakes translation again, but the reviewed
cache makes the follow-up a no-op.

The workflow has three permission boundaries:

1. `prepare` reads published content and the existing cache, then persists task
   reservations in `data/research-translation-agent.v1.json` on the existing
   `pages-translations` branch before admitting a model job. Contents writes use
   the observed file SHA; conflicting or unavailable history stops admission.
2. `translate` receives only the frozen task artifact and the dedicated
   `RESEARCH_TRANSLATION_API_KEY`. Its GitHub token has read permissions and
   checkout does not persist credentials. Each item has one translation request
   and one independent review request, each with a fresh fixed prompt. This is a
   model worker without code execution, tool calls, nested agents or persistent
   conversation history.
3. `publish` checks the exact run attempt, reserved source, fixed model, literal
   preservation and full-source fidelity review before updating the existing
   cache. It never receives the model key. Successful siblings survive a failed
   item; partial results are checkpointed in the worker artifact and verified
   separately. Only changed, accepted cache bytes request a site refresh.

Rejected drafts retain their exact review issues and previous masked translation
in the same persistent task ledger. A later admitted attempt can correct that
draft, instead of discarding the review and generating from scratch. Successful
publication removes the resolved feedback. Source hashes and old cost records
retain their existing format; migration does not reset any allowance.

The task ledger is required for model work. A missing or corrupt ledger fails closed for operator reconciliation. Reservation history
is not an expiring artifact, and neither a workflow retry nor a new source pin
can erase the history for identical prose.

Current usage bounds are sixteen items per run, two model requests per item,
128 reserved requests per UTC day, 96 KiB per request, and 8,192 output tokens
per request. Transport failures are not replayed: uncertain effects consume
their reservation. Each unchanged text can receive at most three attempts, with
at least six hours between attempts. Exhausted tasks stay pending in the run
summary; hourly wake-ups do not reset them. New or changed prose has its own
task identity. These bound usage and repetition, rather than setting a provider
currency cap. Both workflows use standard public-repository hosted runners;
model use is billed separately by its provider.

A wake-up with work deferred by the daily allowance, six-hour cooldown, or an
existing reservation succeeds with an explicit notice, pending counts and exact
reasons. The summary includes the UTC allowance reset when it is full. Pending
work alone is not an execution failure. Rejected or incomplete attempted work,
unavailable providers, corrupt state and current text that has exhausted three
attempts still fail; exhausted IDs remain actionable even when the daily budget
is also full. Accepted siblings are published before reporting failed work.
Automatic display refreshes prioritize the oldest eligible release, then rebuild
current when the release queue is empty.

`inspect --directory /path/to/inspection` reads the current published source,
authoritative cache and durable ledger without reserving work or calling a
model. It reports accepted/pending counts and saves the current pending pool.
Adding `--candidates fields.json` validates corrected notation before any paid
work.

An active operator can take over the currently published pending pool immediately:

```sh
cargo build --locked --manifest-path tools/translation-agent/Cargo.toml
tools/translation-agent/target/debug/pages-translation-agent takeover \
  --operation operator-YYYYMMDD-task --directory /path/to/current-task
```

This is an explicit local operation using the existing NyxID login and the same
fixed model/independent review, not a schedule wake-up or automatic budget reset.
It reserves at most 64 pending items and 128 requests for the named operation in
`operator_runs` before transport, and allows at most six explicit operator
operations per unchanged text. Each invocation remains finite; Action runners
cannot select this mode. It records its own requests without deleting or
refunding the automatic daily history. Both modes consult the same pool and
accepted cache. Live automatic and operator claims prevent the other mode from duplicating
active work; claims are released only after cache publication. Actual request
counts are checkpointed in the durable run record.
The operation cannot be replayed under its name, and an existing local result
file prevents model re-execution. Interrupted transport is never retried.

For a correction, supply `--candidates fields.json`, an object keyed by current
result ID with all eight Chinese fields. Local notation checks run before the
reservation. Only one independent review request is then needed per item;
generation provenance identifies the operator edit rather than inventing a
model-generation receipt. Review approval is still required. Failed siblings
remain in the pool with their issues. `publish-takeover --directory ...` can
republish an already reviewed checkpoint after a storage conflict without
calling the model again. Cache writes are bound to the exact previously read
Git blob SHA, preventing an operator and Action from overwriting each other's
accepted entries. After accepted text is saved, request the existing
`pages.yml` rebuild-current path and verify the served Chinese cache.

The model remains `gpt-6.2-sol`. Existing formula, code, numerical, quantifier and
scope checks remain authoritative. Unreviewed or rejected translations never
replace original text. Translations do not change mathematical source, formal
proofs, release ownership, mail, publication decisions or upstream workflows.

Run `cargo test --locked --manifest-path tools/translation-agent/Cargo.toml`,
`python -m unittest tests.test_research_translation_agent
tests.test_research_translations tests.test_workflow_syntax` and
`node --test tests/js/research-translations.test.mjs` for local checks. Hosted
inspection separately establishes current public data and credential routing.
