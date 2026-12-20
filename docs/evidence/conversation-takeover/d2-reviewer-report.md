# D2 independent design review of `docs/conversation-takeover.md` (Revision D1)

**Path shorthand:** `core/` = `crates/arco-core/src/`, `proto/` = `crates/arco-proto/src/`, `api/` = `crates/arco-agent-api/src/`, `codex/`, `claude/`, `acp/` = `crates/arco-agent-{codex,claude,acp}/src/`, `cpui/` = `apps/windows-cpui/src/`, `web/` = `apps/web/src/`. `L<n>` is line n of the design at the verified hash.

## 1. Identity evidence and hash

- **Model ID in my system prompt (verbatim):** "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."
- **Raw output** (Git Bash, worktree root):
  ```
  $ claude --version; echo "exit=$?"; printenv CLAUDE_EFFORT; echo "exit=$?"
  2.1.346 (Claude Code)
  exit=0
  max
  exit=0
  ```
- **Concrete model = Claude Opus 5.5:** confirmed only by the exact ID `claude-opus-5-5` in my system prompt. `claude --version` reports the CLI version, not the model, and I cannot inspect API request metadata.
- **Effort = max:** `CLAUDE_EFFORT=max` shows the effort configured for this process. My system prompt states no effort, and I cannot observe the effort the server applied. Record it as "configured max, effective effort unverified".
- **Design file:** `sha256sum` gives `7298c57bc2d19ad1e2dfea0be929ea8ea8c6aed76065fae439240615f034c44e`. The file has 376 lines, is labeled Revision D1, and matches the expected hash.
- **Baseline:** HEAD is `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. `git status --short` shows three modified tracked docs (`SECURITY.md`, `docs/API.md`, `docs/agents/claude-notes.md`), the untracked design and the untracked evidence folder.
- **What I did:**
  - I only read, using Read, Grep, sed and git commands in this worktree.
  - `git diff --check` on the three tracked docs is clean, and every relative link in the design resolves.
  - I did not create, edit, move or delete any file. I ran no builds, launched no agents, fetched nothing from the network, spawned no subagents and contacted no remote machines.
  - The only non-read action was updating Kettu's progress indicator, which writes no repository file.

## 2. Verdict

**REVISE.** There is no blocking finding. D1-10 (major) is only partly resolved. The revision also introduces **7 major and 12 minor** new findings (D2-01 to D2-19). Several of them affect at-most-once delivery, queue custody and recovery.

## 3. Recheck of D1 findings and simplifications

| ID | Status | Evidence | Still missing |
|---|---|---|---|
| D1-01 | Partly | <ul><li>Bound sends never enter `Thread.queue`, so the actor alone owns the FIFO, and drains need permits (L248, L250).</li><li>Stop no longer destroys work: queued entries become Returned holds and their receipts are revoked (L251).</li><li>New steer rule (L250) and matrix rows (L283–286).</li><li>API.md now documents 1.0's interrupt clearing. Verified: `core/sessions.rs:1600–1612`, and the receipt is recorded at enqueue (`:2977`).</li></ul> | <ul><li>cancel/edit bypass the first-bind gate (D2-03).</li><li>How queued and held content reaches clients is undefined (D2-04).</li><li>The explicit-steer behavior change is undocumented (D2-09).</li></ul> |
| D1-02 | Resolved | L64 uses `has_work()` without descendants and leaves A attached. This matches `core/sessions.rs:2443–2449`. Descendants block only restarts (`:1275–1280`). | — |
| D1-03 | Resolved; minor gaps remain | <ul><li>Desktop-only `conversations.lookup` in batches of at most 128.</li><li>Membership stream and one row per conversation.</li><li>Search and completion hits mapped to the conversation.</li><li>Overlays mirrored with a pending-projection flag, and drafts moved under an alias.</li></ul>(L33–36, L195, L207, L210) | <ul><li>No method to subscribe to membership changes (D2-07).</li><li>The unread claim is wrong (D2-12).</li><li>Unused candidate sessions show up as rows (D2-13).</li><li>The change event mixes two sequence streams (D2-11).</li></ul> |
| D1-04 | Resolved | Targets read only the option cache and account registry. A cache miss offers an explicit "Load models" through the prepare path (L22, L194, L210), which avoids `core/service.rs:1480–1497`. | Catalog age has no stored timestamp (D2-16). |
| D1-05 | Resolved | <ul><li>Effective values are compared after `normalize_option_danger`, including defaults.</li><li>Planning, read-only, sandbox, approvals and tools are checked separately.</li><li>Widening or incomparable permissions pause; consent is bound to fingerprints; consent comes before a widening launch.</li></ul>(L89, L103, L187) | Cross-tool pairs will almost always be "incomparable", so nearly every cross-tool takeover needs review. That is acceptable. |
| D1-06 | Resolved in the design | <ul><li>Codex usage = difference in `total` per thread, epoch and turnId, never `last` or TurnEnd.</li><li>A synthetic context fill counts as a reset.</li></ul>(L85, L126; V7 at L160). The current TurnEnd copies `last` (`codex/session.rs:435–437`). | Validation against the installed protocol, which L126 acknowledges. |
| D1-07 | Resolved | Reservation R = (occupancy + new input) × K + output, with K the p90 of the last 32 turns and a fallback of 3. Known exclusions apply, and the UI discloses expected overrun (L135–139). Transfer size is clamped by the budget (L112). | — |
| D1-08 | Resolved | <ul><li>Extraction uses structure only, with user text quoted verbatim.</li><li>Only explicit pins label decisions; success means exit code 0 only.</li><li>Seeding for legacy threads is bounded.</li></ul>(L97) | — |
| D1-09 | Resolved; the trade-off is justified | Option A: one native prompt with the edited handoff block followed by the unchanged blocks. Transfer is disabled if the runtime flattens blocks or changes slash-command behavior. No separate context turn (L106–108). | Returned content must keep block roles (D2-14). |
| D1-10 | Partly | Appendices A–C add DTOs, methods, adapter traits, paging, actor limits, transitions, the write matrix and DDL. | <ul><li>Phases and transitions are incomplete and inconsistent (D2-06).</li><li>Schema and contract gaps (D2-07).</li><li>Segment bounds are unstable (D2-08).</li><li>No path for queued content (D2-04).</li></ul> |
| D1-11 | Resolved | <ul><li>The actor never awaits `operations`, and the budget is reserved before the write worker takes it.</li><li>Lock order is defined.</li><li>The managed write runs outside the locks with an in-flight flag; controls use a separate path.</li></ul>(L252, L248) | Rename the "registry gate", and require attach and idle release to honor the in-flight flag (D2-17). |
| D1-12 | Partly | Matrix with `P` and `I` busy reasons plus error mapping (L279–295). The API.md and SECURITY.md proposals are labeled. | <ul><li>Legacy interrupt can't name a generation (D2-10).</li><li>No defined response for a legacy send that is accepted and then held (D2-04).</li><li>Steer regression undocumented (D2-09).</li></ul> |
| D1-13 | Resolved | <ul><li>A correlated refusal proves non-delivery (L69, L271).</li><li>Exits added: Continue without resending, Send again (may duplicate), Accept current settings (L75).</li><li>The reservation becomes a provisional charge (L75, L270).</li></ul> | The "Possible" phase is missing from the phase model (D2-06). |
| D1-14 | Resolved as a labeled trade-off | Policies cover managed conversations only and include paired sends. Unknown models get scoped buckets, and aliases merge only with verified resolution (L131–133). | Model totals leave out unbound threads. Recommendation: while a model policy is active, enroll new CPUI threads automatically. |
| D1-15 | Resolved | PROTOCOL_VERSION stays 1, with a separate local revision. Controls are disabled on not_found or unauthorized (L30, L193). Verified: `core/server/rpc.rs:222–226, 764–767` and `core/server/auth.rs:224–231`. | — |
| D1-16 | Resolved | The native overlay stays authoritative and the binding keeps only a snapshot. Restores go through `save_option`, with a durable before-image (L34, L77). | — |
| D1-17 | Resolved | Core holds accepted content only until settlement or return to the draft (L53). | Where large payloads live is contradictory (D2-15). |
| D1-18 | Partly | Core keeps 4,096 terminal receipts per device plus all unsettled ones, and adds legacy fences (L254). | <ul><li>The sequence fence is defective (D2-02).</li><li>Legacy fences stop at a 65,536 cap, and "renewal" for the shared `local` device is undefined.</li></ul> |
| D1-19 | Partly | A sibling marker carries the store ID, and either orphan case blocks writes (L42, L299). | A crash during first initialization can lock writes out, and there is no reset when the database is lost without a backup (D2-05). |
| D1-20 | Resolved | A stable `Target` is persisted and revalidated before dispatch (L22, L174, L262). | — |
| D1-21 | Resolved | A session on another binding is created only at approved dispatch preflight (L65, L81). | Empty candidate sessions are visible as rows (D2-13). |
| D1-22 | Resolved | Quota signals are named per adapter, and manual selection stays available (L91). | — |
| D1-23 | Resolved | Raw dimensions are captured before conversion, keeping absent distinct from zero (L120, L128, L190, L227–233). This matches the folding at `claude/session.rs:1581–1608`. | — |
| D1-24 | Partly | ACP acceptance now requires the matching successful `session/prompt` result (L87). | That result arrives only when the turn ends, and errors after execution are not classified correctly (D2-01). |
| D1-25 | Resolved | Local wire logs stay verbatim; exports are redacted; unsent previews are never logged (L116). | — |
| D1-26 | Resolved | The design no longer contains workflow notes. | — |
| D1-27 | Resolved | Renamed to `conversations.release` (L203). | — |
| D1-28 | Resolved; the trade-off is justified | Final review waits until the barrier releases (L103). | An unattended "wait, then switch" with transfer or an access change stalls at review. Add a notification and a review surface (D2-18). |
| D1-29 | Resolved | The API.md `queue` event and 1.0 interrupt clearing, and the claude-notes file-hint text, match `core/sessions.rs:1600–1612, 2961–2993`, `web/api/bindings/ThreadEvent.ts:12` and `claude/session.rs:1427`. | Pre-existing gap: API.md omits `threads.steerQueued` (D2-19). |
| S01 | Resolved | Segments plus one slot per operation (L48, L55; DDL L320–324). | How segment bounds are represented (D2-08). |
| S02 | Resolved | Only two delivery choices remain (L105–106). | — |
| S03 | Resolved | Byte-based estimate with a margin (L114). | — |
| S04 | Resolved | No historical backfill (L129). | — |
| S05 | Resolved | Cached catalog filtered in the client, capped at 512 (L22, L210). | — |
| S06 | Partly; intent justified | The reviewed Send plus an audit grant is the authorization. The union of source accounts is kept (L116). | No storage for lineage or grants (D2-07). The 32-entry overflow cliff is unnecessary. |
| S07 | Resolved | L53 | — |
| S08 | Resolved | L51; DDL L351–361 | — |
| S09 | Resolved | L65 | — |
| S10 | Partly; justified | The route version is the conversation revision and the lease is gone. Native generation, event sequence and policy version stay (L258). | A separate `layout_revision` and duplicate lineage/epoch counters remain. |
| S11 | Partly; justified | Per-span kind and digest are kept to avoid silent gaps (L99; DDL L346–350). | — |
| S12 | Partly | Extracts and rollups are described as asynchronous and rebuildable (L376). | Their storage is not specified, and the DDL is one fully synced database (D2-07). |
| S13 | Resolved | Private serde types without TypeScript export (L30). | A new event variant needs `#[ts(skip)]` (D2-11). |
| S14 | Resolved | L106 | — |

