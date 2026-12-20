The C2 verdict is **CHANGES REQUIRED**: 1 blocking, 11 major and 6 minor findings. Nothing was changed, built or run, and no subagents were used.

## 1. Identity evidence, design hash, worktree state

**Model ID in my system prompt** (quoted): "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."

**Raw output (Git Bash):**
```
$ claude --version
2.1.346 (Claude Code)
$ printenv CLAUDE_EFFORT
max
```

**What this confirms:**
- **Concrete model = Claude Opus 5.5:** confirmed as configured and sent, not as served. My system prompt states the concrete ID `claude-opus-5-5`, not the alias "opus". I also checked my own transcript (read-only): `[private transcript]` has 70 `api-request` entries. Every `"model"` field (213) is `claude-opus-5-5`. Its last timestamp was 2026-12-12T23:08:47Z, 9 s before `date -u`, so it is this live session. I cannot see which model the server actually ran.
- **Effort = max:** requested and sent, but not confirmed as applied. `CLAUDE_EFFORT=max`, and every `"effort"` field (214) in the transcript is `max`. Responses don't echo the effort, so the applied effort can't be observed.

**Design:** `sha256sum docs/conversation-takeover.md` = `574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3`, 629 lines. This matches the expected hash.

**Baseline:**
- HEAD is `d47a1dc2852aa2d6fee03e96546c2f3b40294087`.
- `git diff --stat`: 27 files, +1500/−69.
- Untracked `crates/arco-core/src/conversation.rs`: 2338 lines, SHA-256 `f063b3d8…f5c`.
- Untracked `crates/arco-proto/src/conversation.rs`: 223 lines, SHA-256 `652d3d40…e84`.
- All three hashes were identical at start and end.

**`git status --short`, identical at start and end:**
```
 M Cargo.lock
 M Cargo.toml
 M SECURITY.md
 M apps/desktop/src-tauri/tauri.conf.json
 M apps/web/package.json
 M apps/windows-cpui/Cargo.lock
 M apps/windows-cpui/Cargo.toml
 M apps/windows-cpui/src/application.rs
 M apps/windows-cpui/src/backend.rs
 M apps/windows-cpui/src/chat.rs
 M apps/windows-cpui/src/completions.rs
 M apps/windows-cpui/src/drafts.rs
 M crates/arco-agent-acp/src/lib.rs
 M crates/arco-agent-acp/src/session.rs
 M crates/arco-agent-api/src/lib.rs
 M crates/arco-agent-claude/src/lib.rs
 M crates/arco-agent-claude/src/session.rs
 M crates/arco-agent-codex/src/lib.rs
 M crates/arco-core/Cargo.toml
 M crates/arco-core/src/home.rs
 M crates/arco-core/src/lib.rs
 M crates/arco-core/src/server/rpc.rs
 M crates/arco-core/src/service.rs
 M crates/arco-core/src/sessions.rs
 M crates/arco-proto/src/lib.rs
 M docs/API.md
 M docs/agents/claude-notes.md
?? crates/arco-core/src/conversation.rs
?? crates/arco-proto/src/conversation.rs
?? docs/conversation-takeover.md
?? docs/evidence/conversation-takeover/
```

## 2. Verdict

**CHANGES REQUIRED.** 1 blocking (C2-01), 11 major (C2-02 to C2-12) and 6 minor (C2-13 to C2-18). Several C1 majors are still only partly resolved.

## 3. Recheck of C1 findings

