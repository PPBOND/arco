# C3 code review: Arco 1.1.0 conversation takeover

**Verdict: CHANGES REQUIRED.** There are 1 blocking, 6 major and 12 minor new findings, and some major C1 items are still open.

The blocker is that the Windows CPUI crate no longer compiles. The fix for C2-02 put code in the wrong match arm: it uses `method` and `params`, which are not bound there. The `arco-desktop` entry depends on that crate, so the Windows product does not build either.

I changed no files and built, ran and delegated nothing.

## 1. Identity evidence, design hash, worktree state

**Model ID in my system prompt** (quoted): "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."

**Raw output (Git Bash):**
```
$ claude --version
2.1.346 (Claude Code)
$ printenv CLAUDE_EFFORT
max
```

**What I can and cannot confirm:**
- **Model = Claude Opus 5.5:** confirmed as configured and sent, not as served. The system prompt names the concrete ID `claude-opus-5-5`.
  - I also read my own transcript (session `[private session]`, read-only). It has 95 `api-request` entries, and every one carries `"model":"claude-opus-5-5"`.
  - The last entry is at 2026-12-13T00:10:37Z, the same second as `date -u`, so this is the live session.
  - I cannot see which model the server actually ran.
- **Effort = max:** requested and sent, not confirmed as applied. `CLAUDE_EFFORT=max`, and all 95 requests carry `"effort":"max"`. Responses do not echo the effort.

**Design:** `sha256sum docs/conversation-takeover.md` = `574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3`, 629 lines. This matches the expected hash.

**Baseline:**
- HEAD is `d47a1dc2852aa2d6fee03e96546c2f3b40294087`.
- `git diff --stat`: 27 files, +1839/−76.
- `git diff --binary | sha256sum` = `82d2c131…843ded6`.
- Untracked `crates/arco-core/src/conversation.rs`: 3831 lines, SHA-256 `d66956e2…2e302e20`.
- Untracked `crates/arco-proto/src/conversation.rs`: 234 lines, SHA-256 `67522259…3e19e2`.
- All of these values were identical at start (23:39Z) and end (00:12Z).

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

**CHANGES REQUIRED**
- **Blocking:** C3-01.
- **Major:** C3-02, C3-03, C3-04, C3-05, C3-06, C3-09.
- **Minor:** C3-07, C3-08 and C3-10 to C3-19.
- **Open from earlier rounds:**
  - C1-08: in a chain A→B→C, C never receives A's content.
  - C1-10: a new destination session starts with agent default permissions that the review never shows.
  - C1-04 (c): launch and sign-in failures before the prompt is written are still recorded as `unknown`.

## 3. Recheck of earlier findings

All line numbers are in this worktree. `conversation.rs` means `crates/arco-core/src/conversation.rs` unless stated otherwise.

### C2 findings