## 4. New findings

### Major

**D2-01 · major · ACP acceptance proof arrives only when the turn ends** (ACP row L87, Dispatching and Confirmed L67–70, segment opening L55, outcome rule L236; V3 at L156)

- **Initial state:** the conversation is on Codex A. The user takes over to a capable ACP agent B on a new binding.
- **Trigger:** dispatch writes `session/prompt`. B streams `tool_call` updates and asks for a permission. The prompt result arrives minutes later.
- **Violated:** L87 makes that result the only acceptance proof and says updates cannot prove acceptance. Binding, segment and route are committed only on proof (L68, L55). L236 says errors after partial execution count as delivered with failure.
- **Consequences** (inference from the code facts below):
  1. The operation stays in Dispatching for the whole turn. No segment exists for B, so the logical timeline cannot show B's live output. The header still shows "current A / scheduled B" while B is running. Approvals still work through B's native thread (L286), but the timeline has nowhere to show them.
  2. A Core crash mid-turn always ends in Unknown, even though updates showed that execution had started.
  3. The design never says whether updates can disprove non-execution, and L87 excludes them as evidence. An error result that arrives after tool updates can then be treated as a correlated rejection (L69). Prior options are restored and the content is offered for resending, so a turn that already edited files can be repeated.
  4. For ACP, Confirmed and Settled happen at the same moment, so "track running work until terminal settlement" never applies.