| ID | Status | Evidence | Still missing |
|---|---|---|---|
| C1-01 | Resolved for the library | `crates/arco-core/Cargo.toml:25` enables `fallible_uint`. I checked that rusqlite 0.43.0 defines it (`Cargo.toml:115`; `to_sql.rs:276-282`). Every u64/usize bind and read in `conversation.rs` is now covered. | The test target has a new, different compile error (C2-01). |
| C1-02 | Partly resolved | Typed DTOs in `arco-proto/src/conversation.rs:5-198`. The closed `Phase` enum has a DB CHECK at `conversation.rs:136`. `Receipt{thread, op}` is built at `:1770-1793`. Budget pauses now return Busy (`:1109`, `:1528`, `:255`). | `Op.reasons` is always empty (`:1790`). "Target unavailable" is still `bad_request` (`:1035`). A repeated key returns `delivery_unknown` instead of the operation's disposition (`:943-948`, `:1534`). The CHECK isn't added to a migrated v0 table (`CREATE TABLE IF NOT EXISTS`, `:133`). **Deviation judgement:** the subset API is acceptable as a wire shape. It's not acceptable where missing release decisions, receipt lookup and durable hold reasons map to requirements 1.18 and 1.19 (see C2-06 and C2-11). |
| C1-03 | Partly resolved | One mutex-protected connection with 16 permits (`:44-51`, `:714-746`). `user_version` and `quick_check` on open (`:90-96`). In-memory membership set; unbound paths skip the ledger (`sessions.rs:1503`, `:1917`, `:2195`; `conversation.rs:1487`, `:1512`, `:1713`). Health and reset (`:621-688`). | No startup reconciliation (C2-11). The B membership write order corrupts the store on a crash or failed write (C2-05). Critical writes can fail on contention (C2-10). No marker, store ID or WAL; reset is not journaled. **Deviation judgement:** the different schema is acceptable, because a missing receipt still returns unknown. The ordering hazard and the missing reconciliation are not. |
| C1-04 | Partly resolved | (a) `submit_once` makes one call with no auth retry (`service.rs:1272-1295`). It is used for managed start, send and side questions (`sessions.rs:555-560`, `:1609-1616`, `:2212-2214`). The ACP -32000 retry is disabled through the task-local (`acp/session.rs:882-886`, captured before the reply callback at `:242`). (b) A local write becomes `possible`; `confirmed` only on TurnConfirmed (`conversation.rs:1575-1580`, `:1704`). (d) The native result is returned when bookkeeping fails (`:1227-1230`, `sessions.rs:1543`). (e) An unknown managed steer holds the queue (`sessions.rs:1810-1814`). | **ACP (declared open):** a correlated JSON-RPC error after the write never reaches the ledger (`acp/session.rs:545-602` only emits items). The takeover marks `possible`, switches the route (`conversation.rs:1191`, `:1199`) and the CPUI clears the draft (`application.rs:1789-1801`). This breaks requirement 1.18 for ACP and is **not acceptable**. **(c) partial:** the whole `agent.start` (launch, `session/new`, options) runs inside `submit_once`. Pre-send launch or auth failures therefore become `delivery_unknown` and freeze the route (`service.rs:1290-1293`; `conversation.rs:1164-1172`). New regressions: C2-09 and C2-06. |
| C1-05 | Partly resolved | The approval is now compared after the barrier (`conversation.rs:957-984`). The submit deadline is 86 400 s (`backend.rs:911`). Status polling and "Cancel pending takeover" call Core (`completions.rs:688-709`). Stop pauses the takeover instead of cancelling it (`sessions.rs:1865-1872`). A held A queue returns "Held messages are waiting" (`conversation.rs:966-971`). | For cross-tool takeovers the post-barrier digest check fails in the common case (C2-02). The reservation is in memory only and is lost on restart (C2-11). Later submissions get busy instead of queuing (`sessions.rs:1473-1476`). Resume also drains A's stopped queue to A (C2-12). There's no cancel control after the CPUI deadline (C2-16). |
| C1-06 | Partly resolved | ACP and Claude use per-turn TurnEnd usage; Codex uses cumulative differences with baselines and reset detection (`conversation.rs:1308-1472`). The model is recorded at admission (`:1529`, `:1112`). Usage shows `measured`, `estimated` and `reserved` separately (`:1832`, `:1855-1885`). | Reservations are never released for operations without counters (C2-03). FIFO matching shifts per-turn and per-model attribution (C2-04). The `allocation` table is written by a trigger (`:169-172`) and never read. |
| C1-07 | Resolved | `set_option` only admits managed threads (`sessions.rs:1917-1920`), and `admit_model_change` returns early for non-members (`conversation.rs:1487-1489`). | Its regression test in `sessions.rs:4618` doesn't compile (C2-01). The `conversation.rs:1964` test compiles. |
| C1-08 | Partly resolved | Coverage now uses per-section anchors (`:388-396`). They are promoted only on native confirmation (`:1705`). Edited or repeated sections aren't claimed (`:535-553`). Rollback invalidates coverage (`sessions.rs:2108`; `conversation.rs:1712-1723`). | Multi-hop still strips earlier handoffs, so a third agent never receives A's context (`:784`). Coverage of an edited representation isn't recorded, so it is re-offered. Only the newest 512 anchors are read (`:780`). The FIFO shift (C2-04) can promote anchors on the wrong turn. |
| C1-09 | Partly resolved | 192 items with bounds; multi-block user text; files, exit code, plans; "Assistant · unverified" (`:398-534`). Sensitive-text filter with length guard (`:329-349`). | "Decisions" are labelled by substring heuristics such as "must" or "不要" (`:438-440`), which the design forbids ("Do not … classify prose"). Exit codes are only read from `output.exitCode`, so Terminal exit codes are missed. There are no earliest goals beyond the window and no durable pins (declared). |
| C1-10 | Mostly resolved | Every cross-tool takeover requires explicit access review. Access is listed, the destination is rechecked at submit (`:1047-1064`), and a fresh session shows "permissions depend on agent defaults" (`:829-831`). | The effective permissions of a fresh destination are never read back before the prompt is written: launch and prompt are one `agent.start` call. Consent covers "unknown", which the design allows. |
| C1-11 | Not resolved (documented) | `SECURITY.md:58-60` and `API.md` now state the gap. `Core::start` still publishes at once (`sessions.rs:609-612`). | **Deviation judgement:** approvals stay with the owning native session, so no listed safety requirement breaks. Requirement 1.1 (one stable timeline) is still only partly met: the user is moved into B's native row and A's row refuses sends. |
| C1-12 | Partly resolved | A deleted destination becomes a gap and a fresh start (`:193-201`, `:799-801`, `:1176-1178`). | A member that can't resume still blocks switching back (`ensure_idle` `:1296`). The reverse case is new and worse: deleting the active member locks every other member (C2-08). |
| C1-13 | Partly resolved | Σ panel for enrolment, limits and period reset (`completions.rs:857-940`; `conversation.rs:1747-1768`). Warning latched per period (`:1594-1603`, `:1868-1869`). Smart tier 4 000–8 000 (`application.rs:2671-2682`). | Reset keeps every unsettled reservation, including the permanent ones (C2-03). No model-budget view or reset. `setBudget` needs the active member to be idle (`:1750`, `:1755`). |
| C1-14 | Partly resolved | The desktop (`"local"`) manages all entries (`sessions.rs:1731-1743`, `:1768-1778`). Stopped holds can be resumed (`:1840-1857`). | Non-stop holds can't be resumed and block every send (C2-07). Busy texts are still partly generic. |
| C1-15 | Mostly resolved | `API.md` "1.1 desktop conversation methods" and `SECURITY.md` match the code. `implementation.md` is reframed as history. | `API.md:57` (held queue resumes on the next send) and `API.md:61` (stop clears the queue) are wrong for managed threads (C2-18). |
| C1-16 | Resolved (account caveat declared) | Models listed after files; undo; failed catalogue releases; failed preview cleared; smart check (`completions.rs:226-243`, `:324-347`, `:463-500`; `application.rs:2112-2124`, `:2344-2353`). | The account is still a plan label (declared). |
| C1-17 | Resolved | Leading slash command means no handoff (`conversation.rs:351-359`, `:832-839`, `:989`). File handling is delegated to adapter encoders (`:1080-1084`). | Native slash and file fixtures are still to be run (declared). |
| C1-18 | Resolved | No CR characters in any changed file. Module declarations moved. `git diff --check` is clean. | 98 lines over 100 characters remain (embedded SQL). Clippy not run. |