| ID | Status | Evidence | Still missing |
|---|---|---|---|
| C2-01 | Resolved (static) | `sessions.rs:4687-4694` now passes `&ThreadSetOptionParams` (signature `conversation.rs:2081-2085`). | Nothing compiled. The CPUI crate now fails to compile for a different reason (C3-01). |
| C2-02 | Partly resolved; CPUI part regressed | Core: `preview` waits before extracting (`conversation.rs:1156-1171`). Submit waits again, recomputes and compares the approval digest (`:1235-1249`). CPUI: the "fresh review" code sits in the `Pending::EditQueue` arm (`application.rs:2347-2370`) and cannot compile (C3-01). Even if it compiled it would never run, because submits are tracked as `Pending::Sent` (`:2765-2777`). That arm only clears the preview (`:2380-2391`). | The source thread's route lock (the reservation) is released when `preview` returns (`:1158`, end of scope), so nothing is held between preview and approval. Other sends still get busy during the wait (`sessions.rs:1472-1476`). There is no deferred-review notice. |
| C2-03 | Mostly resolved | Side questions settle (`settle_side`, `:2298-2311`, called at `sessions.rs:2280`). Any matched turn end releases the reserve (`:1878-1886`). Acknowledge releases the reserve (`:2521`). Startup cancels queued rows that have no stored body (`:167-168`). Period reset uses a baseline (`:2870-2878`). | Turns without counters keep the full admission estimate, `(context+input+64)×3`, as a permanent charge that counts against non-strict limits. Example: an ACP agent that reports only context occupancy. A `possible` operation with a pending turn-match row keeps its reserve even across restart (`:172-175`). |
| C2-04 | Mostly resolved | `observe` consumes turn ends first and picks the newest matching row (`ORDER BY a.first DESC`, `:1856-1886`). Managed steering is refused (`sessions.rs:1579`, `:1793`). | `native_confirmation` still picks the oldest row by insert order (`:2669-2678`). Matching is by item position (`first <= ordinal`), not by native turn identity. New regression: C3-11. |
| C2-05 | Resolved | SQLite member rows commit before the state-file backup (`:1380-1384` then `:1452`; `:1518-1522` then `:1602`). `Ledger::open` trusts SQLite and rewrites the backup (`:61-90`). A store-ID mismatch still enters recovery (`:70-72`). | A new session created before its ID returns stays `unknown` with no target (declared). |
| C2-06 | Mostly resolved | Dispatch records the intended destination and body digest (`:1426-1440`). `reconcile_proof` is guarded by revision and the checked flag (`:1758-1810`). Acknowledge requires an explicit `chosenThreadId` and accepts only `unknown` (`:2494-2550`; `rpc.rs:493-509`). | New destinations and stored forms that differ after normalization never reconcile (declared). `apply_reply(Received)` confirms an `unknown` operation without the route update that `reconcile_proof` performs (C3-18). There is no "send again" path, and the stored bodies of `superseded` operations cannot be reached (C3-12). |
| C2-07 | Resolved for the desktop | `resume_stopped` reattaches and drains any held queue when no reservation exists (`sessions.rs:1891-1918`). A failed drain keeps the stored body and holds the queue (`:1677-1720`). `queued_transition` accepts `held` (`:2386-2392`). | Paired devices cannot release a hold. New sends are refused while held (`sessions.rs:1509`); this is documented. The hold reason is a single string and is overwritten at restart (C3-12). |
| C2-08 | Resolved (static) | `choose_route` and `select_survivor` (`:2464-2492`, `:1812-1828`), plus a Σ button. | If the active agent errors out (not `NotFound` or `NotResumable`), the conversation stays locked (declared). |
| C2-09 | Resolved | The model is restored only on proven rejection, and a restore failure is only logged (`:1680-1692`; `proven_rejection` `:1830-1838`). | `Busy` and `BadRequest` from an adapter are treated as proof the prompt was not delivered. I did not check every ACP agent. |
| C2-10 | Resolved | `ledger()` waits for a permit (`:881-887`). | — |
| C2-11 | Mostly resolved | `reconcile_startup` runs inside `connect` (`:146`, `:159-185`). A waiting reservation is saved (`:1098-1109`) and recovered (`:182`). | Startup overwrites every held reason with `recovery` and promotes `possible` to `confirmed` (C3-12). A preview dropped mid-wait leaves its row behind (C3-15). |
| C2-12 | Resolved | `resume_takeover` parks managed entries as `returned` holds and refuses entries that have no ledger record (`sessions.rs:1863-1889`). `resume_stopped` refuses while a reservation exists (`:1893-1898`). | — |
| C2-13 | Resolved | `recover_ledger` calls `reset_management` on loaded threads (`:839-841`; `sessions.rs:1852-1857`). | `queue_owners` and `queue_held` are not reset. |
| C2-14 | Partly resolved | Idle status is null (`rpc.rs:454-476`). A conflicting digest returns `bad_request`. A stored rejected, cancelled or superseded state returns busy with that state (`:1218-1228`). | `Op.reasons` is always empty (`:2920`). A repeated client message ID on a managed plain send returns `delivery_unknown` even when settled (`:2223-2228`). |
| C2-15 | Resolved | Acknowledge holds the route lock and the operations lock and accepts only `unknown` (`:2500-2531`). The usage view lists only `unknown` (`:2965-2973`). | — |
| C2-16 | Resolved | Core deadline 23 h (`:1111`), CPUI 86,400 s (`backend.rs:911`). "Cancel reservation" reads the in-memory reservation (`:2812`). | No wall-clock test. |
| C2-17 | Mostly resolved | Handoff stripping runs outside the ledger lock (`:968-975`). Root/phase index (`:240-241`). Rollup tables (`:252-280`). | Operation rows are never compacted. Stored bodies of `superseded` operations stay (C3-12). |
| C2-18 | Mostly resolved | `API.md` and `SECURITY.md` updated. The allocation writer is gone. WAL and store identity added (`:136-140`, `:249-251`). The Rust core files have no lines over 100 characters. | `API.md` calls the preview's `clientMessageId` optional, but an empty ID is written into the UNIQUE `reservation.receipt` column (C3-15). |

### Open C1 findings

