I've finished reading the design, both response files, the earlier reports, the three tracked-doc edits and the code they cite. The review follows.

# D3 design review of `docs/conversation-takeover.md` (Revision D2)

**Path shorthand:** `core/` = `crates/arco-core/src/`, `proto/` = `crates/arco-proto/src/`, `api/` = `crates/arco-agent-api/src/`, `acp/`, `codex/`, `claude/` = `crates/arco-agent-{acp,codex,claude}/src/`, `cpui/` = `apps/windows-cpui/src/`, `web/` = `apps/web/src/`. `L<n>` means line n of the design at the verified hash.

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
- **Model is Claude Opus 5.5:** confirmed only by the exact ID `claude-opus-5-5` in my system prompt. `claude --version` reports the CLI version, not the model. I cannot see API request metadata.
- **Effort is max:** `CLAUDE_EFFORT=max` is the effort configured for this process. I cannot see the effort the server applied. Record it as "configured max, applied effort unverified".
- **Design file:** `sha256sum` gives `e41a158cd6f1fc6271f3fc77a5e182a7e766fb0a77ad8195829af842077ca6f0`. The file has 482 lines and is labeled "Revision D2". It matches the expected hash.
- **Baseline:** HEAD is `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. `git status --short` shows three modified tracked docs, the untracked design and the untracked evidence folder.
- **What I did:**
  - I only read, using Read, Grep, grep/sed/awk, `git diff`/`status`/`rev-parse`, `sha256sum` and `wc`.
  - `git diff --check` on the three tracked docs is clean. Every relative link in the design and the new SECURITY.md link resolves.
  - I created and edited nothing. I ran no builds or agents, used no network, spawned no subagents and contacted no remote machines.
  - Codegraph has no index for this worktree, so I didn't use it.

## 2. Verdict

**REVISE.**

- There is no blocking finding.
- Every earlier blocking and major finding (D1-01 to D1-14, D2-01 to D2-07) is resolved.
- D2-08 and D2-10 are only partly resolved.
- The revision adds **1 major** finding (D3-01) and **9 minor** ones (D3-02 to D3-10; D3-10 is pre-existing).
- The remaining work is narrow:
  - Define one stable position scheme for coverage, checkpoints and handoff sections that also works for ACP.
  - Tighten a few contracts.

## 3. Recheck table

| ID | Status | Evidence | Still missing |
|---|---|---|---|
| D2-01 | Resolved | <ul><li>Single managed write with retries off, including -32000 (L90, L92).</li><li>Provisional segment staged in the dispatch transaction.</li><li>Callbacks observed in transport order; first-update flag persisted promptly.</li><li>Any successful result, including `cancelled` or `refusal`, proves receipt and settles in one transaction (L94).</li><li>An error counts as rejection only if no update or permission arrived and the refusal is definite (L95, L268); V3 at L164, V5 at L166.</li><li>Code: the adapter resubmits after -32000 (`acp/session.rs:249-266`) and finishes the turn on the reply (`:545-602`).</li><li>One drain loop delivers updates and replies in wire order (`acp/wire.rs:321-378`), so ordered observation is implementable.</li></ul> | Which ACP error codes count as a "definite refusal" (D3-02) |
| D2-02 | Resolved | <ul><li>Receipts are kept as long as operation history (L286).</li><li>Random `clientMessageId` plus store ID, unique per device; receipt and operation committed together (DDL L405-410).</li><li>A separate legacy table keyed by thread matches the documented legacy scope (`docs/API.md:26`: "for `threads.send`, to the thread").</li></ul> | — (refinement in §5) |
| D2-03 | Resolved | <ul><li>L280 requires a permit for cancelQueued, editQueued, steerQueued, every interrupt and clear path, enqueue and both drains.</li><li>L281 drains outstanding permits, takes the snapshot, compares it again at commit, and holds the exclusive permit through the commit.</li><li>The commit-time compare is still needed: a runtime close flips `queue_held` without any permit (`core/sessions.rs:1216`).</li><li>Code fact behind the fix: `cancel_queued` takes only the state lock (`core/sessions.rs:1555-1564`).</li></ul> | History rewrites are not gated (D3-06) |
| D2-04 | Resolved | <ul><li>Every subscriber gets the same native queue view, holds included (L290).</li><li>A legacy send that would be held returns `busy` before Core takes it. A later hold stays visible with a notice (L292).</li><li>Desktop-only `conversations.queued` returns blocks tagged by role (L191, L218, L238).</li><li>Fits `QueuedMessage {id, content}` (`proto/lib.rs:735-738`) and the open snapshot's `queue` (`proto/rpc.rs:375`). Browsers replace the whole list on each queue event (`web/state/store.ts:468-469`).</li></ul> | Ownership, the busy reason for held entries, entries carrying a handoff, steering only the head (D3-04) |
| D2-05 | Resolved | <ul><li>Marker goes `initializing` → `committed`; creating an empty store may be retried (L46-48).</li><li>Damaged states block writes (L49).</li><li>Verified backups (L50).</li><li>Restore and Reset go through a journal and an explicit confirmation (L51-52), with RPCs at L210-211.</li></ul> | Cost of backups and re-pairing (§5) |
| D2-06 | Resolved | <ul><li>One closed phase enum with wire and database tokens (L296-300; CHECK at L395).</li><li>Guarded transition table (L304-323) and a restart action for each phase (L329-339).</li><li>Rows that D2-06 found missing are now present: L308, L309, L311, L315, L320, L322.</li></ul> | Three residual ambiguities (D3-09) |
| D2-07 | Resolved for the listed gaps | <ul><li>Separate extract database (L472-480).</li><li>Grant, audit, source and configuration tables (L412-432).</li><li>New methods for membership subscription, revocation, policy listing and queued content (L212-221).</li><li>Core stamps the identifiers that adapters can't know (L268). The cursor is opaque (L198).</li><li>`open` reports a sequence baseline for each native stream (L216, L240).</li></ul> | What the integer positions in coverage, checkpoint and section mean (D3-01); smaller schema gaps (D3-08) |
| D2-08 | **Partly** | <ul><li>Segments store native keys (L387-391). Ordinals are resolved per snapshot (L272), and L470 says "never snapshot ordinals".</li><li>Code facts: an ordinal is the list index plus one (`core/sessions.rs:2876-2880`), and history rebuilds re-create that list (`:1018-1044`).</li></ul> | ACP, Devin and Antigravity have no stable item keys. Coverage still stores undefined integers (D3-01) |
| D2-09 | Resolved | L282 and matrix row L350: an explicit steer that can't be delivered is queued in order with a notice. This matches the 1.0 fallback (`core/sessions.rs:1440-1458`). | — |
| D2-10 | **Partly** | L345 and L353: capture "the running generation" when the RPC arrives and compare it again at the gate. | The only generation defined is the runtime one, which consecutive turns share (D3-03) |
| D2-11 | Resolved | Desktop-only event types outside the exported `ServerEvent`, each with its own sequence counter (L36, L232-233, L240). `ServerEvent` stays as exported (`proto/rpc.rs:70-74`). | — |
| D2-12 | Resolved | <ul><li>L34 reads unread state from the desktop's own preferences and no longer claims native acknowledgements.</li><li>Matches `cpui/catalogue.rs:95-189` and preferences stored per device (`core/server/rpc.rs:705-709`).</li><li>Core's eviction guard reads every device's flags (`core/service.rs:782-796`).</li></ul> | — |
| D2-13 | Resolved | L33 hides new candidate sessions until proof, including from paired clients, and keeps failed ones hidden. Candidate role at L184, column at L383. | Broadcasts from the session layer and doc wording (D3-05) |
| D2-14 | Resolved | `DraftSize` (L189); `Source` with account labels and coverage (L192); preview uncertainty (L202); approval accounts (L203); returned content keeps block roles and never goes through `restore_draft` (L238); revision checked only on submits that change the route (L236). | — |
| D2-15 | Resolved | L63: image and large-text files are named by content hash, synced and published before the operation transaction; the store keeps only hashes (L433-436); garbage collection checks references, backup manifests and staging pins. | — |
| D2-16 | Resolved | `catalog_stamp` (L411) holds a private digest and refresh time. The exported `AgentOptionsResult` stays unchanged (`core/home.rs:46`). | — |
| D2-17 | Resolved | <ul><li>Renamed "membership gate".</li><li>`Registry::enter` is taken outside `operations` (L284), and attach, detach, restart and idle release respect the in-flight flag.</li><li>`Registry::enter` exists (`core/registry.rs:239-265`), and today's auth helper takes it (`core/service.rs:1277-1306`).</li></ul> | — |
| D2-18 | Resolved | L111: a separate review panel bound to the queued slot, one privacy-safe notification and a persistent badge. It never replaces a newer draft. | — |
| D2-19 | Resolved | New API.md rows for cancelQueued and steerQueued, plus interrupt and `queue` semantics, match `core/server/rpc.rs:436-458` and `core/sessions.rs:1555-1612`. | steerQueued failure behavior is missing (pre-existing, D3-10); steering only the head is undocumented (D3-04) |
| S1 | Resolved | L286 | — |
| S2 | Resolved | L71, L302, L308, L325 | — |
| S3 | Resolved | L290 | — |
| S4 | Resolved | L124 (no fixed account limit) | Prose and schema disagree on "by reference" (D3-08) |
| S5 | Resolved | L470: one binding epoch for continuity. A separate `counter_reset` is justified because provider counters can reset without a history rewrite. | — |
| S6 | Resolved | L209 returns store health only | — |
| S7 | Resolved | L139 | — |
| D1-01 | Resolved | The actor owns the only queue, every native mutation needs a permit, stop parks entries as Returned holds, and steering is gated (L280-283, L290, L292, L349-352). | Minor queue-control gaps (D3-04) |
| D1-10 | Resolved for what it listed | DTOs, events, error mapping (L362), schema, phases, adapter traits, actor bounds, module layout, paging and first-bind receipts are all present. | New gaps D3-01 and D3-08 |
| D1-12 | Resolved, minor gaps | Write matrix with scoped `busy` reasons (L343-362), early `busy` for known holds (L292), steer fallback. | Protection of the next turn from interrupts (D3-03); `busy` reason for held entries (D3-04) |
| D1-18 | Resolved, trade-off justified | Receipts grow at the same rate as operation rows (L286), and the eviction race is gone. | — |
| D1-19 | Resolved | The marker is a sibling file with a store ID and two states (L46-49), and Reset exists (L51). | — |
| D1-24 | Resolved | See D2-01. | D3-02 |

**Regression check:** no regressions in D1-02 (L73), D1-04 (L22), D1-05 (L97), D1-06 (L134), D1-07 (L143), D1-08 (L105), D1-09 (L114-116), D1-11 (L284), D1-13 (L78), D1-16 (L34), D1-21 (L74), D1-23 (L128, L136), D1-25 (L124) or D1-28 (L111).

## 4. New findings

### Major

**D3-01 · major · Coverage, checkpoint and handoff positions have no defined meaning, and ACP has no stable native keys**

Design: L60, L105-L109, `Source` L192, `Section` L201, L272, `checkpoint` L437-439, `coverage` L440-444, L470, `extract` L475-479.

- **Initial state:** the L109 example with B as an ACP agent. A knows turns 1–3. B received a summary of 1–2 and a quote of 3, then produced turns 4–5.
- **Trigger:** Arco restarts, B's history is rebuilt, or the disposable extract database is rebuilt. The user then returns to A, and later to B.
- **Violated:**
  - Requirement 2: "per native session maintain a sync cursor" and "avoid repeated injection across multiple handoffs".
  - The design's own rule at L470: never store snapshot ordinals.
- **Consequence:**
  - `coverage.lo/hi`, `checkpoint.transferred_through`, `Section.first/last` and `extract.seq` are integers, and the design never says what they count.
  - The code has only two integer positions:
    - snapshot ordinals, which change on every history rebuild;
    - the extract database's own sequence, which changes when that disposable database is rebuilt.
  - Either choice shifts after a restart or rebuild. The subtraction at L107 then offers content A already received again, or treats content it never received as covered.
  - For ACP, a native key captured during a live turn never matches after a restart. The L272 fallback ("show a gap until resolved") then becomes permanent at every boundary inside an ACP member's history, and coverage keyed by those IDs never matches.
- **Confirmed code facts:**
  - An ordinal is the list index plus one (`core/sessions.rs:2876-2880`), and rebuilds re-create the list (`:1018-1044`).
  - ACP item IDs have the form `acp:{instance}:{kind}:{counter}` (`acp/session.rs:1296-1299`). `instance` is a per-process counter for live sessions and 0 for history replay (`:184-188`).
  - `Transcript` IDs match live IDs only "when the native protocol allows it", and `store_ids` marks transcripts whose stored IDs differ from live ones (`api/lib.rs:332-340`). It is set to true for Devin (`acp/devin_history.rs:138`) and Antigravity (`crates/arco-store-antigravity/src/lib.rs:604`).
- **Inference:** an implementer will pick ordinals or the extract sequence, which produces the consequences above.
- **Fix:**
  - Define one durable position: (binding, epoch, turn number). The turn number counts native user turns within the epoch, in history order.
  - Record it in `conversations.db` at settlement, together with the native key when one exists and a digest of the user message.
  - Use it for `coverage.lo/hi`, `transferred_through`, `Section.first/last` and the extract keys, so a rebuild reproduces the same keys.
  - Use it as the segment-boundary fallback when there is no stable native key. Check the digest; a mismatch counts as a rewrite and starts a new epoch.
  - State that ACP, Devin and Antigravity bindings use this fallback.
  - Add V1 and V6 cases: a restart between two returns to ACP, an extract database rebuild, and a history rebuild. Assert no repeated or missing spans.

### Minor

**D3-02 · minor · Which ACP errors count as rejection is not listed** (L94-95, L268, V3 at L164)

- **Initial state:** a managed handoff to ACP B. The prompt has been written.
- **Trigger:** B replies with a JSON-RPC error before any `session/update`:
  - -32800, request cancelled (for example, the user stopped immediately);
  - -32000, sign-in required;
  - -32602, invalid parameters (for example, an unsupported image);
  - -32603, internal error.
- **Code fact:** the adapter turns -32800 into a cancelled turn end and every other error into an error turn end (`acp/session.rs:561-571`). L94 covers only successful results.
- **Consequence:** L95 asks for "a definite refusal before execution" without saying which codes qualify.
  - If -32603 is treated as a rejection, the user can resend a prompt the agent already stored, which duplicates it in the native history.
  - If -32000 or -32602 is treated as unknown, a takeover with an expired sign-in ends in an unknown hold. Its default "Continue without resending" leaves the message unsent until the user notices.
- **Fix:** put a table in the ACP adapter contract and in V3:
  - -32700, -32600, -32601, -32602, and -32000 with continuous observation and no update → **rejected**: offer the draft back, never resend automatically.
  - -32800 → receipt if any update was observed; otherwise **unknown**, with the reason "cancelled before confirmation".
  - -32603 and every other code → **unknown**, unless execution is proven independently.

**D3-03 · minor · A legacy interrupt can still stop the next turn** (L345, L353, L470; API.md diff: "It cannot stop a successor.")

- **Initial state:** managed thread A. Turn T1 is running and T2 is queued on the same route.
- **Trigger:** a paired client sends `threads.interrupt` just as T1 ends. The actor starts T2 on the same runtime before the interrupt reaches the gate.
- **Confirmed code facts:**
  - The only "generation" in the code is the runtime generation. It changes only on attach, on session close and on release (`core/sessions.rs:1395, 1215, 2024`). The design uses it the same way at L470 ("only a callback fence") and L76.
  - `threads.interrupt` carries only a thread ID (`core/server/rpc.rs:459-463`).
- **Consequence:** the comparison at the gate passes and T2 is interrupted. This breaks L345's "never interrupt a successor" and the API.md claim.
- **Fix:** capture an identity for each dispatch when the RPC arrives, either the running attempt ID or a per-thread turn counter that every dispatch increments (including the agent's own autonomous turns). Compare that at the gate. Otherwise, drop the API.md claim.

**D3-04 · minor · Paired-client queue controls on managed threads are ambiguous and can leave paired users stuck** (L283, L290, L292, L331, L345, L349-352, L362; API.md and SECURITY.md diffs)

- **(a) Ownership.** "Own unsent slot" (L352) doesn't say whether "own" means the submitting device or the member thread.
  - `QueuedMessage` has no owner field (`proto/lib.rs:735-738`), so browsers show Edit and Cancel on every entry.
  - Under a device rule those buttons fail without explanation.
  - Under a thread rule a browser can cancel the desktop's entries.
- **(b) Entries carrying a handoff.** L290 mirrors every accepted entry addressed to a native thread, and keeps private only "multi-role operations requiring review".
  - After approval, a takeover entry still carries a handoff block.
  - If it is mirrored, the browser's Edit copies `entry.content` into its own draft (`web/state/store.ts:1413-1431`). That puts the handoff into a paired composer, which L290 forbids.
- **(c) Held entries.** L345 counts "held order" as pending, so every paired send returns `busy` with "Conversation change pending" (L349, L362).
  - This happens after a plain stop (L283) and after any restart with queued work (L331).
  - L292 says a dependency hold should return its own specific reason; the two rules conflict.
  - Release is desktop-only. If another device submitted the held entries, the paired user can neither send nor clear them, and the message describes a change that isn't happening.
- **(d) Steering.** Managed steerQueued accepts only the queue head (L351). The API.md text ("keeps the separate method semantics above") doesn't mention this restriction.
- **Fix:**
  - Define ownership. Recommendation: any authorized device may cancel; only the desktop may edit entries with several roles.
  - Never mirror entries that carry a handoff. Show a scoped native notice instead.
  - Use a separate `busy` reason, "Held messages are waiting", and let a paired device discard its own holds.
  - Document head-only steering in API.md.

**D3-05 · minor · Hiding new candidate sessions misses two broadcast paths, and the docs understate it** (L33; API.md diff)

- **Confirmed code facts:**
  - A confirmed turn end publishes `ThreadCompleted` to every connection (`core/sessions.rs:1139-1145`).
  - Every summary change publishes `ThreadsUpserted` to every connection and requests indexing (`core/sessions.rs:3095-3108`, `core/service.rs:1755-1762`).
- **Consequence:**
  - A candidate whose acceptance becomes unknown or rejected after its turn started (for example, a lost ACP proof, L95) can broadcast its title and preview to paired clients, and can reach the search index. That produces the stray row L33 was meant to prevent.
  - API.md says only "Unused candidate sessions stay hidden". L33 actually hides every candidate until proof, including an ACP candidate for its whole turn. During that time paired users can't see or answer B's approvals.
- **Fix:**
  - Name the places that must filter candidates: `publish_thread_change`, `ThreadCompleted`, index writes, `threads.active`, `threads.lookup` and search. Test them in V1 and V3.
  - Reword API.md and SECURITY.md to: "candidates stay hidden until confirmed; their approvals can be answered only on the desktop".

**D3-06 · minor · First bind doesn't block history rollback** (L280-281, L65)

- **Initial state:** thread A is unbound and idle. The desktop submits a takeover, so first bind starts.
- **Trigger:** between the snapshot and the commit, a paired client runs `threads.rollback` on A.
- **Code facts:**
  - Rollback is not in L280's permit list.
  - Rollback is reachable at `core/server/rpc.rs:391-395`, and `editable_history` only checks `has_work` (`core/sessions.rs:2451-2457`).
- **Consequence:**
  - The commit-time check compares only queue IDs, digests, held state and a mutation counter. The binding is created at epoch 0 over a history that was just rewritten.
  - This breaks L65 ("a rewrite increments the binding epoch").
  - Inference: the lazy prefix, checkpoint and any derived coverage describe turns A no longer has, so the next handoff leaves out context A lost.
- **Fix:** either add rollback and rewindFiles (and setOption, which feeds the options snapshot) to the permit list, or add a native history-revision counter to the commit-time check.

**D3-07 · minor · A steer reserves the context budget a second time** (L143, L145, L282; side questions at L355)

- **Initial state:** a managed turn is running with 150k tokens in context and K = 3, so its reservation R1 is at least 450k.
- **Trigger:** the user steers an extra message into that turn.
- **Consequence:**
  - L282 charges the steer as its own attempt. L143 applies R = ceil((C+U+H+M)×K)+O to "each managed dispatch", so the steer's R2 is also at least 450k.
  - L145 adds both, giving about 900k of exposure for one turn. A budget pause can fire at roughly half the real spend.
- **Fix:** define R per kind of dispatch:
  - turn: as at L143;
  - steer: ceil((U+M)×K)+O_steer, attached to the owning turn's attempt;
  - side question: K = 1 against its own context size.

**D3-08 · minor · Remaining schema and contract gaps**

- (a) L124 says to store the deduplicated account set "by reference". The schema instead adds one `source_account` row per operation (L420-423), and L470 attaches inherited sources "to every resulting operation". After a single cross-account transfer, that means a row for every later operation and account. Prose and schema disagree.
- (b) The recovery journal (L51) has no location and no atomic write procedure. It can't live inside `conversations.db`, which the procedure replaces.
- (c) K needs per-turn request counts for the last 32 turns by binding and model. `contribution` has no request-count field and no index on (binding, model, time) (L449-455).
- (d) `contribution.turn` is NOT NULL, but an unknown or possible attempt may have no native turn ID. State that the attempt ID is used.
- (e) `QueueEntry.canSteer` (L191) has no desktop method. Say whether the desktop calls `threads.steerQueued` with the slot ID.
- (f) L46 counts "pending desktop outboxes". The desktop already stores 1.0 send-recovery records without a store ID (`cpui/drafts.rs:1153-1219`). Count only entries that carry a store ID, so a first 1.1 launch initializes instead of entering recovery.
- (g) Appendix A's desktop file list (L175) leaves out `catalogue.rs` and `notices.rs` (unread), `chat.rs` (queued rows and model chips) and `sidebar_model.rs`.

**D3-09 · minor · Three ambiguities remain in the phase table**

- (a) "Send again (may duplicate)" (L78, L341) needs a row: unknown → possible, plus a new queued or held operation, after an explicit duplicate-risk confirmation. Today `release(decision: replace)` is defined only for queued and held operations (L311).
- (b) After an operation becomes "possible", L78 and L319 require an explicit route choice for later operations. That reason is not among the hold reasons in L309, so it is unclear whether those operations become held or stay queued but blocked.
- (c) `setOption` on the active route ("Serialize and verify", L354) doesn't say whether it waits behind queued entries or applies at once. Applying it at once holds every queued entry under L309's "changed live settings" rule. Pick one.

**D3-10 · minor · pre-existing · A failed `steerQueued` can send the message twice in 1.0, and the new API row omits this**

- **Confirmed code facts:**
  - `steer_queued` removes the entry only on success (`core/sessions.rs:1594-1597`).
  - On any error, including `DeliveryUnknown`, the guard only clears `steering_queue` (`:106-112`). The entry stays sendable and is sent again when the turn ends (`:1110-1113`, `:1514-1517`).
  - `drain_queue` itself drops an entry whose delivery is unknown (`:1548-1551`), so the steer path is inconsistent with it.
- **Inference:** a steer whose delivery is unknown (for example, a Codex `turn/steer` timeout) is sent again after the turn. This affects unbound threads; the managed path avoids it through the `unknown` phase.
- **Fix:** document the failure behavior in the API.md row. Separately, and outside this design, drop or hold the entry after `delivery_unknown`.

**Implementability:** the appendices are concrete enough apart from D3-01 and D3-08. Every code claim I checked is accurate:
- L13-L16;
- the Codex TurnEnd behavior (`codex/session.rs:435-437`);
- the paging call shape (`cpui/backend.rs:899-900`);
- the queue fields;
- the 32-entry native queue limit (`core/sessions.rs:2967`);
- the response-file claims for D2-01, D2-03, D2-08, D2-10, D2-12, D2-17 and D2-19.

The exceptions are the successor-protection claim (D3-03) and two doc phrasings (D3-05, D3-10).

## 5. Over-engineering and simplifications still open

1. **Drop periodic backups and Restore for 1.1** (L50-52).
   - Keep the backup taken before each migration, plus Reset. Native histories remain the source of truth, and Reset already covers a lost database.
   - This removes the backup scheduler, blob pinning for manifests, rotation, the journaled restore stages, post-restore re-review and policy reactivation, and the "never revive revoked grants" rule.
   - The current rusqlite build lacks the `backup` feature (`crates/arco-core/Cargo.toml:25`). If backups stay, `VACUUM INTO` avoids a dependency change.
2. **Remove "require fresh pairing after destructive recovery"** (L52).
   - Device credentials live in `state.json`, which recovery doesn't touch.
   - A missing key already returns `delivery_unknown`, so dropping the connections is enough.
3. **Answer missing desktop receipts definitively.**
   - Receipts are now never evicted and are committed together with their operation (L286).
   - Add a Core boot ID to desktop keys. A missing receipt under the current store ID with an older boot ID means the request was never admitted. Return the draft instead of creating an unknown hold.
   - Keep `unknown` for legacy keys, and for keys from the current boot (possibly still in flight).
4. **Optional:** after a restart, continue plain queued entries that were never dispatched and whose route still checks out. Hold only entries that need review, a handoff or an option change (L331). The current rule is defensible as a trade-off against surprise sends after a long downtime; at minimum, offer "continue all".
5. **Store provenance once per binding epoch** from the transfer point (or per operation by reference), not one row per operation and account.
6. **Measure the fast-path cost** of hashing, syncing and renaming each image file before the single transaction (V8). Consider storing small images inline in that transaction.

## 6. What the revision gets right

- One closed phase enum with guards and a restart action for every phase, plus a single fully synced transaction before the write on the idle path.
- Receipts kept for the life of the history remove the sequence-fence defect. Legacy fences keyed by thread match the documented contract.
- The first-bind gate covers cancel, edit, steer, interrupt, clear and both drains, and the commit-time check also catches runtime-close changes.
- 1.0 queue visibility is preserved through one identical view for all subscribers. A legacy send that would be held fails before Core takes custody.
- The ACP path is sound: a provisional segment, no -32000 resubmission, updates counted as evidence of execution, and a cancelled success counted as receipt.
- Store initialization states and Reset remove the permanent write lockout. Staging files by content hash before custody resolves where payloads live.
- Desktop event streams stay outside `ServerEvent`, and catalog age is stored without changing exported types. Browser bindings stay unchanged.
- The tracked doc edits label proposed behavior as proposed and match the code, apart from D3-03, D3-05 and D3-10.

## 7. What I could not check

- **Installed agent behavior** (no launches allowed):
  - whether Codex `turn/start` can pin a model; today's code sends no model on `turn/start` and changes it with `thread/settings/update` (`codex/session.rs:271-282, 880-883`);
  - Codex `fill_to_context_window` and the cache-write field;
  - whether Claude keeps Arco's user UUID in its JSONL, and the scope of `modelUsage`;
  - how each runtime handles several text blocks or a slash command in the second block;
  - per-agent ACP error codes, and whether newer ACP versions carry message IDs.
- **Upstream Codex protocol:** not refetched; no network access.
- **Runtime and performance:** no builds or tests. Performance remarks are static reasoning.
- **Desktop internals:** I read `timeline.rs` and `history_load.rs` only partly.
- **Applied effort of this review** (see §1), and the main checkout's uncommitted work, which was excluded by instruction.
