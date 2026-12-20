# D5 design review of `docs/conversation-takeover.md` (Revision D4)

**Verdict: APPROVED.** No blocking or major finding is open. D4-01 and D3-01 are now resolved, and all D4 minor findings are resolved. Every earlier blocking and major finding is still resolved. I found 9 new minor findings (D5-01 to D5-09). They don't block approval, but D5-01 to D5-04 should go into the implementation spec before coding starts.

**Path shorthand:**
- `core/` = `crates/arco-core/src/`
- `acp/`, `claude/`, `codex/` = `crates/arco-agent-{acp,claude,codex}/src/`
- `cpui/` = `apps/windows-cpui/src/`
- `L<n>` is a line of the design at the verified hash.

## 1. Identity evidence and hash

- **Model ID in my system prompt (verbatim):** "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."
- **Raw output** (Git Bash):
  ```
  $ claude --version; echo "exit=$?"; printenv CLAUDE_EFFORT; echo "exit=$?"
  2.1.346 (Claude Code)
  exit=0
  max
  exit=0
  ```
- **Model is Claude Opus 5.5:** confirmed only by the exact ID `claude-opus-5-5` in my system prompt. `claude --version` reports the CLI version, not the model, and I can't see the API request metadata.
- **Effort is max:** `CLAUDE_EFFORT=max` is the effort configured for this process. I can't see the effort the server applied. Record it as "configured max, applied effort unverified".
- **Design file:** `sha256sum` gives `95c15116c8ff9864769bf762388d860965034dc74dfeb2c3e7bf2c5a6e816532`, 615 lines, labeled "Revision D4", matching the expected hash. I got the same hash again at the end of the review.
- **Response file:** `d4-response.md` hashes to `fbb1757b…5be5`.
- **Baseline:** HEAD is `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. `git status --short` showed the same entries before and after: three modified tracked docs, the untracked design and the untracked evidence folder.
- **What I did:**
  - Read-only commands only: Read, Grep, grep/sed, `git diff`, `sha256sum`, `wc`.
  - Codegraph isn't indexed for this worktree, so I didn't use it.
  - `git diff --check` on the three tracked docs is clean. Every relative link in the design and in `d4-response.md` resolves.
  - I edited nothing, ran no builds, tests or agents, spawned no subagents, used no network and contacted no remote machines.

## 2. Verdict

**APPROVED.**
- Nothing is blocking and no major finding is open.
- D4-01 is resolved, which completes D3-01. D4-02 to D4-07 are resolved. All four D4 simplifications were accepted or declined with a valid reason.
- New findings: 9, all minor.

## 3. Recheck table

| ID | Status | Evidence | Still missing |
|---|---|---|---|
| D4-01 | **Resolved** | <ul><li>Three separate records: request digest, native anchor, transfer record (L82).</li><li>Reader profiles (L86–91).</li><li>SHA-256 over a versioned, length-prefixed encoding (L93).</li><li>Conformance certification (L95).</li><li>Byte range of the imported handoff and the split of merged prompts (L97).</li><li>A digest mismatch only marks a range unverified (L102).</li><li>A new epoch needs positive evidence and is deduplicated (L103); the unchanged prefix is carried forward (L104).</li><li>Storage: `text_map` in `turn_anchor`/`pending_anchor` (L523–534); `handoff_bytes`/`handoff_digest` (L480). Test: V6 restart matrix (L225).</li><li>The profiles match the code:<ul><li>ACP merges adjacent user text (`acp/session.rs:1456-1466`) and consecutive user messages without IDs (`:1405-1410`).</li><li>ACP resolves a file against cwd, encodes it as a URI and decodes it on replay (`acp/mapping.rs:166-177, 183-210, 222-261`).</li><li>Claude drops `File` blocks (`claude/session.rs:1421-1427`) and ignores repeated UUIDs (`claude/events.rs:198`).</li><li>Codex native user IDs are recorded before the local alias replaces them (`codex/session.rs:600-615`, `core/sessions.rs:1163-1165`).</li><li>Devin keeps each ACP block and appends images at the end (`acp/devin_history.rs:382-407`).</li><li>Antigravity joins text parts with no separator (`crates/arco-store-antigravity/src/steps.rs:376-381`).</li></ul></li></ul> | <ul><li>Steers are counted differently by different readers (D5-01).</li><li>The live ACP echo also merges blocks (D5-02).</li><li>How certification maps to installed runtime versions (D5-08).</li></ul> |
| D4-02 | **Resolved** | <ul><li>`setOption` is allowed during a turn unless older entries conflict; access reductions take priority and staged restore targets are updated (L438–442; matrix L430).</li><li>API.md diff matches.</li><li>Code:<ul><li>1.0 has no idle guard (`core/sessions.rs:1614-1650`). Options that need a restart are already busy during a turn (`:1266-1271`).</li><li>Claude effort and speed are busy during a turn (`claude/session.rs:630-662`); "keep the existing native capability checks" preserves that.</li></ul></li></ul> | <ul><li>A model change during a turn skips the budget check (D5-05).</li><li>Which writes the in-flight flag blocks (D5-09b).</li></ul> |
| D4-03 | **Resolved** | <ul><li>A stop between turns holds every runnable entry up to the captured tail, a preparing head included, without sending a native interrupt. Stop and dispatch share one serialization point (L421, rule 4 at L348). API.md diff matches.</li><li>1.0 clears the queue on interrupt (`core/sessions.rs:1600-1612`).</li></ul> | <ul><li>A remote-only user can be blocked by another device's held entries (D5-07).</li><li>Stop racing a committed dispatch (D5-09c).</li></ul> |
| D4-04 | **Resolved** | <ul><li>The unchanged prefix carries anchors, handoff ranges, labels, segments and provenance through the cut; coverage is remapped on either side's epoch change (L104).</li><li>A fork inherits provenance and grant links up to the fork point; unknown lineage is restricted (L105).</li><li>Tables `prefix_origin`/`provenance_grant` (L535–544, L598–600); test V6 (L227).</li></ul> | "Source revision" is undefined (D5-09d). |
| D4-05 | **Resolved** | <ul><li>Labels are stored in the authoritative database with scope, revision, audit and evidence digest; exclusions win (L157).</li><li>DTOs and RPCs (L251–252, L281–282, L301); table `context_label` (L545–554); test V6 (L227).</li></ul> | Label keys are fragile (D5-04). |
| D4-06 | **Resolved** | <ul><li>Only a newly created takeover destination is a candidate. A new conversation's first binding keeps native visibility even with automatic enrollment (L35).</li><li>V1 checks it (L216). API.md and SECURITY.md diffs match.</li></ul> | — |
| D4-07 | **Resolved** | <ul><li>(a) Reasons stored as a set: L373, `reasons BLOB` (L476), `Op.reasons` (L259).</li><li>(b) History fingerprint defined (L346).</li><li>(c) Late proof records coverage once (L394).</li><li>(d) Continue all covers recovery-only holds (L373, L405, V5 at L220).</li><li>(e) `transferred_through` defined (L106).</li><li>(f) Terms defined (L355, L357).</li><li>(g) CPUI file list (L233); all 14 files exist.</li></ul> | <ul><li>(a) The list of reason values is still open (D5-09a).</li><li>(b) The fingerprint changes during a running turn (D5-03).</li></ul> |
| S1 (keys over digests) | **Partly accepted, justified** | Verified native keys are preferred and attachments needn't be hashed for identity (L84, L88–89). Stored forms stay for readers without stable keys and for import ranges. | — |
| S2 (one store directory) | **Partly accepted, justified trade-off** | Single directory (L51). The external reset journal stays (L60). | Optional: a decision file written inside the directory before the rename would also tell an unfinished reset from first use. |
| S3 (caches) | **Resolved** | Both caches are updated in the transactions that change their evidence and rebuilt on drift (L106). | — |
| S4 | **Resolved** | L35, L438. | — |
| D3-01 | **Resolved** | Through D4-01: positions don't depend on ordinals, readers project stored forms, certification and positive-evidence epochs, prefix carried forward. | Steer counting (D5-01, minor). |

**No regressions in earlier blocking and major findings:**
- D1-01 (L347–348), D1-02 (L115), D1-03 (L33–43), D1-04 (L22), D1-05 (L147), D1-06 (L130, L186), D1-07 (L195).
- D1-08 (L155), D1-09 (L163–168), D1-10 (Appendices A–C), D1-11 (L349), D1-12 (L417–442), D1-13 (L120, L391–393), D1-14 (L191).
- D2-01 (L132–145), D2-02 (L351), D2-03 (L345–346), D2-04 (L353–361), D2-05 (L53–61), D2-06 (L363–415), D2-07 (Appendices A and C).

The D4 changes to stop, `setOption` and first bind keep these intact. The new issues in those areas are minor (D5-03, D5-05, D5-07).

## 4. New findings (all minor)

### D5-01 · Steers count as separate user turns in some readers, but the design says they don't

Design: L78, L95, V6 (L225).

- **Code facts:**
  - **Claude:** the history reader starts a new turn at every top-level user entry that isn't synthetic or injected (`claude/events.rs:198-209`). A live steer is folded into the front prompt's turn (`claude/session.rs:576-579`).
  - **ACP:** live steering keeps one turn (`turn.pending += 1`, `acp/session.rs:846-857`). Replay increments `replay_turn` for each new user message (`:1423-1426`), and `replay_turns` closes the previous turn at each one (`:1564-1577`).
  - **Devin:** starts a turn at every `is_user_input` node (`acp/devin_history.rs:157-169`).
- **Design conflict:** L78 says settlement uses the same turn parser as reopen. It also says "folded steering input … do not start another turn". For these readers, the parser does count the steer. The certification list (L95) and V6 have no steer case.
- **Consequence (inference), if implemented literally:**
  - Readers with stable keys: every position after the steer stays unverified for good, because a cache rebuild can't renumber.
  - A certified ACP profile without keys: the digest at the steer's position doesn't match. L103 accepts that as rewrite evidence, so the epoch advances once. That reopens the spans after it, offers delivered content again and invalidates approvals. This is the same class of problem as D4-01.
- **Fix:**
  - Add a turn-start rule per profile to the reader table: Codex = native turn ID; Claude = each top-level user entry that's neither synthetic nor injected; ACP, Devin and Antigravity = their replay readers' rules, merges included.
  - State that live settlement assigns positions by that rule, not by Core's live turn grouping.
  - Add steer, mid-turn input and Kiro steering cases to L95 and V6.

### D5-02 · The live ACP echo also merges blocks, so "merging only during history replay" (L168) is wrong

- **Code facts:**
  - `send` first emits the live user item with the submitted blocks (`acp/session.rs:873`).
  - A live `user_message_chunk` clears pending local content (`:1381-1384`), reuses the live item ID with an empty draft (`:1410-1443`), merges adjacent text (`:1456-1466`) and replaces the item (`:1484`).
- **Consequence:**
  - For ACP agents that echo prompts, the live row becomes the merged stored form partway through the turn. The handoff and the body show as one text block, so the separation required at L166 is lost.
  - Extraction that finds the handoff by its block role would miss it. Extraction by byte range (L97) still works.
- **Fix:**
  - Treat the live echo as a stored form too, and render and extract live ACP user items through the same byte range.
  - Add a certification case for a live echo of two blocks plus a file mention, and a V3 check that the live row shows the handoff and body separately.

### D5-03 · The first-bind fingerprint changes during a running turn, and stop is blocked while first bind retries

Design: L345–346.

- **Code fact:** Core adds an item for every new streamed item (`core/sessions.rs:1147-1161`). That changes both "current item count" and "last native key".
- **How it fails:** first bind is meant to run during a turn ("Do not wait for the whole running turn"). So the comparison before commit can keep failing while the agent streams, and each failure takes a new snapshot.
- **Side effect:** the gate stays closed to new permits during those retries, and permits cover "all interrupt and clear paths". A stop therefore waits or returns busy, which contradicts "Stop is a priority control" (L348).
- **Consequence:** first bind may effectively wait for the turn to end, and stops are delayed. Messages are not lost or duplicated.
- **Fix:**
  - Compute the fingerprint only over state that a rewrite changes: generation, `history_since`, the number of user prompts and the last user-prompt key, plus the option digest and mutation counter. Streamed items then don't invalidate it.
  - Let an interrupt cancel a first bind in progress, apply the stop, then retry the bind.

### D5-04 · Context-label keys follow occurrence indexes (privacy-relevant)

Design: L107, L157, L251, L545–554.

- **Gap:** labels are keyed by (position, kind, occurrence). An extractor version change, or a rebuild that switches between live and replay item sets, can renumber occurrences within a turn.
- **Ambiguity:** "suspend pins … preserve privacy restrictions" doesn't say whether an exclusion stays on the key (which now holds different evidence) or on the evidence the user excluded.
- **Consequence (inference):** if the exclusion stays on the key, the item the user excluded loses its label and is offered again. The mandatory preview limits the damage, but it breaks "keep skipped private spans out of future automatic offers" (L159).
- **Fix:**
  - Key labels by a stable native evidence key where one exists (tool call ID, message ID and block index). Otherwise use (kind, occurrence, evidence digest) and record the extractor version.
  - When a labeled turn's evidence no longer matches, apply its exclusions to the whole turn until the user revalidates.

### D5-05 · Changing the model during a turn bypasses the budget check for the new model

- **Code facts:** L438 now allows a model change during a turn. Claude `set_model` and `set_permission_mode` have no idle check (`claude/session.rs:627-629`).
- **Design fact:** budgets are only checked at dispatch (L195–199). Attribution is reconciled afterwards (L191).
- **Consequence (inference):** the rest of the running turn spends under model B without B's warning or strict check, so a strict budget for B can be exceeded.
- **Fix:** do one of the following:
  - Treat a model change during a turn as an admission event: reserve the remaining exposure of the owning turn under B's budgets, or return busy when a strict budget for B would pause.
  - Name this case explicitly among the overruns listed at L201.

### D5-06 · Meter cursors restart at every epoch change

Design: L183 ("same binding epoch and counter interval"), L186, L598; `meter_cursor` primary key includes `epoch` (L569–572).

- **Design fact:** the epoch advances on every rollback Arco applies (L103).
- **Consequence (inference):**
  - For Codex lifetime totals, the first turn after a rollback has no earlier verified total in the new epoch.
  - That turn is therefore quarantined and left unallocated, and a strict budget pauses.
  - Whether Codex resets its total on rollback is unverified.
- **Fix:** do one of the following:
  - Key cursors by (binding, stream, `counter_reset`) and record the epoch only on contributions.
  - Capture a trusted baseline at the epoch change, before the next dispatch.

### D5-07 · A remote-only user can be blocked by another device's held entries after a stop

Design: L348, L359, L421, L442.

- **Scenario:** a paired device stops the thread. Every runnable entry is held, including entries the desktop queued.
- **Why it blocks:** the paired device can't discard or release the desktop's entries, and every new send returns "Held messages are waiting".
- **Code fact:** in 1.0, interrupt clears the queue (`core/sessions.rs:1600-1612`), so the remote user can carry on.
- **Also missing:** no native notice tells paired clients that the entries are now held. The notice at L361 only covers blocked drains.
- **Fix:**
  - Let a device that may stop the thread also release, in order and without editing, holds whose only reason is `stopped`. Alternatively let it discard them, as 1.0 effectively did.
  - Publish the scoped native notice when a stop creates holds.
  - This is a trade-off in remote usability, not a data-safety defect.

### D5-08 · How certification maps to installed versions is undefined

Design: L84, L95, L103.

- **Gap:** "Runtime format and reader version" isn't mapped to installed runtime versions.
- **If certification is pinned to exact versions:** every ACP agent update leaves keyless anchors unverifiable until Arco re-certifies, because L84 requires a certified digest.
- **The opposite risk:** if a runtime upgrade changes how it generates keys, that satisfies "stable key proven absent" and advances the epoch for every binding.
- **Fix:**
  - Accept a same-position digest match, with the existing continuity checks, as verified even without certification. A match is strong evidence.
  - Require certification only before treating a mismatch as rewrite evidence.
  - Accept key absence as evidence only from the same runtime and reader version that verified the key.

### D5-09 · Contract clarifications

- **(a) Hold reasons.** Only `recovery`, `stopped`, `returned` and `routeConfirmationRequired` are named (L348, L373, L380, L405, L421). List the closed set of reason values and the release decision each one accepts.
- **(b) In-flight flag scope.** The per-binding in-flight flag and ACP "Freeze later writes until outcome" (L132, L349) don't say whether option changes, approval answers and interrupts are covered.
  - ACP proof arrives only at turn end. If option changes were covered, the mid-turn changes and priority access reductions that D4 allows would be blocked.
  - State that only prompt submissions and runtime attach, detach and restart are serialized.
- **(c) Stop racing a committed dispatch.** For "reconcile that attempt as potentially sent" (L421), say whether the stop sets the cancellation flag (interrupting the started turn, as the dispatching row at L386 does) or lets the turn run.
- **(d) "Source revision".** The value used to deduplicate rewrites (L103, `prefix_origin.source_revision`) is undefined. `history_since` exists only in memory. Use a durable value, for example the rollback operation ID or a digest of the first anchor that differs.
- **(e) Nit on L355.** `MAX_MESSAGE_BYTES` (`core/server.rs:46`) limits only inbound frames (`:187`, `:467`); outbound snapshots have no enforced limit. Using it as a conservative budget is fine; reword the sentence.

**Wrong or incomplete claims about current code:**
- L168, about where merging happens (D5-02).
- L355, about which direction the 32 MiB limit applies to (D5-09e).
- The L78 example about folded steering (D5-01).

Everything else I checked matches the code, including the D4 response's claims and the tracked-doc diffs:
- `cancelQueued`/`steerQueued` behavior (`core/sessions.rs:1555-1598`).
- Interrupt clearing the queue.
- Claude `prompt_blocks`.
- The order CPUI builds content in: text, then attachments, then file hints (`cpui/application.rs:2503-2516`).

## 5. Over-engineering and simplifications still open

1. **Accept digest matches without certification** (D5-08). Keep certification only for interpreting mismatches. This removes a lot of version-tracking work at runtime.
2. **Destination-scoped labels** add a target normalization path and a second index. Shipping global pins and exclusions only in 1.1 would be simpler.
3. **The external reset journal** could become a decision file inside the directory before the rename. Optional; the current choice is defensible.
4. **Provenance spans six tables.** It's justified by forks and rollback. Optionally fold `provenance_grant` into `provenance_from` as an interned grant set.
5. **Stop latency:** acknowledging a stop needs one synced commit. Since a restart already turns `queued` into held, the stop could acknowledge after the in-memory barrier. This is optional.

Hot paths stay incremental and bounded. An idle send still needs only one synced commit before the write. History bootstrap and prefix verification run in the background. Nothing in D4 blocks the UI thread.

## 6. What the revision gets right

- **Identity and imports:** the request digest, native anchor and transfer record are separate. The reader projections match the real ACP, Claude and Codex code. Handoff exclusion works by byte range, so merged replays don't break it.
- **Epochs:** an epoch advances only on positive evidence and is deduplicated. This removes D4-01's churn on every restart. The unchanged prefix carries coverage, labels and provenance; forks inherit provenance, and unknown lineage is restricted.
- **Labels:** stored durably with audit fields. Exclusions take priority over pins.
- **Stop:** it now applies between turns and is serialized with dispatch. A legacy stop targets the turn that is running when it reaches Core.
- **setOption:** back to 1.0 behavior when nothing conflicts. Access reductions take priority, and rollback can't silently widen access.
- **Holds and recovery:** hold reasons form a set, "Continue all" is narrowly limited, and late proof records coverage only once.
- **Tracked docs:** accurate, and they label proposed behavior as proposed.

## 7. What I could not check

- **Installed agent behavior** (no launches allowed):
  - the replay formats of ACP agents;
  - whether Claude keeps Arco's UUID in its JSONL, and how it stores user messages sent during a turn;
  - whether Codex item IDs stay stable across reads and upgrades, and what its counters do on rollback;
  - when a Claude `set_model` sent during a turn takes effect.
- **Upstream Codex protocol:** no network access.
- **Runtime and performance:** no builds or tests, so the performance remarks are static reasoning.
- **CPUI:** I didn't trace `timeline.rs` or `history_load.rs` rendering in depth.
- **Antigravity:** I traced only how it maps user content.
- **Applied effort of this review:** see section 1.