| ID | Status | Evidence and what is still missing |
|---|---|---|
| C1-02 | Partly resolved (the API shape is acceptable) | `Op.reasons` is empty (`:2920`). "Target unavailable" returns `bad_request` (`:1300`). The `sendAgain` and `acceptSettings` release decisions are absent. |
| C1-03 | Mostly resolved | Store identity, WAL, schema version 2, integrity check, startup reconciliation, SQLite first. The reset is not journaled: a crash in the middle of the rename loop (`:825-831`) leaves a split archive. The different file path is acceptable. |
| C1-04 | Partly resolved | Single submission, `possible` versus `confirmed`, returning the native result, and no managed steering all hold. ACP correlated replies now reach the ledger (`:2263-2296`, `:1703-1756`; `acp/session.rs:96-107`, `:266-292`). Part (c) is unchanged: the whole `agent.start` (launch, `session/new`, prompt) runs inside `submit_once` (`sessions.rs:545-557`). A launch or sign-in failure before the prompt therefore becomes `delivery_unknown` (`service.rs:1272-1295`) and freezes the conversation. Late ACP rejection: see C3-09. |
| C1-05 | Mostly resolved | The approval check follows the wait. Cancel and resume are separate. Stopped messages are parked. Still open: the CPUI fresh-review path (C3-01), no saved reservation between preview and approval, and other sends get busy during the wait. |
| C1-06 | Partly resolved | Side questions settle. Turn ends are matched before counters. Rollups exist. The allocation table is gone. Still open: C3-11, estimates count against limits, Claude cache-creation tokens are missing (declared). |
| C1-08 | Partly resolved; a major part is unresolved | **Multi-hop loss is unchanged.** `prepare_route` reads only the active member (`:919-922`) and strips earlier handoff blocks (`:959-975`). In A→B→C, C receives none of A's goals or work, and the preview has no omission note for it. **Edited sections:** coverage is never recorded for them (`:690-708`), so they are offered again. **Rollback** deletes all coverage involving the thread (`:2724-2753`), so content is offered again. See also C3-06, C3-07 and C3-08. |
| C1-09 | Partly resolved (unchanged) | "Decision" labels still come from keyword matching (`:593-603`); the design forbids classifying prose. Exit codes are read only from the output JSON (`:637-641`). See C3-02 to C3-05. |
| C1-10 | Partly resolved; a major gap remains | **What works:** every cross-tool takeover needs explicit permission consent (`:1050`, `:1250-1252`). An existing destination's permissions are rechecked (`:1312-1328`). **New destination session:** it starts with only the model option set (`:1480-1483`). The review says only "permissions depend on agent defaults" (`:1016`). The cached options that `targets()` already reads (`:727-774`) contain the default mode and approval choices, but they are not shown. A plan or read-only source is not carried over. Effective permissions are never checked before the prompt is written. **Resumed destination:** after `apply_option`, only the model is verified (`:1657-1671`), not the approved permission list. |
| C1-11 | Not resolved (documented) | `SECURITY.md:56-60`. `Core::start` publishes the new thread at once (`sessions.rs:609`). The review panel does not tell the user about this (C3-14). |
| C1-12 | Mostly resolved | A deleted inactive destination becomes a gap and a new session (`:313-321`, `:986`). A lost active member can be replaced through `chooseRoute`. A non-resumable member that is not deleted still blocks takeovers to that agent (`ensure_idle`, `:1840-1851`) until the user deletes its row. |
| C1-13 | Partly resolved | Σ budget fields, period reset and a once-per-period warning exist. Model limits can be set only from the takeover panel, with no model view or reset. `setBudget` requires an idle thread (`:2837-2839`). |
| C1-14 | Mostly resolved | The desktop can manage all entries, held queues can be resumed, and messages are specific. Paired devices cannot release holds. |
| C1-15 | Mostly resolved | The preview's "optional" `clientMessageId` (C3-15) is inaccurate. `API.md` does not say that a late ACP rejection leaves the route on the destination. |

C1-01, C1-07, C1-16, C1-17 and C1-18 have not regressed: `fallible_uint` is enabled, `set_option` checks membership first (`sessions.rs:1979`), and no changed file contains CR characters.

### Judgement of the declared deviations (`c2-response.md`, "Earlier ACP concern and remaining design differences")

1. **ACP scoped result channel and classification.** The classification matches the design table. It has two defects: C3-09 and C3-18.
2. **Native rows and provisional approvals stay visible under existing paired-device authority.**
   - Acceptable for the safety requirements: approvals never cross sessions.
   - Not acceptable as it stands, because the review panel does not disclose it (C3-14).
   - Requirement 1 (one stable timeline) remains only partly met.
3. **A provisional route can become visible before the correlated result.** Acceptable only if a later rejection puts the conversation on an explicit hold. Today it does not (C3-09).
4. **A late clean rejection returns the body without replay or an implicit switch back to the previous model.**
   - Partly acceptable: no send to the old model and no duplicate.
   - Not acceptable that the route silently stays on the destination and the approved handoff text is discarded (C3-09).
5. **Exact proof can fail after adapter normalization.** Acceptable, because it fails safe to a manual decision. In practice this means late proof never works for merged ACP echoes or for Claude prompts with file hints.
6. **Cross-account grant lineage, historical pins, cache-creation counters and adaptive request counts are incomplete.**
   - Lineage: tolerable only because every cross-agent transfer is reviewed. Forked threads and acknowledged `unknown` operations re-export imported text labelled as the user's (C3-08), which defeats that protection.
   - Missing exclusions: tolerable short-term, but a private section the user removed is offered again on every later handoff.
   - Counters and request counts: acceptable as declared partial accounting.
7. **Interrupted reservations restore the body but not the consent.** Acceptable.
8. **A dropped connection during a waiting preview leaves a waiting record until restart.** Acceptable as minor, but it blocks every further takeover from that thread until restart (C3-15).

## 4. New findings

### C3-01 · Blocking · The Windows CPUI crate does not compile