- **Code facts:**
  - `acp/session.rs:545–602`: `complete_prompt` runs when the `session/prompt` reply arrives and ends the turn.
  - `acp/session.rs:235–271`: the adapter itself resubmits the prompt after error -32000.
  - `docs/agents/acp-notes.md:49–53`: "`send` returns once the prompt is written. Turn completion and errors are reported in events".
  - `docs/agents/acp-notes.md:119–123`: in the wire log, `tool_call` updates come before `session/prompt {"stopReason":"end_turn"}`.
- **Fix:**
  - (a) Open a provisional, clearly marked segment at the write. Commit it on proof and drop it on proven rejection.
  - (b) Treat any successful prompt result, including `cancelled`, as proof.
  - (c) Count an error as proof of non-execution only if no `session/update` for that session arrived after the write. Otherwise record delivered-with-failure or Unknown.
  - (d) After a restart, show the observed updates and make "Continue without resending" the default exit.
  - (e) State that `submit_once` disables the -32000 resubmission.
  - (f) Add V3 and V5 cases: error after tool updates, crash mid-turn, permission request before the result.

**D2-02 · major · The device sequence fence breaks under concurrent requests and time-based eviction** (receipt rules L254, `Key` L179, `capabilities` L193; DDL L325, L335–339)

- **Initial state:** CPUI submits M1 in conversation X with `deviceSeq` 10, then M2 in conversation Y with 11.
- **Trigger:** Core handles requests concurrently. Y's actor commits 11 before X's request reaches the writer.
- **Violated:** L254 says to "reject reused or retired sequences even after receipt eviction". But the only persisted fence is `device_fence.high` (L325), and receipts are evicted by `terminal_ms` (L339), not by sequence number.
- **Consequence:**
  - If `high` is the highest accepted number, M1 looks like a retired key. Core rejects it or reports `delivery_unknown`, although M1 was never received. A legitimate send fails in ordinary multi-conversation use.
  - If `high` is the highest evicted number, time-ordered eviction leaves gaps, so "retired" still cannot be decided.
  - In both cases CPUI cannot tell "never seen" apart from "evicted".