## 4. New findings

### C2-01 · Blocking · The arco-core test target does not compile
- **Where:** `crates/arco-core/src/sessions.rs:4618-4626`, against the signature at `crates/arco-core/src/conversation.rs:1475-1479`.
- **Trigger:** `cargo test -p arco-core`, `cargo clippy --all-targets`, or any test build.
- **Code fact:** the signature is `admit_model_change(self: &Arc<Self>, s: ThreadOpenResult, change: &ThreadSetOptionParams)`. The test passes a `ThreadSetOptionParams { … }` value instead. That is error E0308, and Rust doesn't auto-borrow function arguments. The other two call sites pass `&` (`conversation.rs:1991`, `:1994`; `sessions.rs:1918`). I found no other static compile errors in the library or tests. I checked field sets, the tokio `rt` feature for `task_local!`, rusqlite APIs, edition-2021 disjoint closure captures, and let-chains (CPUI only, edition 2024).
- **Consequence:** the whole arco-core unit-test binary fails to build. That includes every 1.0 test in the crate and the claimed regression evidence for C1-03, C1-04 and C1-07 (`unbound_threads_ignore_a_damaged_ledger_and_managed_auth_is_single_shot`).
- **Fix:** pass `&ThreadSetOptionParams { … }`.
- **Verification gap:** `cargo test --locked -p arco-core --features codex,claude,acp` was not run.

### C2-02 · Major · A cross-tool reservation across a running source turn fails at the post-barrier check
- **Where:**
  - `conversation.rs:950-984`: gate, wait, then `prepare_route` and the approval comparison.
  - `:832-836`, `:844`, `:847-860`: the digest covers the extracted `text`, `omissions` and `available`.
  - `application.rs:2344-2353`: the CPUI clears the preview on error.
  - `sessions.rs:1473-1476`: sends get busy while the gate is held.
- **Trigger:** A is running. The user previews and approves a cross-tool takeover, which then waits for A.
- **Code facts:** the digest includes the extracted handoff `text`, built from A's last 192 items. A's turn adds candidate items: the final non-streaming `AgentMessage` (rank 4), Edit/Execute/failed tool calls (rank 1), and a non-EndTurn `TurnEnd` (rank 1). After the barrier, `prepare_route` re-extracts and `p.approval != preview.digest` returns busy. The CPUI then clears `preview`, `allow_*` and `approved`.
- **Inference:** unless A's turn produces only skipped kinds (Read, Search, Think) and no assistant text that fits, the comparison fails. Same-tool changes mostly survive, because their text is empty and `available` is usually capped by the allowance.
- **Consequence:** the main cross-tool reservation can't complete without a second round of preview and approval. The reservation also releases A's gate on failure, so it reserves nothing. There's no deferred review panel or notification (design: "Defer final review until the barrier releases … bind approval to settled sequence"). Requirement 1.14 is unmet for cross-tool switches.
- **Fix:**
  - Keep the reservation as a durable queued operation.
  - When the barrier releases, compute a fresh preview and raise a deferred-review state (status phase plus notice), instead of failing.
  - Or bind the approval to stable inputs (target, permissions, draft digest) and show a delta of new source content for confirmation.
  - Queue later sends behind the switch instead of returning busy.
- **Verification gap:** a V4 case where A runs a turn with tool calls and a final message while a cross-tool takeover waits. Assert that the takeover reaches a review state and then dispatches once.

### C2-03 · Major · Reservations are never released for operations without token counters; reset doesn't clear them
- **Where:**
  - `conversation.rs:1531-1533`: side questions are inserted as `possible` with no `awaiting` row.
  - `:1402-1407`: a TurnEnd without usage, or with only occupancy, is skipped.
  - `:1459-1469`: settlement only happens when input and output are both present.
  - `:1618`: acknowledge keeps `estimate` and `reserved`.
  - `:221-225`, `:1762-1764`: `spent = exposure − baseline`, and the baseline sums only `settled` rows.
  - `sessions.rs:2195-2218`: the side-question path.
  - `acp/session.rs:1536-1556`: ACP usage often carries only `used` and `size`.
  - Test `conversation.rs:2144` asserts that the side reservation stays outstanding.