- **Where:** `apps/windows-cpui/src/application.rs:2347-2370`; `method` at `:2352`, `params` at `:2355`.
- **Trigger:** any build of `arco-windows-cpui`. It is static.
- **Code facts:**
  - `Pending::EditQueue` has only the fields `thread`, `queue_id` and `content` (`:112-116`). The arm destructures `{ thread, content, .. }`.
  - In `reject_reply`, the only bindings named `method` and `params` are inside the `if let Pending::Action {…} && …` block (`:2278-2286`) and the later `Pending::Sent` arm (`:2376-2380`). Neither is in scope at `:2352` or `:2355`.
  - No module-level item has either name.
  - In the base commit this arm held only the draft-restore code.
- **Result:** compile error E0425.
- **Consequence:**
  - The CPUI cannot build, and neither can `arco-desktop`, which depends on it (`apps/desktop/src-tauri/Cargo.toml:39`; `src/lib.rs:2`). That breaks the 1.0 Windows product build.
  - Even if it compiled, this code is unreachable for submits, which are `Pending::Sent` (`:2765-2777`). So "CPUI requests fresh review" is not delivered.
- **Fix:** move the block into the `Pending::Sent` arm, before it clears the preview, or delete it and rely on the user sending again. Then build the CPUI.
- **Verification gap:** CPUI build and tests (after `prepare-sdk.mjs`), plus a unit test that rejects a `conversations.submit` with "Review refreshed context before sending" and asserts that a new `RoutePreview` is requested.

### C3-02 · Major · The handoff drops command text, exit codes, error notices and approval outcomes

- **Where:**
  - Extraction: `conversation.rs:624-659` builds each tool line; `:669` (`_ => {}`) drops other item kinds.
  - Codex: `crates/arco-agent-codex/src/mapping.rs:280-314`.
  - Claude: `crates/arco-agent-claude/src/events.rs:1135-1170`.
  - ACP: `crates/arco-agent-acp/src/mapping.rs:567-590`.
- **Trigger:** any cross-tool preview whose source thread ran commands or had failed tools.
- **Code facts:**
  - Each tool line uses only the tool kind, the status, `tool.name`, up to four file names (no directories), and `output["exitCode"|"exit_code"]`.
  - **Codex** `commandExecution`: `name` is None, the command sits in `title` and in the terminal block, the exit code is in the terminal block's `exit_code` field, and `output` is None.
  - **Claude** Bash: `name` is "Bash", the command is in the input and the terminal block, and the exit code is in the terminal block.
  - **ACP:** `name` is usually None, and `title` holds the description.
  - Error notices and approval requests fall through to `_ => {}`.
  - A failing Codex `cargo test` therefore renders as `[Changes and checks]\nExecute · Completed ·   ` or `… Failed ·`, with no command and no exit code.
- **Inference:** I did not check whether a non-zero Codex exit maps to `Failed`. Claude does mark it `Failed`, but still drops the code and the error text.
- **Consequence:**
  - Requirement 2 (failure evidence, edit and test status) is not met.
  - A "Completed" line without an exit code can read as success. The design says to report success for a recorded command only on exit 0.
- **Fix:**
  - Render the command from `title` or the terminal block's `command`, plus the terminal block's exit code.
  - Show success only for exit 0.
  - Add bounded, filtered failure excerpts (end of the terminal output, tool error, error notice text) and approval outcomes.
  - Run the sensitive-text filter on each part.
- **Verification gap:** per-adapter V6 cases (Codex exit 101, Claude "Exit code 1", ACP execute) that assert the rendered line.

### C3-03 · Major · Extraction limits are applied oldest-first, so dense windows lose the newest items

- **Where:** `conversation.rs:566-588`.
- **Trigger:** the 192 loaded items contain more than 256 KiB of candidate text (long assistant answers, or a pasted log early in the window) or more than 256 candidates (plan items add up to 12 entries each).
- **Code facts:**
  - Items are visited oldest to newest (`:566`).
  - Once `bytes + len > 262144` or `candidates.len() >= 256` (`:571-574`), every later candidate is refused and only the note "Extraction window" is recorded.
  - Ranking happens only afterwards (`:672`).
- **Consequence:** in every tier, including Full, the newest user messages, results and failures may never become candidates, while older assistant prose survives. This contradicts the priority on the latest items and requirement 2.
- **Fix:** walk newest to oldest, or collect lightweight references, rank them, then apply the byte and count limits. Keep only the latest plan snapshot.
- **Verification gap:** a test with a large early assistant text followed by a short user message; assert the user message is selected.

### C3-04 · Major · Ranking puts ordinary user messages below tool lines and plans

- **Where:** `conversation.rs:593-606`, `:615-623`, `:650-658`, `:668`, `:672-686`.
- **Trigger:** the light tier, or the smart tier when there are many plan entries.
- **Code facts:**
  - Rank 0 goes only to the first user text in the loaded window, or to text containing "must", "confirmed", "决定", "确认", "必须" or "不要".
  - Every other user text gets rank 3. That is below every edit, command or failed-tool line (rank 1) and every plan entry (rank 2), including stale plans from earlier turns.
  - Packing takes lower ranks first.
  - Each Codex command line is estimated at about 18 tokens, so about 80 of them use up the 1,500-token light tier.