- **Code facts:**
  - `core/server.rs:647` spawns every request into a JoinSet.
  - `docs/API.md:24`: "requests can complete out of order".
  - Every local client shares the device key `local` (`core/server/auth.rs:149–154`).
- **Fix (preferred, and a simplification):** keep logical receipts for as long as the operation history, which L376 already retains. Then drop epochs, sequences, `device_fence` and ordered allocation in the CPUI outbox: a key either has a receipt or is new.
- **If a bound is required:**
  - Define a retirement watermark W. Evict terminal receipts only in ascending sequence order, and never past an unsettled operation.
  - Accept any number at or above W that has no receipt. Answer a number below W without a receipt as expired.
  - Advance the fence only on accepted submissions.
  - Replace the 65,536-key "reject until renewal" cliff for legacy fences with retention tied to device revocation, and define renewal for `local`.

**D2-03 · major · First-bind migration can bring back a cancelled or edited queued message** (first-bind rules L248–250; V4 at L157)

- **Initial state:** unbound thread A is running, and its native queue holds Q1.
- **Trigger:** the first takeover starts first bind. Rule 2 snapshots the queue under `operations` and then releases the locks. Before commit, a client calls `threads.cancelQueued` or `threads.editQueued` for Q1.
- **Violated:** cancel semantics, "send exactly what the user submits", and never sending twice.
- **Consequence:** Q1 leaves the native queue, but the commit imports the stale snapshot into the actor FIFO, which later sends Q1. With editQueued, the client has already put Q1 back into its draft (`cpui/chat.rs:2890`), so resending it duplicates the message.
- **Code facts:**
  - `cancel_queued` takes only the state lock, not `operations` (`core/sessions.rs:1555–1564`).
  - Both RPCs call it directly (`core/server/rpc.rs:436–449`).
  - Rule 3 gates only `send_queued`, `drain_queue`, the inline drain and manual steer.
