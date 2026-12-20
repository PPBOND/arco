# D4 design review of `docs/conversation-takeover.md` (Revision D3)

**Verdict: REVISE.** One major finding remains: the D3-01 position check can misfire after a restart, so ACP coverage keeps being reset. Six minor findings remain. Nothing is blocking. All earlier blocking and major findings are still resolved.

**Path shorthand:** `core/` = `crates/arco-core/src/`, `proto/` = `crates/arco-proto/src/`, `api/` = `crates/arco-agent-api/src/`, `acp/`, `codex/`, `claude/` = `crates/arco-agent-{acp,codex,claude}/src/`, `cpui/` = `apps/windows-cpui/src/`, `web/` = `apps/web/src/`. `L<n>` is a line of the design at the verified hash.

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
- **Model is Claude Opus 5.5:** confirmed only by the exact ID `claude-opus-5-5` in my system prompt. `claude --version` reports the CLI version, not the model. I cannot see the API request metadata.
- **Effort is max:** `CLAUDE_EFFORT=max` is the effort configured for this process. I cannot see the effort the server applied. Record it as "configured max, applied effort unverified".
- **Design file:** `sha256sum` gives `2764070273a29e226e8c7fa145a1bceb28754e51eac20a65b719c9a711b88cc7`. The file has 550 lines, is labeled "Revision D3", and matches the expected hash. I got the same hash again after the review.
- **Baseline:** HEAD is `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. `git status --short` showed the same entries before and after: three modified tracked docs, the untracked design and the untracked evidence folder.
- **What I did:**
  - Read-only commands only: Read, Grep, grep/sed, `git diff`/`status`/`rev-parse`, `sha256sum`, `wc`.
  - `git diff --check` on the three tracked docs is clean. Every relative link in the design resolves.
  - I created and edited nothing. I ran no builds or agents, spawned no subagents, used no network and contacted no remote machines. I didn't use codegraph.

## 2. Verdict

**REVISE.**

- Nothing is blocking.
- Every earlier blocking and major finding (D1-01 to D1-14, D2-01 to D2-07) is still resolved.
- D2-08 and D2-10 are now resolved.
- D3-01 is only partly resolved. Its mechanism is now defined, but it still fails for ACP and for Claude turns with file mentions (D4-01, major).
- There are 6 new minor findings (D4-02 to D4-07).

## 3. Recheck table

| ID | Status | Evidence | Still missing |
|---|---|---|---|
| D3-01 | **Partly** | <ul><li>Position = (binding, epoch, user turn), L75.</li><li>Anchor written at settlement, L77; pending anchors and background bootstrap, L78; reopen check, L79.</li><li>Spans and sections use the same position, L80; segment bounds, L81.</li><li>Types `Position`/`Span`/`Section` (L218, L219, L229); tables `turn_anchor`, `pending_anchor`, `native_progress`, `checkpoint`, `coverage` (L480–503); extract keys, L542–547; paging fallback, L301; tests V1 (L188) and V6 (L193).</li><li>Code facts it relies on are correct: ordinal = list index + 1 (`core/sessions.rs:2880`); ACP IDs use a per-process instance number, 0 on replay (`acp/session.rs:184-188, 1296-1299`); `store_ids` meaning (`api/lib.rs:337-339`), set for Devin (`acp/devin_history.rs:138`) and Antigravity (`crates/arco-store-antigravity/src/lib.rs:604`).</li></ul> | <ul><li>The turn digest is computed from content the native store doesn't reproduce, so the restart check fails (D4-01).</li><li>A new epoch throws away coverage and provenance for the unchanged prefix (D4-04).</li></ul> |
| D3-02 | Resolved | <ul><li>ACP error table, L113–117, with "clean observation" defined at L111.</li><li>The raw reply is classified before it becomes a display stop reason, L111.</li><li>No retry, including -32000, L108.</li><li>Code: the adapter collapses errors into stop reasons (`acp/session.rs:561-571`) and resubmits after -32000 (`:235-271`).</li></ul> | — |
| D3-03 | Resolved | <ul><li>`runningTurnId` captured when the RPC reaches Core, checked again at the gate and just before the write; the next dispatch waits for the interrupt write; unsafe untargeted stops are rejected (L382).</li><li>`NativeStream.runningTurnId` (L214), `conversations.stop` (L254), L267.</li><li>Code: the generation changes only at `core/sessions.rs:1215, 1395, 2024`; `threads.interrupt` takes only `ThreadIdParams` (`core/server/rpc.rs:459-463`).</li></ul> | A stop that arrives between turns doesn't hold queued input (D4-03). |
| D3-04 | Resolved | <ul><li>The submitting device owns each entry; desktop may manage all; head-only steer; entries carrying a handoff are never mirrored; "Held messages are waiting" (L319–325, L399; API.md:127; SECURITY.md:60).</li><li>`QueuedMessage {id, content}` is unchanged (`proto/lib.rs:735-738`).</li><li>The browser handles an RPC `unauthorized` as an ordinary rejection and restores the draft only on success (`web/state/store.ts:1413-1431`), so refusing another device's entry is safe.</li></ul> | — |
| D3-05 | Resolved | <ul><li>Candidates are filtered before thread-change publishing, list upserts, summary changes, `ThreadCompleted`, notifications, index scheduling and writes, and discovery. Every read path is filtered too (L35–39).</li><li>Docs reworded (SECURITY.md:58, API.md:129).</li><li>Code: `ThreadCompleted` is published at `core/sessions.rs:1139-1145`.</li></ul> | — |
| D3-06 | Resolved | <ul><li>Rollback, rewindFiles and setOption now need a permit; history and option fingerprints are compared again before commit (L309–310).</li><li>Code: `editable_history` checks only `has_work` (`core/sessions.rs:2451-2457`).</li></ul> | "History fingerprint" is undefined (D4-07b). |
| D3-07 | Resolved | <ul><li>A steer reserves ceil((U+M)×K)+O_steer under its owning turn; a side question uses K = 1 against its own context (L169).</li><li>The admission test groups exposure by owning turn (L171), and V7 has the 300-token case (L194).</li></ul> | — |
| D3-08 | Resolved | <ul><li>(a) Provenance stored by reference as interned sets from change points (L458–467, L535).</li><li>(b) Reset journal location and atomic write steps (L57).</li><li>(c) `request_count` plus a request-window index (L512–517, L537).</li><li>(d) Unknown or possible costs keyed by a tagged attempt ID (L537).</li><li>(e) `canSteer` calls `threads.steerQueued` with `queueId` = slot ID (L267). `ThreadQueueCancelParams.queue_id` is a `String` (`proto/rpc.rs:508-511`).</li><li>(f) 1.0 outbox entries without a store ID are ignored for managed recovery (L52).</li><li>(g) CPUI file list (L201); all 11 files exist.</li></ul> | Minor additions to the file list (D4-07g). |
| D3-09 | Resolved | <ul><li>(a) Send-again rows (L353–354, `release` at L256).</li><li>(b) `routeConfirmationRequired` hold reason (L342, L352).</li><li>(c) setOption returns busy while earlier messages wait (L391, L399).</li></ul> | <ul><li>"Add that reason" conflicts with the single `reason` column (D4-07a).</li><li>The new idle-only setOption rule changes 1.0 behavior (D4-02).</li></ul> |
| D3-10 | Resolved | API.md:60 matches the code: an absent entry returns Ok, the entry is removed only on success, the steer guard only clears the steering flag (`core/sessions.rs:1566-1598, 106-112`), and drain drops an entry on `DeliveryUnknown` (`:1529-1553`). | — |
| S1 | Resolved | No scheduled backups or Restore. Only the verified pre-migration copy and Reset remain (L56–57). `Health` has no backup state (L223); recover offers only `reset` (L239). | — |
| S2 | Resolved | Paired devices log in again without re-pairing (L58). | — |
| S3 | Declined, justified | If `ARCO_HOME` is restored from an older snapshot, the receipt can be missing while the store ID is unchanged. A boot ID can't detect that, so treating it as "never admitted" could send a duplicate. Missing receipts stay unknown (L85), which costs only an explicit choice. | — |
| S4 | Resolved | "Continue all" only for plain recovery holds that were never dispatched; admission is checked again at each head, and it stops at the first exception (L366, L257). | — |
| S5 | Resolved | Interned source sets referenced from transfer change points, plus a separate snapshot per grant (L458–471, L535). | — |
| S6 | Resolved | V8 times image hashing, staging, sync and rename separately (L195). The single transaction excludes file preparation (L360). | — |
| D2-08 | Resolved | Positions instead of ordinals (L81, L301, L533). | Stability of the digest belongs to D4-01. |
| D2-10 | Resolved | `runningTurnId` captured when the RPC reaches Core (L382). | See D4-03. |

**Regression check (no regressions):**
- D1-01 (L311–312), D1-02 (L89), D1-03 (L33–40), D1-04 (L22), D1-05 (L121), D1-06 (L104, L158), D1-07 (L167).
- D1-08 (L129), D1-09 (L138–140), D1-10 (Appendices A–C), D1-11 (L313), D1-12 (L384–399), D1-13 (L94, L352–354), D1-14 (L163).
- D2-01 (L108–119), D2-02 (L315), D2-03 (L309–310), D2-04 (L317–325), D2-05 (L52–58), D2-06 (L329–376), D2-07 (Appendices A and C).

D4-06 is a new ambiguity in the D1-03/D2-13 area, not a regression.

## 4. New findings

### Major

**D4-01 · major · The turn digest is computed from content the native store doesn't keep, so the D3-01 check misfires after a restart**

Design: L77, L79, L131, L138, L535, V6 (L193).

- **Example 1, ACP.**
  - *Initial state:* Codex A hands over to ACP agent B with a reviewed handoff. B's first turn is sent as two text blocks, the handoff and the body (L138). Settlement records the anchor for B's turn 1 with a digest over those two blocks (L77). Later A receives B's turns 1–2, so A's coverage records that span from B.
  - *Trigger:* Arco restarts, and B is reopened through `session/load` replay. ACP has no stable keys, so the check is position plus digest (L79).
- **Example 2, Claude.**
  - *Initial state:* any Claude turn where the user mentioned a file. CPUI adds a `File` block with the path as typed (`cpui/application.rs:2507-2513`).
  - *Trigger:* Arco reopens the thread. The UUID key resolves, then the digest is checked at the expected position (L79).
- **Confirmed code facts:**
  - ACP live: the user item keeps the blocks exactly as submitted (`acp/session.rs:856-874`, `flush_user` at `:1360-1368`).
  - ACP replay: consecutive user text chunks are merged into one text block (`acp/session.rs:1457-1466`). When two user messages arrive with no message ID and no agent output between them, they are also merged into one (`:1404-1409`).
  - ACP file mentions are sent as absolute `resource_link` URIs (`acp/mapping.rs:166-177`) and replayed as absolute `File` paths (`:222-227`). The live item keeps the relative path as typed.
  - Devin rebuilds user content from its own store (`acp/devin_history.rs:382-407`).
  - Claude live: the item stores the submitted blocks, `File` included, under Arco's UUID (`claude/session.rs:563-578`, `claude/events.rs:110-112`). A later echo with the same UUID is ignored (`claude/events.rs:197-199`). The prompt sent to Claude drops `File` blocks (`claude/session.rs:1421-1427`), so the JSONL entry has no `File` block.
  - Codex is not affected: its native echo replaces the local item's content (`codex/session.rs:600-615`).
- **Violated:**
  - Requirement 2: keep a sync cursor per native session and avoid injecting the same content again across handoffs.
  - The purpose of D3-01, and V6's assertion of "no repeated or missing spans on intact history".
  - L77 contradicts itself: it requires an encoding "reproducible from both live and historical data", but also prescribes "length-prefixed ordered block types, exact text bytes", which ACP history can't reproduce.
- **Consequence:**
  - The digests differ in the same format, so L79 treats it as a confirmed mismatch and starts a new epoch.
  - That invalidates grants, previews, checkpoints, extracts and segment resolutions. L131 reopens every span, and L535 blocks onward export until provenance is checked again.
  - This repeats on every restart for any ACP binding with a handoff or file-mention turn, and for any Claude binding with a file-mention turn.
  - The next handoff offers content that was already delivered, and queued approvals tied to grants become stale.
  - If an implementer instead classifies the digest as "unreproducible", the ranges stay unverified forever and every handoff asks for explicit omission. Either way D3-01 fails for the case it targeted.
- **Inference:** ACP agents replay one `user_message_chunk` per prompt block. Even if an agent replays a single chunk, the block boundary is still lost after the merge.
- **Fix:**
  1. Compute the anchor digest from a per-adapter "stored form", applied both to the accepted blocks at settlement and to history items:
     - Claude: the blocks after the `prompt_blocks` filtering.
     - ACP family: adjacent text merged with no separator; `File` as a canonical absolute path; an image as (MIME type, SHA-256 of the decoded bytes), and only when the replay carries the data.
     - Codex: the native echoed item.

     Keep block order as part of the digest only where that adapter's history keeps it.
  2. Store the handoff boundary as a byte offset into the stored-form text, so extraction can still separate the imported block after a merged replay (L138, and "merged echoes" at L129).
  3. Treat a mismatch as **unverified** unless the adapter certifies that agent's stored form. Certification is a conformance test: the live digest equals the replay digest for one text block, two text blocks, a file mention and an image.
     - Start a new epoch only on positive evidence of a rewrite: a rollback or rewind RPC, a native cut marker, a missing stable key, or a lower verified count.
     - Compute section representation digests from anchors and native item keys, not from rebuilt extract bytes.
  4. Add V6 cases: a Claude turn with a file mention, and an ACP two-block handoff with a file mention. Restart, and assert the epoch and coverage are unchanged.

### Minor

**D4-02 · minor · setOption on the active member now needs an idle thread, which changes 1.0 behavior and blocks narrowing access during a turn** (L391, L399; API.md:125)

- **Code facts:**
  - 1.0 `set_option` doesn't check for a running turn (`core/sessions.rs:1614-1650`).
  - The CPUI option picker sends `threads.setOption` without checking either (`cpui/application.rs:1262-1294`).
- **Trigger:** during a long managed Claude turn, the user switches the mode from accept-edits back to default to stop auto-approval.
- **Consequence:**
  - The managed path returns busy, so the user can't narrow access without stopping the turn.
  - API.md only says busy "while earlier messages remain".
  - D3-09c needed the busy result only when earlier queued or held entries exist.
- **Fix:**
  - When no older queued or held entries exist, allow the change during a turn (as in 1.0) and record it in the configuration history.
  - Always allow narrowing.
  - Update API.md. If the running-turn case stays busy, give it its own message.

**D4-03 · minor · A stop that arrives between turns no longer holds queued input** (L382 "Idle at receipt means no-op", L312 "Plain stop preserves pending entries on hold"; API.md:129)

- **Initial state:** managed thread A. T1 is running, and Q1 waits in the queue.
- **Trigger:**
  - T1 ends. Before the actor dispatches Q1 (one synced commit, possibly a runtime attach or preparation lasting seconds), a paired `threads.interrupt` or a desktop stop arrives.
  - The thread is idle when it arrives, so the stop does nothing and Q1 is sent.
- **Code fact:** 1.0 interrupt clears the queue whether or not a turn is running (`core/sessions.rs:1600-1612`).
- **Consequence:**
  - The stop doesn't prevent the next queued send.
  - This contradicts API.md:129 ("Managed interrupt preserves waiting messages as holds") and the plain-stop rule.
  - Separately, the API.md wording should make clear that a stop is stale only relative to when it reaches Core. A legacy stop that arrives after T2 started still stops T2.
- **Fix:** when no turn is running, send no interrupt but still apply the plain-stop rule. The actor atomically turns this member's runnable entries into holds. Alternatively, narrow the API.md claim.

**D4-04 · minor · Epoch changes and forks lose coverage and provenance that are still valid** (L79, L131, L44 "A fork gets an independent identity", L535)

- **(a) Unchanged prefix.**
  - After a rollback or rewind of A's last turn, L131 reopens every span of A.
  - B still holds turns 1 to n−1 of A, so the next handoff offers them again.
  - Separately, "a new epoch requires verified provenance" gives no procedure for checking it.
  - Fix: carry `checkpoint`, `coverage` and `provenance_from` rows into the new epoch for the longest prefix whose anchors still check out (key or digest). Reopen only from the first changed turn onward. This also limits the damage from D4-01.
- **(b) Forks.**
  - Scenario: B (account Y) received X material with consent. `threads.fork` of B creates B′, which has no provenance rows.
  - A later transfer from B′ to account Z lists only Y as a source, and revoking the X grant doesn't block it.
  - Fix: at fork time, copy the parent's provenance up to the fork point, or mark the copied history as restricted.

**D4-05 · minor · User pins, confirmations and exclusions that apply across destinations have no durable storage** (L129, L131, L146; `Section.pinned` at L229)

- **Gap:**
  - Appendix C has no table for these.
  - The only extract store is the disposable `conversation-extracts.db` (L539).
  - Exclusions are coverage rows keyed by destination (L497–502).
- **Consequence:**
  - An extract rebuild loses the pins and confirmations the user created, and those are the only labels for decisions (L129).
  - A private span the user skipped is offered again to a different destination.
- **Fix:** add a durable table keyed by (binding, epoch, user_turn, kind, occurrence) holding the label (pin, confirm or exclude), its scope (all destinations or one), a revision and audit fields.

**D4-06 · minor · It's unclear whether a new conversation's first binding is hidden like a candidate** (L20, L35, L163)

- **Gap:** if the first session of a new managed conversation counts as a "newly created candidate", paired devices can't see it and only the desktop can answer its approvals until confirmation.
- **Consequence:**
  - For ACP that lasts the whole first turn (L108–110), and a turn waiting on an approval can't finish.
  - With automatic enrollment of new CPUI conversations under a model policy (L163), this would apply to every new desktop conversation.
  - In 1.0, new threads and their approvals are visible remotely.
- **Fix:** state that only takeover destinations are candidates, and that a new conversation's first binding is visible like a 1.0 thread.

**D4-07 · minor · Remaining contract gaps**

- (a) L352 adds `routeConfirmationRequired` to existing holds, but `operation.reason` is a single `TEXT` value (L433). Define a set of reasons or a precedence order.
- (b) The "history fingerprint" (L310) is undefined. Core's rebuild marker is the in-memory `history_since` (`core/sessions.rs:2591-2608`). Define it as (`history_since`, item count, last native key) or as a persisted counter.
- (c) When a late proof arrives for a `possible` transfer, L355 doesn't say whether its coverage is recorded. If not, the delivered content is offered again.
- (d) `routeConfirmationRequired` holds have no bulk release. `continueAll` covers recovery holds only (L366), yet V5 (L192) mentions "explicit bulk continuation". Clarify which is meant.
- (e) It's unclear whether `transferred_through` counts summaries or excluded spans. The checkpoint table has no kind column (L80, L493–496).
- (f) Two terms are undefined: "unbound reservation" (L321) and "native transport capacity" (L319).
- (g) The CPUI list (L201) could add three files:
  - `options.rs`: the picker that sends setOption.
  - `user_message.rs`: renders the separate handoff and body blocks.
  - `side_questions.rs`: side questions, which are metered.

**Wrong or incomplete claims about current code and docs:**
- L77 assumes live and stored user content can be reproduced from each other. The Claude and ACP code above contradicts that (D4-01).
- API.md:125 leaves out the idle-only setOption rule (D4-02).
- API.md:129 overstates what interrupt holds (D4-03).

Everything else I checked matches the code:
- L13–16, L104 and L158 (TurnEnd copies `last`: `codex/session.rs:428-437`), and the paging call shape (`cpui/backend.rs:899-900`).
- The `threads.cancelQueued`, `steerQueued` and `interrupt` rows and the `queue` event in API.md.
- The claude-notes line (`claude/session.rs:1427`).
- No client depends on the native queue ID format.

## 5. Over-engineering and simplifications still open

1. **Use digests only where there are no stable native keys** (ACP, Devin, Antigravity). For Codex and Claude, rely on keys and treat a missing key as a rewrite. This avoids hashing attachments at settlement and during the history bootstrap, and removes the Claude part of D4-01.
2. **Keep the whole managed store in one directory**, `ARCO_HOME/conversations/` (database, WAL, marker, staged blobs). Reset then becomes: write a decision file inside it, rename the directory atomically, and initialize a new one. That replaces the staged external journal at L57.
3. **Derive `checkpoint.transferred_through` and `native_progress.verified_through` when reading** `coverage` and `turn_anchor` (few rows per pair). Alternatively, label them as caches updated in the same transaction.
4. **Skip the candidate machinery for a new conversation's first binding** (D4-06), and **return setOption to 1.0 behavior when nothing older is queued** (D4-02). Both remove special cases.

Durable commits on the send path are justified: one synced commit before the write on an idle send, plus a before-image commit on takeover paths. Hot paths stay incremental and bounded. The history bootstrap runs in the background and never blocks the UI thread.

## 6. What the revision gets right

- **D3-01's direction is right:** one position that doesn't depend on ordinals, used the same way for coverage, sections, extract keys and segment fallback, with pending anchors and an incremental bootstrap.
- **ACP outcomes:** the raw reply is classified before it becomes a stop reason. There are no retries, and -32800 counts as receipt only after an observed update.
- **Interrupt safety:** capturing the running turn when the RPC reaches Core, plus holding the next dispatch until the interrupt write finishes, closes the race inside Core where an interrupt hit the next turn.
- **Queue controls are safe for paired devices:** entries belong to the submitting device, entries carrying a handoff are hidden, only the head can be steered, and held entries get a scoped busy reason.
- **Candidate hiding:** every place that must filter candidates is now listed. First bind blocks history rewrites.
- **Budgets:** steers and side questions now have their own reservation formulas.
- **Recovery paths:** send-again closure and dependents held for route confirmation are defined.
- **Simplifications:** all were accepted except S03, which was declined with a valid reason.
- **Tracked docs** label proposed behavior as proposed and match the code, apart from the API.md items in D4-02 and D4-03.

## 7. What I could not check

- **Installed agent behavior** (no launches allowed):
  - whether ACP agents replay each prompt block as a separate chunk, and whether they include message IDs;
  - whether Claude keeps Arco's UUID in its JSONL;
  - whether Codex `turn/start` can pin a model, and what `fill_to_context_window` does;
  - how each runtime handles several text blocks.
- **Antigravity:** I didn't trace how its store maps user content.
- **Upstream Codex protocol:** no network access.
- **Runtime and performance:** no builds or tests, so performance remarks are static reasoning.
- **CPUI:** I didn't trace `timeline.rs` or `history_load.rs`.
- **Applied effort of this review:** see section 1.