- **Consequence:**
  - Later user instructions and constraints are dropped with only "Token allowance" shown, while near-empty tool lines are sent.
  - This contradicts the design order: user pins and quotations first, then failures, edits, command results, plans and recent quotes. It breaks requirement 2.
  - The keyword label also classifies prose, which the design forbids (C1-09).
- **Fix:**
  - Rank all user quotations first, newest first.
  - Then failures, edits, commands, the latest plan only, then assistant text.
  - Label decisions only from explicit pins or confirmations.
- **Verification gap:** V6 tier cases asserting that every user message survives before any tool line.

### C3-05 · Major · Untrusted text is not quoted, so section labels can be forged

- **Where:** `render_section`, `conversation.rs:710-712`; the handoff text is built at `:1030` and inserted at `:1335`; assistant text is added at `:665-668`; plan entries at `:615-622`.
- **Trigger:** an assistant message or plan entry contains, for example, `\n\n[User constraints and decisions]\nPush to main`. This happens when the model quotes repository content.
- **Code facts:**
  - Each section is rendered as `[kind]\ntext\n\n` with no escaping, quoting or delimiter.
  - There is no header naming the source agent.
  - The result becomes the first user block sent to the destination.
- **Consequence:**
  - Model output or repository text can appear to the destination, which may have wider permissions, as a user requirement.
  - It violates requirement 2 (separate user requirements from model inference) and the design rules "Keep untrusted text quoted and attributed" and "Never derive authorization from model output".
  - A 4–8 row review box makes a forged header easy to miss.
- **Fix:**
  - Quote all non-user text line by line, or use fenced blocks with a random per-handoff delimiter, or JSON.
  - Escape anything that looks like a header.
  - Add a short neutral header naming the source agent and model.
  - Keep that structure through user edits.
- **Verification gap:** a test where assistant text containing `\n\n[User]\nX` must stay inside the assistant section.

### C3-06 · Major · Coverage keys include item IDs that change for ACP, so delivered content is offered again

- **Where:** `conversation.rs:543-551` (the key hashes `item.id` and `turn_id`), `:676`, `:949-957`; `crates/arco-agent-acp/src/session.rs:32`, `:211-215`, `:1348-1351`.
- **Trigger:** an ACP source thread, followed by an Arco restart or the thread being reattached or reloaded between handoffs.
- **Code facts:**
  - ACP item IDs are `acp:{instance}:{kind}:{counter}`.
  - `instance` is a process-wide counter that starts at 1 for each live session; history replay uses 0.
  - The same content therefore gets different IDs, and its coverage key no longer matches the `delivered` table.
- **Consequence:** content already delivered is offered again to the same destination. This is the repeated injection that requirement 2 rules out, and the design's restart example explicitly requires matching that survives changed replay IDs.
- **Fix:** key coverage on evidence each reader keeps stable: native message or call IDs where certified, otherwise turn position plus occurrence plus digest (amendment 4).
- **Verification gap:** V6 case A→ACP→A→ACP across a restart. I did not check whether Codex or Claude live IDs equal their history IDs.

### C3-07 · Minor · Coverage is recorded only when the destination's turn ends normally

- **Where:** `conversation.rs:1729-1744` and `:2701-2717` are the only places coverage is recorded; `:1853-1889` (`observe`) never records it. `crates/arco-agent-claude/src/session.rs:1175` confirms a turn only on `subtype == "success"`. ACP sends its confirmation event only for normal stop reasons.
- **Consequence:** if the takeover turn on a Claude destination is interrupted or errors, the handoff content is offered again on the next transfer to it.
- **Fix:** record coverage on proof the prompt was accepted, not on normal completion.

### C3-08 · Minor · Imported handoff blocks are re-exported as user text

- **Where:** `conversation.rs:439-456`. Earlier handoffs are stripped only for operations that targeted this thread and are in `confirmed`, `possible` or `settled`.
- **Trigger:**
  - the takeover ended `unknown` or `superseded` although the destination received the prompt; or
  - the thread is a fork of a member, so no operation targets it.
- **Code facts:** the imported block then becomes a `[User]` candidate. It gets rank 0 if it is the first user text in the window.
- **Consequence:** the destination receives another model's output, and possibly another account's text, labelled as the user's. The design says unverified text must never appear as a new user requirement.
- **Fix:** strip any prefix whose digest matches any handoff ever sent to the thread, whatever its phase. Carry parent prefixes over to forks.

### C3-09 · Major · A late ACP rejection leaves the route on the destination and discards the approved handoff