- **Fix:**
  - Put every queue mutation under the permit gate: cancel, edit and steerQueued.
  - At commit, compare the live queue IDs with the snapshot under `operations`, and abort and retry on a mismatch.
  - Add this race to V4.

**D2-04 · major · Queued content and holds have no defined path to CPUI or legacy clients** (busy UI L25, `Op` L181, `cancel` L202, semantics L210, rule 3 L250, matrix L285)

- **Initial state:** a managed conversation with B running. CPUI queues M, and a paired browser queues P.
- **Trigger:** the user wants to see or edit queued input, or a stop parks entries as Returned holds.
- **Violated:**
  - L25 promises "edit queued input".
  - L210 says only the submitting device can retrieve its queued content, and that holds are shown to that device as editable queue entries.
  - L36 requires preserving native `thread.event` sequence semantics.
- **Consequences:**
  1. **CPUI:** `Op` carries no content, and only `cancel(returnToDraft)` returns content. CPUI therefore can't draw the queued rows it draws today, which show content with Edit, Cancel and Steer buttons (`cpui/chat.rs:2860–2893`).
  2. **Paired browsers:**
     - Bound sends never enter `Thread.queue` (L250), and only holds are shown back to devices (L210).
     - A browser's own accepted queued message therefore disappears from its queue panel.
     - The matrix lets a device edit or cancel "its own unsent slot by ID" (L285), but a browser only learns IDs from `queue` events and snapshots.
  3. **Event model:** the legacy `queue` event is broadcast per thread to every subscriber with a sequence number. `QueuedMessage` has no device field (`proto/lib.rs:732–738`), and the open snapshot carries a `queue` field (`proto/rpc.rs:375`). Filtering it per device either leaks content against L210, or, if the event is skipped for some connections, creates a sequence gap. Browsers reopen the thread on every gap (`web/state/store.ts:480–481`).
  4. **Legacy responses:** the design doesn't define the response to a legacy send that is accepted and then held for budget, quota or policy. `threads.send` returns `Empty` and cannot carry an `Op` (L295).
- **Fix:**
  - Simplest, keeping 1.0 visibility: mirror the whole actor FIFO, holds included, into the native queue view with stable slot IDs, and broadcast it as 1.0 does. Otherwise, specify per-connection rewriting of `queue` events and snapshots under the same sequence number.
  - Give CPUI a DTO that carries content or a bounded preview, for example a `conversations.queued` method restricted to the submitting device.
  - Refuse legacy sends that would be held, using `busy` with the specific reason.