- **Trigger:** any of these on a managed conversation:
  - a side question;
  - an ACP turn without `inputTokens`/`outputTokens`;
  - a cancelled or errored turn without usage;
  - an acknowledged unknown;
  - a `queued` operation orphaned by restart or detach (`sessions.rs:2360`).
- **Code facts:** these rows keep `estimate + 1024` in `route.exposure` and `model_budget.exposure` through the triggers (`:140-149`). No code path ever zeroes or settles them. `set_policy(reset)` baselines only settled estimates.
- **Inference:** each such operation adds about `(context + input + 64) × 3 + 1024`, roughly 300k tokens at a 100k context. A conversation or model limit therefore pauses permanently after a few side questions or ACP turns. The only remedy is raising or removing the limit. The displayed "exposure" and `estimated`/`reserved` grow without bound.
- **Consequence:** requirements 3.1, 3.4 and 3.6 (wrong accounting, spurious pauses). It contradicts the design's "Replace the hold with measured or visible provisional cost at settlement" and "convert … to a provisional charge once".
- **Fix:**
  - Settle side questions on completion: measured if available, otherwise convert to a labelled provisional amount or release.
  - On any terminal TurnEnd without counters, replace the reservation with an explicit unmeasured or provisional contribution.
  - On acknowledge, convert once and flag it.
  - Compute the reset baseline from total exposure, keeping only open in-flight reservations.
  - Reconcile orphaned `queued` rows at startup.
- **Verification gap:** V7 cases with an ACP agent reporting only occupancy, a side question, a cancelled Claude turn, and reset-after-pause.

### C2-04 · Major · FIFO turn matching shifts per-turn and per-model attribution
- **Where:**
  - `conversation.rs:1418-1427` (observe) and `:1694-1700` (native_confirmation): pick the oldest `awaiting` row with `first <= ordinal`.
  - `:1537-1540`: every non-side admission inserts an `awaiting` row.
  - `sessions.rs:1567-1576`, `:1588`: a managed send with explicit steer, or with no mode from a paired client, steers into the running turn when the queue is empty.
- **Triggers:**
  1. A turn ends without usage and without TurnConfirmed (stop, error). Its `awaiting` row is never consumed (`:1402-1407` skip before selection).
  2. A managed steer creates its own operation and `awaiting` row but no own turn.
  3. A dropped `native_confirmation` (C2-10) followed by several turns.
- **Code fact:** the next TurnEnd or TurnConfirmed is attached to the older operation. That operation is settled with the newer turn's usage, its `model` and its anchors. The newer operation stays `possible` and takes the following turn. The shift persists for the rest of the conversation.
- **Inference:** steering into a managed Claude turn is reachable through the CPUI `runningSendMode=steer` preference (`chat.rs:1250-1255`) and through paired clients that omit `mode` (`sessions.rs:1557-1562`).
- **Consequence:** per-turn and per-model attribution is wrong whenever the model changed between operations (requirements 3.1 and 3.3). Each steer over-reserves a full `3×context` (design: `ceil((U+M)×K)+O_steer` attached to the owning turn). Coverage anchors can be promoted on another turn.
- **Fix:**
  - Close or consume the `awaiting` row on any TurnEnd for its turn, with or without usage.
  - Bind operations to native turn identities where available (Codex turn ID, Claude user UUID, ACP turn).
  - Treat managed steers as increments on the owning attempt, or queue them as the design requires when accounting is ambiguous.
- **Verification gap:** V7 fixtures: stopped turn followed by two normal turns; steer during a turn; model change between turns. Compare against an independent ledger.

### C2-05 · Major · A failed or crashed final takeover write strands the destination and forces a global reset on restart
- **Where:**
  - `conversation.rs:1152-1156`: B is written to the state file first.
  - `:1173-1201`: SQLite member insert at `:1179`, inside the final transaction.
  - `:1227-1229`: failure is only logged.
  - `:66-68`: on open, the store is marked damaged when the state-file set ⊄ SQLite members.
  - `:1522`: `admit_native` requires the SQLite member row.
  - `:1831`: the Σ unlock filters by `source`.
- **Trigger:** native start or resume to B succeeds. Then the final `self.ledger(...)` fails (permit exhaustion, I/O error, store marked damaged) or Core crashes before it commits.
- **Code facts:**
  - The operation stays `dispatching`, so every member's managed sends get busy.
  - B is "managed" in memory and in the state file but has no SQLite member row, so every send to B gets busy (`:1522`).
  - The unknown-delivery unlock appears only on A's Σ panel (operation `source = A`). After unlocking, the route stays A although B received the prompt.
  - On the next start, `Ledger::open` sets `damaged` because state ⊄ SQLite. That blocks every managed conversation until the destructive archive and reset.
- **Consequence:** a stuck state with no in-process exit for B, and a disproportionate global recovery (requirement 1.19). It also contradicts "Persist receipt and operation atomically" and "after commit the database wins".
- **Fix:**
  - Write SQLite first: record the intended destination binding durably in the dispatch transaction, or insert the member before `remember_member`.
  - Add B to the state file only after the SQLite commit.
  - Retry or await the post-write transaction (see C2-10).
  - At startup, reconcile state-only members against `operation` rows instead of declaring the whole store damaged.