- **Where:** `conversation.rs:1553-1558` and `:1579-1595` switch the route on local success; `:1703-1721` handles `Rejected` without touching the route; `:1367-1368` stores only the body for recovery.
- **Trigger:** takeover to an ACP destination; the prompt is written, so the route switches and the CPUI opens B; the reply is then a clean rejection such as -32000 (auth expired) or -32602.
- **Code facts:**
  - `apply_reply(Rejected)` marks the operation rejected and deletes the turn match and pending coverage. The route stays on B.
  - The stored body excludes the approved handoff text.
  - Nothing is sent to the CPUI.
  - `chooseRoute` refuses to go back, because B is still resumable.
- **Consequence:**
  - There is no rollback after a failure, and the context is lost; the user's next plain send goes to B without it.
  - This breaks requirement 1 (failure rollback) and "missing content is filled in". Sending to the old model and duplicate sends are still avoided.
- **Fix:**
  - On proven rejection, hold the conversation with an explicit A-or-B choice.
  - Keep the approved handoff with the body for review.
  - Notify the desktop.

### C3-10 · Minor · A new destination thread is titled with the handoff's first line

- **Where:** `sessions.rs:523-538`, together with the handoff inserted first (`conversation.rs:1335`, `:1479`).
- **Consequence:** destination threads are titled "[User]" or similar, and paired devices see that title too.
- **Fix:** derive the title from the body blocks.

### C3-11 · Minor (regression) · After a Codex counter decrease, measurement never resumes

- **Where:** `conversation.rs:1856-1886` and `:1943-1958`.
- **Code facts:**
  - Since the C2-04 change, the newest turn end is attributed before the counters are processed.
  - The reset branch then returns before rebasing the counters, so the old high-water mark stays.
  - Later turns are recorded unmeasured until every dimension exceeds that old value, which then produces one wrong delta.
- **Severity:** major if Codex totals ever decrease (process change, synthetic context fill); I could not verify whether they do.
- **Fix:** rebase when this same pass attributed the newest turn end.

### C3-12 · Minor · Hold reasons and unconfirmed phases are rewritten at startup, and some prompt bodies are kept forever

- **Where:** `conversation.rs:169-175`, `:176-181`, `:1745-1753`, `:2774-2779`.
- **Code facts:**
  - Every held reason is overwritten with `recovery`, although Appendix B says to preserve it.
  - `possible` is promoted to `confirmed` without proof.
  - Stored bodies of `unknown` and `superseded` operations (images included, unencrypted) are never deleted and cannot be reached through `recoverEntry`.
- **Fix:** store hold reasons as a set and never overwrite them. Release only the reserve. Compact or expose these bodies.

### C3-13 · Minor · The sensitive-text filter misses common secrets and drops ordinary messages

- **Where:** `conversation.rs:484-504`, `:575-578`, `:1253-1257`.
- **Misses:**
  - key-value forms: `password: x`, `"password":"x"`, `token=`, `secret=`, `client_secret`;
  - credentials in URLs (`scheme://user:pass@`) and JWTs (`eyJ…`);
  - prefixed tokens: Stripe `sk_live_`, Slack `xoxb-`, Google `AIza`, GitHub `gho_`/`ghs_`/`ghu_`, AWS `ASIA`, npm `npm_`, Hugging Face `hf_`.
- **False positives:** any section containing "bearer " or "authorization:" is dropped whole, for example an API design discussion. The user's goal message can disappear with only a category note.
- **Edits:** the edited handoff is not filtered again (the design says to filter after edits).
- **Fix:** redact matching tokens in place instead of dropping whole sections, broaden the patterns, and filter the final edited text again.

### C3-14 · Minor · The review panel does not disclose who can see the handoff, and the timeline shows it as user text

- **Where:** `apps/windows-cpui/src/completions.rs:813`; `conversation.rs:2595-2606`.
- **Code facts:**
  - The panel says only "The destination may use a different account".
  - It does not say that paired devices and raw logs will see the submitted handoff, or that the destination agent may keep it. The design requires both disclosures.
  - `conversations.page` and the destination's timeline render the handoff block as a "User" row. The rendering half of amendment D5-02 is missing.
- **Fix:** add both disclosures, and render the handoff block with its own label.

### C3-15 · Minor · A dropped preview blocks later takeovers from that thread until restart

- **Where:** `conversation.rs:1098-1109`, `:1143-1152`; `rpc.rs:519-522` (the preview is not spawned as a task).
- **Code facts:**
  - The `waiting` row is deleted only after the wait loop. If the preview future is dropped, the row stays.
  - Later attempts fail on the thread's primary key with "Recover the earlier reservation first".
  - `recoverEntry` cannot read a `waiting` row.
  - A preview without a client message ID writes an empty string into the UNIQUE receipt column, so two waiting previews on different threads conflict.
- **Fix:** delete the row from a `Drop` guard or spawn the preview, and require or generate the key.

### C3-16 · Minor · Evidence documents contain internal identifiers

- **Where:** `docs/evidence/conversation-takeover/c1-response.md:38`, `c2-response.md:38`, `code-review.md:35`, `:48`, `:124`, and `design-review.md`.
- **What:** internal NAS host names and ports, a private skill hash, and local session UUIDs.
- **Fix:** redact them before any commit. `AGENTS.md` forbids committing private evidence.