**D2-05 · major · Store initialization and loss can lock managed writes out permanently, with no in-app recovery** (storage L42, schema intro L299; DDL L305–307)

- **Triggers:**
  - A crash after the marker is written but before the exclusive migration commits.
  - Later loss of `conversations.db` (disk error, a cleanup tool or antivirus) when no verified backup exists.
- **Violated rule (L42):** "A missing partner … blocks affected writes, globally if membership is unknown … explicit recovery from a verified backup, never silently initialize".
- **Consequence:** a marker without a committed database is treated as data loss. Managed writes stay blocked indefinitely. The only remedies are a backup the design never takes (outside migrations) or deleting files by hand.
- **Fix:**
  - Make initialization two-phase: write the marker as `initializing`, commit the database, then mark it `committed` atomically. An `initializing` marker with a missing or empty v0 database may initialize again.
  - Add an explicit, confirmed "Reset managed conversations" action. It should tombstone the logical layer, invalidate old keys, mark pending CPUI outbox entries as unknown and initialize again.
  - Either take periodic verified backups or stop treating restore-from-backup as the only recovery path.

**D2-06 · major · The phase model and transition table are incomplete and inconsistent** (phase table L61–71, L73, L75, L77; transitions L258–275; D1-10)

- **Defect:**
  - The two tables use different names: "Accepted into queue" / "Queued", "Needs review or paused" / "Held", "Rejected before acceptance" / "Rejected", "Delivery unknown" / "Unknown".
  - "Possible" and "Settled" appear only in the transition table.
  - Missing transitions:
    - Dispatching → review when preflight finds a mismatch (L67).
    - Queued or Waiting → Held when a predecessor fails or is cancelled (L73).
    - Queued or Waiting → Held on quota or budget before Preparing.
    - A durable before-image when preflight changes options on another binding. L65 defers that work until after the Preparing → Dispatching commit (L267).
    - Possible → reconciliation of a late proof, and its terminal compaction (L75).
    - The terminal phase of an operation that a replacement supersedes (L275).
    - Rejected → returned to the draft.
  - Restart rules conflict: L77 says all unsubmitted work needs explicit continuation, while L275 says only Preparing and Held do, and is silent on Queued and Waiting.
- **Consequence:** implementers would have to invent phases and guards. At-most-once delivery and rollback can't be checked against the table, which was the point of D1-10.
- **Fix:** define one canonical phase enum with its wire strings, a complete guarded table that includes the rows above, and the restart behavior of every phase. See simplification 2.

**D2-07 · major · The schema and contracts lag behind the prose** (records L47, L50, L53; privacy L116; Appendix A L171–236; DDL; D1-10)

- **Missing storage:**
  - Context extracts (L50, L97). L376 says to rebuild them but names no table or file.
  - Grants, audit rows and revocation state (L53, L116).
  - The set of source accounts behind derived material (L116).
  - Configuration history (L47: "Model changes append configuration history").
- **Missing methods:**
  - Subscribing to membership changes (L33: "Subscribe to membership changes before lookup"; L210).
  - Revoking a grant.
  - Listing model-scope policies.
  - Retrieving queued content (D2-04).
- **Wrong ownership:** `Observation.binding` and `lineage`, `Prepared.generation` and `NativeProof.generation` (L221–233) are Core concepts that adapters cannot know. Core should stamp them as events arrive from the session sink.
- **Ambiguities:**
  - `Cursor` is called opaque (L171, L240) but defined as a structured record (L182).
  - `Usage.provisional`, `Usage.reserved` and `Row.marker` have no type.
  - `conversations.open` doesn't say which native `thread.event` streams it subscribes, or how it reports each member's sequence number, although streamed items stay native (L48).
  - `lineage` and `epoch` are used inconsistently across the `binding`, `meter_cursor`, `segment`, `checkpoint` and `coverage` tables.
- **Fix:** add the tables, fields and methods; take Core-owned identifiers out of the adapter types; define subscription semantics.

### Minor