- **Verification gap:** V5 fault injection: kill between `start_with_delivery` returning and the final commit; force the final ledger call to fail; check restart health and B usability.

### C2-06 · Major · An unknown outcome has no late-proof reconciliation, and acknowledging silently restores the old route for plain sends
- **Where:**
  - `conversation.rs:1175-1183`: the `awaiting` row exists only when a target is known.
  - `:1199`: unknown when there is no target.
  - `:1694-1697`, `:1704`: confirmation promotes only `possible`.
  - `:1608-1624`: acknowledge sets `superseded` and leaves the route unchanged.
  - `completions.rs:893-905`.
- **Trigger:** a takeover's native call returns `delivery_unknown` (auth after write, transport, or a mapped internal error), but B actually ran the turn.
- **Code facts:** B's later TurnConfirmed can't promote anything, because there is no `awaiting` row and the operation isn't `possible`. "I checked history · unlock without resending" sets `superseded` and leaves `route.active = A`. Plain `threads.send` to A from paired devices, or from the desktop after "× Cancel takeover", then goes to A's old model. That happens even though B accepted the takeover. There is no "Send again (may duplicate)" confirmation and no explicit route choice for dependents.
- **Consequence:** wrong routing after recovery (requirement 1.18, "never silently send to the old model"). The usage and coverage of the accepted turn are lost, so context can be re-injected later. This contradicts the design rows `unknown → possible` (explicit route choice) and `dispatching or unknown | Proof → confirmed`.
- **Fix:**
  - Insert the pending destination and `awaiting` evidence before dispatch.
  - Let a late TurnConfirmed or native echo move `unknown`/`superseded` to `confirmed` without overriding a newer route.
  - On acknowledge, require an explicit route choice (A or B) and offer a separate send-again with duplicate-risk confirmation.
- **Verification gap:** V5 "late proof" and "both unknown-delivery exits", using a fake that confirms after returning `delivery_unknown`.

### C2-07 · Major · Held managed queues can't be resumed and block every send
- **Where:**
  - `sessions.rs:1506-1511`: sends refused while held.
  - `:1840-1857`: `resume_stopped` accepts only stop holds or a paused takeover.
  - Holds without stop are set at:
    - `:1262`: the session closed.
    - `:1680-1684`: `queued_transition` failed, for example on budget, contention or a terminal operation.
    - `:1702-1709`: a send error.
    - `:1810-1814`: an unknown steer.
  - `:1803-1817`: a rejected steer leaves the entry queued while its operation is terminal.
  - `conversation.rs:1727-1728` and `completions.rs:887`: the Σ panel offers "Resume stopped messages" for any hold, and Core rejects it.
  - `API.md:57` documents "stays queued until the next send, which sends it first".
- **Trigger:** on a managed thread with queued input: an adapter crash or exit, a transient send error, a budget pause at drain, a ledger error at drain, or a steer the adapter rejects after the pre-check.
- **Code facts:**
  - New sends get "Held messages are waiting". `conversations.resume` returns "Only stopped messages can be resumed".
  - A steer rejected with BadRequest or Busy sets its operation to `rejected` (`conversation.rs:1579`) and leaves the entry queued. The later drain's `queued_transition` can never move it (`WHERE phase='queued'`), so the queue is held again.
  - The only exit is to discard or edit each entry. Re-sending edited entries loses FIFO order.
- **Consequence:** the documented 1.0 behaviour (the next send releases the hold) regresses for managed threads. There's no explicit continue for recovery holds (amendment 9), and messages can become undeliverable.
- **Fix:**
  - Keep the hold reason as a set: stopped, failed, budget, recovery.
  - Let `conversations.resume` (and an owner-scoped paired action) release failed and recovery holds after rechecking admission.
  - Leave a failed steer's operation `queued`, or re-admit the entry.
  - Align the Σ button with what Core accepts, and update `API.md:57`.
- **Verification gap:** V4: crash with queued entries; budget pause at drain; rejected steer race. Assert resumability and order.

### C2-08 · Major · Deleting or losing the active member permanently locks the remaining members
- **Where:**
  - `service.rs:1814-1819`: a deleted thread returns `not_found`.
  - `conversation.rs:790-792`: only the active member may take over.
  - `:1526`: other members get "Inactive conversation member".
  - `:1755`: `setBudget` needs the active member.
  - `:1296`: a non-resumable member is busy.
  - `:626-632`: the reset challenge is issued only when the store is damaged.
  - `sidebar.rs:500`: the CPUI offers delete but no undelete.
- **Trigger:** the user deletes the active member B from the sidebar (`setDeleted` only refuses while running). Or B's native session becomes unresumable (files removed, agent uninstalled).
- **Code facts:**
  - A gets busy for sends, model changes and side questions.
  - A takeover from A is refused because A isn't active.
  - B can't be opened, so no takeover from B either.
  - Reset is unreachable while the store is healthy.
- **Consequence:** a stuck state with no exit. A pre-existing native thread A becomes unusable. The design wants the tombstone to be explicit and an explicit retarget to be possible.
- **Fix:**
  - When the active member is tombstoned or unresumable, allow an explicit takeover or route selection from any remaining member. Or detach the conversation on deletion, after confirmation.
  - Offer an explicit "unbind conversation" in the Σ panel.
- **Verification gap:** a unit test that deletes the active member and then sends from the former member and takes over from it.