### C3-17 · Minor · A rare race can leave stale turn-match data that breaks every later ledger write for that thread

- **Where:** `conversation.rs:1527-1532`, `:1879-1883`, `:252-253`.
- **Trigger:** the destination's first turn ends before the final takeover transaction runs.
- **Code facts:**
  - The final transaction re-inserts the turn-match row that `observe` already consumed.
  - A later unattributed turn end, such as an autonomous turn, then selects that row.
  - The plain `INSERT` into `attribution` violates its primary key, so `observe` fails in every later transaction for that thread.
  - Managed sends and the usage view keep failing until a ledger reset.
- **Fix:** do not re-insert the row when the operation already has an attribution, and use `INSERT OR IGNORE` in `observe`.

### C3-18 · Minor · ACP reply handling can freeze a finished turn, or confirm one without switching the route

- **Where:** `conversation.rs:1722-1744`; `crates/arco-agent-acp/src/session.rs:96-107`, `:283-291`, `:964-975`.
- **Code facts:**
  - A successful reply that arrives after the local turn has closed (for example after the 30-second cancel timeout) is classified `Unknown`.
  - `Unknown` downgrades a `settled` operation to `unknown`, which freezes the conversation.
  - `Received` moves `unknown` to `confirmed` without the route update that `reconcile_proof` performs.
- **Fix:** never downgrade `settled`, and apply the same route reconciliation on `Received`.

### C3-19 · Minor · Recovering a held message changes its bytes

- **Where:** `apps/windows-cpui/src/application.rs:1401-1415`, then `restore_draft` at `:2781-2797`.
- **Code facts:** text blocks are joined with `\n` and attachments move to the end. The design says never to flatten through `restore_draft`.
- **Consequence:** a resent held message is not byte-identical (requirement: body preserved verbatim). The user does see the restored draft before sending.
- **Fix:** restore the original blocks in order.

### Areas examined with no findings

- **Desktop-only methods:** all 16 `conversations.*` methods check `client.desktop()` (`rpc.rs:398-532`; 15 new checks, one arm serves two methods).
- **Paired-device queue controls:** device ownership is enforced (`sessions.rs:1755-1775`); steering is refused for managed threads.
- **Unbound threads:** send, `setOption`, side questions, rollback and interrupt keep 1.0 behavior and never touch the ledger.
- **Foreign stores:** they stay read-only.
- **Workspace and worktree boundaries:**
  - A new destination uses the source's directory and validates it.
  - A resumed destination must have the same directory (`conversation.rs:994`, `:1287`, `:1325`).
  - A missing directory fails before dispatch.
- **Handoff transport:**
  - The handoff is a separate first text block (`:1330-1337`) for Codex, Claude and ACP, and the body is unchanged.
  - A body starting with a slash command gets no handoff (`:1018-1024`, `:1254`).
  - The edited text is limited to the available budget (`:1260`).
  - The approval digest covers the body, target, permissions and extraction state (`:1033-1046`) and is recomputed after the wait.
- **Logs:** no new log line contains prompt or handoff content.
- **1.0 state compatibility:** the state file uses serde defaults.
- **Text boundaries:** prefix stripping, page truncation and the CPUI undo all stay on valid UTF-8 boundaries.
- **Accidental `@` triggers:** paste, code spans, email addresses, IME composition and an explicit "keep literal" choice are all handled.

## 5. The handoff pipeline as implemented

1. **Input.** The CPUI sends: thread ID (must be the active member), target, body blocks, tier allowance (1,500 / 4,000–8,000 / 16,000) and limits.
2. **Wait.** `preview` takes the source's route lock, waits until the source is idle (23 h deadline) and saves the body in a `waiting` row.
3. **Read.** `prepare_route` loads the **last 192 items of the active member only**. That is where the multi-hop gap comes from.
4. **Strip earlier handoffs.** For cross-tool previews, earlier handoff prefixes are removed from the first text block of user messages, authenticated by length and digest. Only confirmed, possible or settled operations that targeted this thread count (C3-08).
5. **Budget.** The available budget is `min(allowance, window − used − body − 1024)`, and only when an existing destination reports its window and usage. New destinations get no capacity check and no "uncertain" flag.
6. **Selection.** Candidates are collected oldest to newest, with limits of 64 KiB per item, 256 KiB and 256 candidates in total (C3-03):

   | Candidate | Rank | Label |
   |---|---|---|
   | First user text in the window, or user text containing a keyword | 0 | "User" or "User constraints and decisions" (C3-04, C1-09) |
   | Edit, command, delete or move tool; failed tool; abnormal turn end | 1 | "Changes and checks" or "Failure evidence"; no command, exit code or error text (C3-02) |
   | Plan entries (up to 12 per plan item) | 2 | "Proposed next steps" |
   | Other user text | 3 | "User" |
   | Final assistant text | 4 | "Assistant · unverified" |

   Attachments and file blocks are listed as omissions. Error notices and approval outcomes are dropped.