- **D2-08 · Persisted segment bounds must not be Core ordinals** (L48, L240; DDL L323)
  - *Code facts:* an ordinal is the in-memory list index plus one (`core/sessions.rs:2876–2880`). `materialize_history` rebuilds that list (`:1018–1044`), and paged reads come from a separate projection (`:984–1016`). Ordinals therefore shift across restarts, mode changes and reloads.
  - *Fix:* store native item or turn keys as bounds and resolve them to ordinals for each snapshot.
- **D2-09 · An explicit steer on a managed thread fails with `busy` where 1.0 falls back to queuing** (L250)
  - *Code facts:* 1.0 queues a send that cannot steer (`core/sessions.rs:1440–1458`). Both clients default to queuing and steer only when the user has chosen it (`web/state/prefs.ts:434`, `web/components/chat/Composer.tsx:450–451`, `cpui/chat.rs:1250–1256`).
  - *Effect:* those users get errors whenever the FIFO is not empty. The API.md proposal doesn't mention this.
  - *Fix:* fall back to queuing with a notice, or document the change.
- **D2-10 · A legacy interrupt cannot name a generation** (L286). `threads.interrupt` takes only `ThreadIdParams` (`core/server/rpc.rs:459–463`). Define it as targeting the generation running when Core receives it.
- **D2-11 · The logical event stream is underspecified** (L36, L207, L210, L163)
  - `conversations.changed` mixes the global `membershipSeq` with the per-conversation `seq`. A client watching membership for a closed conversation will see per-conversation gaps and reopen needlessly.
  - `ServerEvent` derives `TS` with `#[ts(export)]` (`proto/rpc.rs:70–74`). A new variant would change the generated browser binding unless it is marked `#[ts(skip)]`, which contradicts L163.
- **D2-12 · The unread claim is inaccurate** (L34)
  - *Code facts:* Core overlays have no unread field (`core/home.rs:77–95`). Unread is the per-device `prefs.unreadCompleted` maintained by CPUI (`cpui/catalogue.rs:91–192`), and there are no native acknowledgements.
  - *Fix:* seed unread from the desktop's prefs and drop "project native acknowledgements".
- **D2-13 · An unused candidate session appears as its own row** (L33, L69, L81)
  - *Code fact:* Core-created sessions get `created_here` and are broadcast through `threads.upserted` (`core/sessions.rs:555–589`). An empty B left behind by a rejection or cancellation would surface in every client.
  - *Fix:* keep unused candidates as hidden, tombstone-like members, and document this for paired clients.
- **D2-14 · Preview and submit details**
  - A preview requested before submitting (A idle) sends only `draftDigest` (L198), but sizing needs the input and attachment sizes (L112).
  - `Preview` lacks account labels, lineage, coverage kinds and uncertainty (compare L103 with L186).
  - Returned content needs block roles. Otherwise CPUI's `restore_draft` merges the handoff text into the draft (`cpui/application.rs:2556–2573`).
  - Checking `expectedRevision` on plain submits causes spurious `busy` after another operation is confirmed. Check it only when the route changes explicitly.
- **D2-15 · Contradictory payload placement:** L53 stores image bytes inside the operation transaction, while L143 says to store references to large payloads.
  - *Fix:* write content-addressed files and sync them before the transaction, and keep only hashes in the operation.
- **D2-16 · Catalog age has no source** (L22, L175). The cached `AgentOptionsResult` has no timestamp (`core/service.rs:1424–1435, 1495–1496`) and is exported to TypeScript. Store the age separately so browser bindings stay unchanged.
- **D2-17 · Terminology and lock rules**
  - The "registry gate" in rules 1 and 5 collides with the agent `Registry`. Today `user_agent_call_on` takes that registry's read guard while `operations` is held (`core/service.rs:1284`; `core/registry.rs:239–265`).
  - *Fix:* rename the gate. State that a managed submit takes `Registry::enter` outside `operations`. Require attach and idle release to honor the per-binding in-flight flag.