### C2-09 · Major · `resume_target` rolls the destination's model back after an ambiguous send; a restore error can reclassify the takeover as rejected
- **Where:** `conversation.rs:1269-1284` (`if let Err(e) = sent { if changed { apply_option(old).await? } return Err(e) }`), `:1164-1172`, `:1196-1199`; `service.rs:1285-1294`.
- **Trigger:** a resumed destination whose model was changed, where `send_inner` returns `delivery_unknown`. `submit_once` maps auth-after-write, transport and internal errors after the write to `delivery_unknown`.
- **Code facts:**
  - The code switches B back to the old model while the prompt may already be executing.
  - If the restore fails, `?` returns the restore error and the original `delivery_unknown` is lost. With codes BadRequest, Busy, NotResumable or AgentUnavailable the takeover is recorded as `rejected`: reservation zeroed, route unchanged.
  - The CPUI then keeps an editable draft with no recovery (`application.rs:2356-2360`), so the user can resend.
- **Inference:** a Claude `set_model` mid-turn can move the rest of the delivered turn to the old model.
- **Consequence:**
  - The delivered turn can continue on the old model (requirement 1.18).
  - A possibly delivered prompt can be recorded as rejected, which invites a duplicate send ("never sends twice").
  - It contradicts "No rollback on silence".
- **Fix:** on `delivery_unknown`, don't restore; keep the operation unknown and keep the route frozen. Restore only on proven non-delivery, and never let a restore error replace the original outcome.
- **Verification gap:** a fake session returning `delivery_unknown` after accepting, with a restore that fails. Assert the phase is unknown and the model is unchanged.

### C2-10 · Major · Post-write bookkeeping uses a non-blocking 16-permit try-acquire and is dropped under contention
- **Where:**
  - `conversation.rs:719-724`: `try_acquire_owned` returns busy at once.
  - Callers whose failure is only logged or turned into a hold:
    - `sessions.rs:1533-1544`: `settle_native`.
    - `sessions.rs:1146-1151`: `native_confirmation`.
    - `sessions.rs:1675-1685`: drain `queued_transition` (holds the queue).
    - `conversation.rs:1173-1229`: final takeover record.
- **Trigger:** 16 ledger calls in flight. Every call holds a permit while it waits for the single connection mutex. With `busy_timeout` at 2 s, one stalled transaction (antivirus, slow FULL sync) lets calls pile up.
- **Code fact:** nothing retries or reconciles a dropped write.
- **Consequences:**
  - A successful send stays `dispatching` and freezes the conversation with a generic busy, so the user has to "unlock".
  - Dropped confirmations leave operations unconfirmed. Reservations leak (C2-03) and handoff coverage isn't recorded, so the context is injected again next time.
  - Drains hold the queue (C2-07).
- **Inference:** the probability is unmeasured and is lower than the other triggers.
- **Fix:**
  - Await permits for post-write settlement and confirmation, keeping fail-fast only for new admissions, and reserve settlement capacity.
  - Persist pending settlements so a background task reconciles them.
- **Verification gap:** stall the connection mutex for 2–3 s while several managed turns finish; assert no stuck `dispatching` rows and no lost confirmations.

### C2-11 · Major · No startup reconciliation; managed queued input is lost on restart while its reservations remain
- **Where:**
  - `conversation.rs:54-82`: open only loads membership.
  - `sessions.rs:124-134`: `queue`, `queue_ops`, `queue_owners`, `queue_held` and `queue_stopped` live only in memory.
  - `conversation.rs:23-28`, `:953`: the reservation is an in-memory byte.
  - `rpc.rs:436-458`: status reads that byte.
- **Trigger:** restart (crash, update, quit) with:
  - a `queued` managed operation;
  - a `dispatching` row;
  - a paused or waiting takeover;
  - turns that completed while Core was down.
- **Code facts:**
  - No code converts `dispatching` to `unknown` or `queued` to a held state.
  - Queued message content isn't persisted, so it's gone. The `queued` row keeps its reservation forever (C2-03).
  - A `dispatching` row freezes the conversation behind a generic busy. The unlock appears only on the source member's Σ panel.
  - A waiting takeover disappears without a record.
- **Consequence:** requirement 1.19 is unmet. The design's restart table (Appendix B) isn't implemented: it requires rebuilding holds and exposure before enabling writes.
- **Fix:**
  - Run a startup pass before serving managed writes: `dispatching` to `unknown` with a visible reason; `queued` to held (recovery) or released.
  - Persist enough payload, or the draft link, for queued entries to be continued.
  - Persist the takeover reservation as a `queued` operation.
- **Verification gap:** V5 kill-and-restart at each phase.