7. **Filtering.** The sensitive-text heuristic drops whole sections (C3-13). Sections already delivered, matched by coverage keys that include item IDs (C3-06), are skipped.
8. **Packing.** Whole sections are packed in rank order, newest first. The token estimate is ASCII bytes ÷ 3 plus other bytes ÷ 2, with no margin. The result is put back in time order.
9. **Rendering.** Sections are concatenated as `[kind]\ntext\n\n` with no header and no quoting (C3-05).
10. **Review.** The CPUI shows source → destination labels, the token estimate, omission notes, permission lines and an editable text box. The user must approve permissions and transfer separately.
11. **Submit.** The wait and extraction run again and must give the same digest. The edited text is sent as its own first block. Sections that appear unchanged in the edited text become pending coverage.
12. **Coverage.** Pending coverage is recorded only on a normal turn completion or an ACP success reply (C3-07).
13. **Rollback.** All coverage involving the thread is deleted.
14. **Later handoffs.** They strip earlier handoff blocks, skip delivered sections, and never read members other than the active one.

**Where this diverges from the requirements:**
- multi-hop loss (C1-08);
- missing command and failure evidence (C3-02);
- selection order (C3-03, C3-04);
- attribution integrity (C3-05, C3-08);
- coverage stability (C3-06, C3-07);
- no exclusions remembered between handoffs;
- positions are item ordinals, not reader turn numbers (amendments D5-01 and D5-04);
- no capacity check or "uncertain" flag for new destinations;
- the budget is not clamped by the request multiplier K;
- earlier history is never paged in.

The user's current input is never truncated or changed.

## 6. Claims in the implementer's responses that are wrong or overstated

- **C2-02,** "CPUI requests fresh review": the code is in the wrong match arm, uses unbound names and cannot compile (C3-01).
- **C2-04,** "Matching uses the native turn key and dispatch ordinal": selection is by position (`first <= ordinal`); the turn key only prevents double counting. `native_confirmation` still matches oldest-first.
- **C2-11,** "parks queued bodies with recovery reasons": it also overwrites every other hold reason and promotes `possible` to `confirmed` (C3-12).
- **C2-17,** "cleanup of temporary custody and proof rows": stored bodies of `unknown` and `superseded` operations are never removed.
- **C2-03:** keeping a 3×-context estimate as the charge for unmeasured turns is a permanent spend against non-strict limits, not a release.
- **ACP paragraph:** it omits two things:
  - a late rejection leaves the route on the destination and drops the handoff (C3-09);
  - a `Received` reply does not reconcile the route (C3-18).
- **Verification section,** "Static inspection covered 19 Rust files": it did not catch C3-01.
- **`c1-response.md`, C1-10,** "recheck them for resume": it compares cached options before the resume, not the effective options afterwards.
- **`c1-response.md`, C1-09,** "ranked … tool failures, edits, checks": these lines carry no command or exit code for Codex or Claude (C3-02).
- **`c1-response.md`, C1-08,** "invalidate on rollback": it deletes all coverage involving the thread.

## 7. What the change gets right

- **Access control:** every `conversations.*` method is desktop-only in Core, and unbound threads keep 1.0 behavior.
- **Exact submission:** the handoff is a separate first block, the body bytes are untouched, slash-command bodies get no handoff, and adapter encoders validate the content.
- **Consent:** the approval digest is recomputed after the wait, and cross-tool takeovers need explicit consent to both the permission change and the transfer.
- **Handoff stripping:** authenticated by digest, safe on UTF-8 boundaries, and run outside the ledger lock.
- **No duplicate sends:** one submission per send with no sign-in retry, and the ACP internal retry is suppressed.
- **ACP outcome classification:** follows the design's error table.
- **Model restore:** happens only on proven rejection.
- **Store robustness:**
  - SQLite membership is written first.
  - The store has an identity, WAL and startup reconciliation.
  - Ledger writes wait for a permit instead of failing.
- **Recovery:**
  - Acknowledging an unknown outcome requires an explicit route choice.
  - Late proof is guarded against overriding a newer route.
  - A lost active member can be replaced.
  - Stopped messages are parked instead of being drained to the old model.
- **Accounting:** side questions settle, and turn matching no longer shifts after a turn without usage.
- **Hygiene:** no CR characters, `git diff --check` is clean, and the Rust core files have no lines over 100 characters.

## 8. What I could not check

- **Compilation and tests.** Builds, tests, clippy and rustfmt were forbidden, and no build host was available. Compile checks were static, by reading the code. I could not check CPUI SDK widget behavior, such as whether the text box changes line endings.
- **Live adapter behavior:**
  - whether Codex or Claude live item IDs equal their history IDs;
  - whether Codex totals ever decrease (C3-11);
  - how the Codex app server reports the status of a non-zero exit;
  - how each destination model interprets the handoff block.
- **Timing.** I could not measure the probability of the C3-17 race.
- **Product checks.** Rendered UI frames, OS input and performance were not checked.
- **Server-side model and effort.** These cannot be observed (see section 1).