- **D2-18 · No surface for deferred review** (L24, L103, L106)
  - "Show both in the composer" conflicts with reviewing an operation that is already queued while the composer holds a newer draft.
  - *Fix:* define a separate review surface and a notification, so an unattended "wait, then switch" doesn't stall silently.
- **D2-19 · Pre-existing gap: `threads.steerQueued` is undocumented.** The method exists (`core/server/rpc.rs:450–458`) and the matrix uses it (L284), but API.md's method catalogue omits it.

## 5. Over-engineering and simplification opportunities still open

1. **Keep receipts as long as operation history** and remove device epochs, sequences, `device_fence` and the 65,536-key legacy cap. Operations are already kept permanently (L376). This removes the D2-02 defect and the renewal cliff.
2. **Keep Waiting and Preparing in memory.** Persist only Queued, Held, Dispatching, Unknown and terminal phases, and add a single-transaction fast path for idle submits that need no review.
   - Today the transitions listed at L262–267 force about three or four fully synced commits before the native write, plus more afterwards.
   - This is the main managed-send latency cost, and it also simplifies restart rules (D2-06).
3. **Keep 1.0 queue visibility,** where every subscriber sees queued entries, instead of per-device projection (D2-04).
4. **Drop the 32-account lineage cap.** The set is already bounded by the configured accounts.
5. **Merge `layout_revision` into the conversation revision,** and use one name for lineage and epoch.
6. **Reduce `conversations.capabilities`** to the store-health flag and any key data. CPUI and Core ship in one executable, so revision negotiation buys nothing for the only caller.
7. **Close a gap in per-model budgets:** while any model policy is active, enroll new CPUI-started threads automatically and show what share of usage is covered (D1-14).

## 6. What the revision gets right

- The barrier is `has_work()` without descendants, and A stays attached so its descendants remain protected.
- The actor alone owns pending order. Both drain paths are gated, stop no longer destroys work, and returned entries lose their positive receipts.
- The single reviewed submission (option A) keeps the user's blocks unchanged and removes the autonomous first turn.
- Destinations are created only at approved preflight. Before-images come first, and the native overlay stays authoritative through `save_option`.
- The meter rules are concrete: Codex uses differences in `total` and treats a synthetic fill as a reset, Claude's raw dimensions are captured before folding, and ACP occupancy is kept separate from spend. Reservations account for context re-reads, and the design states plainly that limits are soft.
- Extraction is structural and testable, with bounded seeding for old threads.
- The protocol change is additive: version 1 is kept, methods are desktop-only, and the write matrix gives scoped `busy` reasons.
- The tracked doc edits match the code. `threads.interrupt` clears the queue (`core/sessions.rs:1605`), receipts are recorded at enqueue (`:2977`), `queue` events replace the whole list, and the Claude adapter filters file blocks (`claude/session.rs:1427`). Proposed behavior is labeled as proposed.

## 7. What I could not check, and why

- **Installed agent behavior.** Launching agents was not allowed, so I could not check:
  - whether Codex `turn/start` can pin a model (current code sends the model on `thread/start` and changes it with `thread/settings/update`, `codex/catalog.rs:303–325`);
  - the semantics of Codex `fill_to_context_window` and `cacheWriteInputTokens`;
  - whether Claude keeps Arco's user UUID in its JSONL transcript, and how it scopes `modelUsage`;
  - how each runtime handles several text blocks or a slash command in a second block;
  - ACP prompt-result usage and error semantics on a real agent.
- **Upstream Codex protocol at tag rust-v0.63.0.** I did not fetch it again, because the instructions forbade remote contact. The D1 record says the coordinator verified it.
- **Runtime behavior.** No builds, tests or benchmarks were run. Performance remarks are static reasoning.
- **CPUI internals.** I traced `cpui/timeline.rs` and `cpui/history_load.rs` only partly.
- **Main checkout.** Its uncommitted work was excluded by instruction.
- **Effective effort of this review.** See section 1.