### C2-12 · Major · Resuming a paused takeover also releases A's stopped queue and delivers it to A
- **Where:** `sessions.rs:1840-1857` (the CAS 2→1 and the unstop are coupled, then `send_queued()` runs); `completions.rs:703-705`, `:887-891`; design `docs/conversation-takeover.md:348` (rule 4).
- **Trigger:** A is running with queued messages, a takeover waits, the user stops A (takeover paused, A's queue stopped), then clicks "Resume paused takeover".
- **Code fact:** the single action unholds A's queue and drains it to A. A runs the held turns before the switch proceeds.
- **Consequence:**
  - Messages the user stopped are sent to the old model without a separate decision.
  - It costs tokens and delays the switch.
  - It contradicts rule 4: stop-then-switch must park unsent A entries as editable holds ("No automatic delivery to A").
- **Fix:**
  - Separate "resume takeover" from "resume held messages".
  - On stop-then-switch, park A's entries as returned holds behind B, requiring an explicit return to draft or resend.
- **Verification gap:** V4 "Stop with queued A prompts returns editable holds … No post-stop A send."

### C2-13 · Minor · The in-memory `Timeline.managed` flag survives a ledger reset
- **Where:** `sessions.rs:1500-1502`, `:1519`, `:1570-1571`, `:1609-1616`, `:1884`; `conversation.rs:678-679`.
- **Trigger:** `conversations.recover` while formerly managed threads stay loaded.
- **Code fact:** those threads, now unbound, keep managed behaviour until they're evicted:
  - single-shot auth (no retry);
  - explicit steer becomes a queue entry;
  - stop holds the queue instead of clearing it.
- **Consequence:** a deviation from "keep unbound native behaviour".
- **Fix:** derive `managed` from `managed_thread()` at each use, or clear the flags in `recover_ledger`.

### C2-14 · Minor · Phase and receipt semantics differ from the closed enum's meaning
- **Where:** `conversation.rs:1575-1580` (`possible` = local write), `:1618` (`superseded` = acknowledged), `:936-948`, `:1790`; `rpc.rs:451-456` (no reservation reported as `Unknown`).
- **Code facts:**
  - The token vocabulary is closed but reused with different meanings. `held` is never persisted.
  - Retrying a rejected or cancelled takeover returns `delivery_unknown`, and so does a digest conflict under the same key.
  - `conversations.status` reports idle as `unknown`.
- **Consequence:** clients that follow Appendix B misread state, and definite non-delivery is shown as unknown. Partly documented in `API.md`.
- **Fix:** return the stored disposition and a distinct conflict error. Use a separate idle or "none" status. Persist holds with reasons.

### C2-15 · Minor · `acknowledgeUnknown` can supersede an in-flight drain or steer
- **Where:** `conversation.rs:1608-1624` (gate only, no `operations` lock), `:1831` (`dispatching` shown as "Delivery unknown"); `sessions.rs:1652-1690` (drain and steer don't take the gate).
- **Trigger:** the Σ panel is open while a queued entry is draining. The user clicks unlock in the window between `queued_transition` and the status flip in `send_now`.
- **Code fact:** the operation becomes `superseded`. `settle_native` then fails (`WHERE phase='dispatching'`) and the confirmation can't match it.
- **Consequence:** lost bookkeeping and FIFO drift.
- **Fix:** take `operations` in acknowledge, and show only `unknown` (not `dispatching`) as unlockable.

### C2-16 · Minor · After the CPUI deadline, the Core takeover keeps waiting with no cancel control
- **Where:** `backend.rs:911`, `:918-921`; `application.rs:2346`; `completions.rs:688-709`; `conversation.rs:957-979`.
- **Trigger:** the wait exceeds 24 h, or the pending entry is otherwise lost.
- **Code fact:** the CPUI drops `pending_sends`, so the "Cancel pending takeover" button disappears. Core has no timeout and keeps A's gate, so A refuses sends. Stop only pauses the takeover (`sessions.rs:1865-1872`).
- **Consequence:** A stays gated with no cancel path except a restart.
- **Fix:** add a Core-side deadline, and keep a cancel action available whenever the reservation byte is non-zero.

### C2-17 · Minor · Unbounded or heavy work inside the global ledger lock
- **Where:** `conversation.rs:295-327` runs inside the ledger closure at `:768-788`. The `operation` table is never compacted. `:1527` and `:1832` scan the operations of the whole conversation.
- **Inference:** the worst case is items × up to 96 prefixes × prefix bytes of JSON-encode plus SHA-256, for destinations that received many handoffs. That work blocks every ledger call. Per-send scans grow with history.
- **Fix:** index or remember handoff anchors per item, compact terminal rows, and add an index on `(root, phase)`.

### C2-18 · Minor · Documentation and hygiene
- `API.md:57` and `:61` describe 1.0 held-queue and stop behaviour that doesn't hold for managed threads.
- The `allocation` table (`conversation.rs:169-172`) is dead data.
- 98 lines exceed 100 characters.
- WAL, marker and store ID are absent (declared).

**Areas examined with no findings:**
- Lock order. All `route_gate` acquisitions are `try_*`. The order observed is `route_gate → operations → state → members`, plus `operations → permit → connection`, plus `connection → home state → members` only in `recover_ledger`. I found no cycle and no deadlock.
- Concurrent takeovers. Two takeovers from the same source get busy, and only the active member can take over. Desktop-only enforcement holds for every `conversations.*` arm (`rpc.rs:398-499`).
- Pending approvals. They stay with the owning native session. The wait includes pending requests (`sessions.rs:2783-2788`). No cross-routing.
- Receipts. Uniqueness and `recoverOnly` never replay: `:916-948`, `:1531-1534`, `rpc.rs:504-515`.
- Single submission. ACP's retry decision is captured before the reply callback (`acp/session.rs:242`), and `agent.start` sends inside the scoped future (`acp/lib.rs:878`).
- Same-tool takeover gate scoping, and TOCTOU between CPUI preview and submit (the intent is compared at `application.rs:2690-2692` and the digest is recomputed in Core).
- Membership-set and state-file consistency for A's first bind and for `setBudget`: SQLite is written first.
- Version metadata and `PROTOCOL_VERSION` are unchanged.

## 5. State machine as implemented

Durable `operation.phase` transitions:

```mermaid
stateDiagram-v2
    [*] --> dispatching: takeover admission (desktop) / admit_native (any client)
    [*] --> possible: admit_native side question (never terminal)
    dispatching --> queued: settle_native, entry enqueued natively
    dispatching --> possible: native call Ok (takeover also switches route)
    dispatching --> unknown: delivery_unknown
    dispatching --> rejected: other error
    dispatching --> cancelled: takeover cancelled before dispatch
    queued --> dispatching: queued_transition (drain or steer, event loop or client)
    queued --> cancelled: cancelQueued / editQueued
    possible --> confirmed: native_confirmation on TurnConfirmed (event loop, FIFO)
    possible --> settled: observe, TurnEnd with input+output
    confirmed --> settled: observe
    dispatching --> superseded: acknowledgeUnknown (desktop, needs idle)
    unknown --> superseded: acknowledgeUnknown
```

In-memory reservation byte (per native thread): 0 idle → 1 waiting (reported as `queued`) → 2 paused by stop (`held`) → 1 on resume → 3 after the CAS (`dispatching`) → 0 on drop.

Missing or unsafe transitions:
- No restart transitions (`dispatching→unknown`, `queued→held`) (C2-11).
- `held` is never written to the database.
- No `unknown→confirmed` or `unknown→rejected` (late proof, definite non-execution) (C2-06).
- `possible` and `confirmed` never reach a terminal state without counters, and side `possible` never does (C2-03).
- `superseded` keeps its exposure.
- Takeover final and failure updates have no phase guard (`:1121`, `:1199`). That is safe today only because A's gate is held.
- Acknowledging a live `dispatching` drain or steer (C2-15).
- Restore after an ambiguous send (C2-09).
- Resume of a paused takeover drains A (C2-12).

## 6. Claims in `c1-response.md` that are wrong or overstated

- **C1-03 and C1-04:** "`unbound_threads_ignore_a_damaged_ledger_and_managed_auth_is_single_shot` exercises a corrupt file" and "The fake auth case asserts one invocation". That test function doesn't compile (C2-01), so it can't provide evidence.
- **C1-04:** "Settlement failures log reconciliation needs". True, but nothing ever reconciles them (C2-10, C2-11). The response doesn't mention the restore after `delivery_unknown` (C2-09). "Unknown" has no late-proof path (C2-06).
- **C1-05:** "Final preview comparison follows the idle barrier" is true, but for cross-tool takeovers it fails in the common case (C2-02). "Resume and cancel are separate" understates the problem: resume also releases A's stopped queue to A (C2-12).
- **C1-06:** "Exclude side reservations from matching". They are excluded, and also never settled or released (C2-03). The cited test asserts the leftover reservation. "Track … original allocations": the `allocation` table is never read.
- **C1-14:** "paused queue resume" covers only stop holds. Failure and recovery holds can't be resumed and block sends (C2-07).
- **C1-03:** "a fallback membership list in the Arco state file". The takeover writes B there before SQLite, which turns a crash or failed write into a global "damaged" store (C2-05).
- **C1-12:** "Replace the deleted binding". The inverse case strands the other members (C2-08).

## 7. What the change gets right

- The library compile blocker is fixed. Unbound threads never touch the ledger. C1-07 is fixed.
- There is one submission per managed start, send and side question, with no auth retry. ACP's internal -32000 retry is suppressed correctly.
- The `dispatching` mark is committed before the write. The receipt is unique, `recoverOnly` never replays, and the unique index allows one in-flight operation per conversation. The native result is returned even when bookkeeping fails.
- A waiting takeover is cancellable from the CPUI, stop pauses it, and the deadline is 24 h.
- All `conversations.*` methods are desktop-only. Protocol and bindings are unchanged.
- The handoff is a separate first block, with a slash-command guard and adapter-encoder validation. Prefix stripping is digest-authenticated and safe on UTF-8 boundaries.
- Coverage anchors are promoted only on native confirmation. Edited or repeated sections aren't over-claimed, and rollback invalidates coverage conservatively.
- DTOs are typed, and the closed `Phase` enum has a CHECK on fresh stores.
- A damaged store is detected, with a challenge-gated archive and reset.
- Codex accounting uses baselines and reset detection. ACP and Claude use per-turn endpoints. Measured, estimated and reserved amounts are shown separately.

## 8. What I could not check

- **Compilation and tests:** no build, test, clippy or rustfmt run (forbidden; no build host). The compile assessment is static. I couldn't check feature-unification side effects of `fallible_uint` on other rusqlite users, or CPUI borrow checking inside UI closures.
- **Live adapter semantics (C2-03 and C2-04 depend on them):**
  - whether cancelled Claude or Codex turns carry usage;
  - which ACP agents report token counters;
  - Codex total semantics after resume;
  - Claude `set_model` behaviour mid-turn.
- **Timing (C2-10):** real contention and SQLite FULL-sync latency on Windows, and therefore how likely permit exhaustion is.
- **UI and performance:** rendered frames, OS input, the recovery dialog flow and performance were not checked.
- **Applied model and effort:** the server-side model and effort can't be observed (see section 1).