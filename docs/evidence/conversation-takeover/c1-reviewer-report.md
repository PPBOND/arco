I've finished the C1 review. The verdict is **CHANGES REQUIRED**: one blocking finding (arco-core does not compile), twelve major and five minor. I changed no files and built nothing.

## 1. Identity evidence, design hash, worktree state

**Model ID in my system prompt** (quoted): "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."

**Raw command output (Git Bash):**
```
$ claude --version
2.1.346 (Claude Code)
$ printenv CLAUDE_EFFORT
max
```

**What this evidence confirms:**
- **Model: confirmed as stated, not proven served.** The harness states the concrete ID `claude-opus-5-5`, not the alias "opus". I cannot check from inside the session which model the server actually ran.
- **Effort: requested max is confirmed, effective effort is not.** `CLAUDE_EFFORT=max` shows what was requested. The effort the server applied is not observable.
- **Extra check (read-only, beyond what you asked).** My transcript `[private transcript]` has 119 `api-request` entries. Every one carries `"model":"claude-opus-5-5"` and `"effort":"max"`. The last was at 2026-12-12T22:10:41Z, 8 s before `date -u`, so it is this live session.

**Baseline:**
- HEAD is `d47a1dc2852aa2d6fee03e96546c2f3b40294087`.
- `git diff --stat`: 23 files, +870/−48.
- `sha256sum docs/conversation-takeover.md` = `574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3`, 629 lines. This matches the expected hash.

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
 M apps/windows-cpui/src/chat.rs
 M apps/windows-cpui/src/completions.rs
 M apps/windows-cpui/src/drafts.rs
 M crates/arco-agent-acp/src/lib.rs
 M crates/arco-agent-api/src/lib.rs
 M crates/arco-agent-claude/src/lib.rs
 M crates/arco-agent-claude/src/session.rs
 M crates/arco-agent-codex/src/lib.rs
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

**CHANGES REQUIRED.** There are 1 blocking, 12 major and 5 minor findings.

## 3. Requirement coverage

None of this code compiles yet (C1-01). "Implemented" below means the code would provide the capability once it builds.

| Item | Status | Code | What is missing |
|---|---|---|---|
| 1.1 One stable timeline across native sessions | Partial | `conversation.rs:38-77` (tables `route`, `member`, `segment`), `:683-707`; Σ panel `completions.rs:751-866` | Each native thread stays its own sidebar row. There is no logical row and no membership events. The timeline exists only as a segment list (C1-11). |
| 1.2 Works with existing threads, accounts, projects, worktrees | Partial | Lazy enrolment `conversation.rs:644-645`; cwd equality checks `:394`, `:558` | Membership is keyed by agent ID only. The "account" is a plan label (`service.rs:1519-1528`). Rollback and fork are not fenced for members (C1-08). |
| 1.3 Same-tool native model change | Implemented | `conversation.rs:711-770` | If restoring the old option fails, the route freezes. There is no "accept current settings" path (C1-04). |
| 1.4 Switching between Codex, Claude and ACP | Implemented | `conversation.rs:660-673`; adapter `validate_takeover` methods | No single-submit path (C1-04). No permission comparison (C1-10). |
| 1.5 Switching back resumes | Partial | `conversation.rs:97-103` | Permanent dead end if the bound member is deleted or cannot resume (C1-12). |
| 1.6 Missing content is filled in | Partial | `conversation.rs:216-282`, `:586-590` | The coverage cursor skips omitted, edited and rolled-back content. Only 96 items are read. A third agent loses the first agent's context (C1-08). |
| 1.7 `@model` picks an actually available target | Implemented | `completions.rs:229-243`, `:305-328`; `conversation.rs:285-332`, rechecked at `:558-579` | No catalog age and no disabled reasons (C1-16). |
| 1.8 The chosen model keeps the conversation without another `@` | Partial | `application.rs:1756-1765` opens the destination; `conversation.rs:890` rejects the inactive member | It works only by moving the user into the destination's native thread. The old row rejects sends with a generic busy message. |
| 1.9 Candidate search | Implemented | `completions.rs:305-328` | — |
| 1.10 Same-name disambiguation | Implemented | `completions.rs:307-313` (agent · account · model · version) | The "account" shown is a plan label. |
| 1.11 Body and attachments preserved exactly | Implemented | `completions.rs:485`; `conversation.rs:592-598` | A handoff placed before a `/command` changes its meaning (C1-17). |
| 1.12 Protection against accidental triggers | Partial | `completions.rs:13-36`, `:229-236`, `:376-381`; `application.rs:2492-2495` | No undo. A failed catalogue fetch blocks every `@` send. Models are listed before files (C1-16). |
| 1.13 Takeover records | Partial | Rows written at `conversation.rs:652-653` and `:683-707`; segment list `completions.rs:792-807` | No timeline marker showing reason, coverage or delivery state. |
| 1.14 Reservation while a turn runs | Partial, unusable from CPUI | `conversation.rs:510`, `:525-533` | 30 s CPUI deadline, approval checked before the wait, reservation held only in memory (C1-05). |
| 1.15 Stop and cancel | Partial | `sessions.rs:1683-1719`; `rpc.rs:405-410` | Stop cancels the takeover; there is no "stop A, then switch". After the timeout, the UI cancel no longer reaches Core (C1-05). |
| 1.16 Pending approvals never cross to another session | Implemented | Wait includes pending requests (`sessions.rs:2576-2589`) | A new destination's approvals can be answered by paired devices (C1-11). |
| 1.17 Queue order | Partial | `conversation.rs:525-533` | Later submissions are rejected as busy instead of queued. A held queue makes the takeover wait forever (C1-05). |
| 1.18 Failure never silently goes to the old model and never sends twice | Partial | Receipts `conversation.rs:498-508`; freeze on unknown `:705`; option restore `:739-761` | The auth retry can resend. Definite failures are recorded as unknown. ACP error codes are classified wrongly (C1-04). |
| 1.19 Restart recovery | Partial | Routes persist; `drafts.rs:1178-1214` (recovery re-check only) | No reconciliation at startup. The reservation is lost. No store health check or reset (C1-03, C1-05). |
| 1.20 Manual takeover when quota is exhausted | Partial | Manual targets are always offered | No quota display. A held queue blocks the takeover (C1-05). |
| 2.1 Per-session sync cursor and source | Partial | `conversation.rs:75-77` | One item-ordinal cursor per (destination, source) pair. No spans and no epochs (C1-08). |
| 2.2 Prefer native resume | Implemented | `conversation.rs:97-103`, `:660-661` | — |
| 2.3 Previewable, editable, structured handoff | Partial | `conversation.rs:458-460`; `completions.rs:711-735` | Preview and editing work. The handoff has no structure (C1-09). |
| 2.4 Goals, constraints, decisions, failures, edit and test status, next step; user vs model | Partial | `conversation.rs:216-282` | See C1-09. |
| 2.5 Light / smart / full budgets (~1.5k / 4–8k / 16k) | Partial | `completions.rs:685-693` | Smart is fixed at 6k (C1-13). |
| 2.6 Adapt to destination's remaining capacity | Partial | `conversation.rs:392-407` | A fresh destination or unknown window gets no adaptation and no uncertainty flag. |
| 2.7 Never truncate the current input | Implemented | `conversation.rs:520`, `:596` | — |
| 2.8 Read history on demand, keep originals | Partial | 96 items at `conversation.rs:352` | Older history is never read. Native records are untouched. |
| 2.9 No repeated injection across handoffs | Partial | `conversation.rs:182-214` | An edited handoff records no coverage (C1-08). |
| 2.10 No privacy leaks or privilege escalation | Partial | `conversation.rs:230-242`, `:263-266` | No permission comparison (C1-10); weak secret filter (C1-09); no grants or audit. |
| 2.11 Exact submission, handoff kept separate | Implemented | `conversation.rs:592-598` | — |
| 2.12 Explicit authorization across accounts | Partial | `conversation.rs:516-518`; `completions.rs:719-731` | Every cross-tool transfer needs approval, but account boundaries are not detected (C1-16). |
| 3.1 Per-turn input, cache, output, reasoning | Partial, wrong | `conversation.rs:786-847` | See C1-06. |
| 3.2 Per logical conversation | Partial | `conversation.rs:989-1016` | Only recent rows plus estimated exposure; no measured total. |
| 3.3 Per model | Partial, wrong | `conversation.rs:831` | See C1-06. |
| 3.4 Keep source, partial data and estimates apart | Partial | `:1003` vs `:833-835` | `exposure` mixes estimates and measurements (C1-06). |
| 3.5 No double counting from cumulative events, resume, retry | Partial | `:810-845` | A counter reset causes permanent under-counting (C1-06). |
| 3.6 Configurable warning and over-budget pause | Partial | `:448-451`, `:648-651`, `:891-893` | See C1-13. |
| 3.7 State where a hard limit is impossible | Implemented | `docs/API.md` text; `completions.rs:779` | — |
| 3.8 Incremental hot path with bounded windows | Partial | All queries are bounded | SQLite open plus schema statements on every send for every thread (C1-03). |
| 3.9 No full replay on switch | Implemented | 96-item window | — |
| 3.10 No synchronous UI blocking | Implemented | `spawn_blocking` at `:339`; CPUI RPCs are asynchronous | — |

Six gaps leave a requirement unmet in practice, not just incomplete:
- 1.14 reservation while a turn runs.
- 1.6 / 2.9 coverage after omissions or rollback.
- 2.4 structured handoff content.
- 3.1 / 3.3 per-turn and per-model attribution.
- 3.6 warnings.
- 2.10 privilege escalation.

## 4. Findings

### C1-01 · Blocking · arco-core cannot compile: rusqlite does not convert `u64` or `usize`

- **Where:** `crates/arco-core/Cargo.toml:25`; `crates/arco-core/src/conversation.rs:95`, `:104-115`, `:127-140`, `:186`, `:652-653`, `:690-699`, `:802-806`, `:825-845`, `:894-896`, `:953-954`, `:1000-1009`; tests `:1077-1079`, `:1132-1137`.
- **Trigger:** any build of arco-core. The module is declared unconditionally at `lib.rs:47`.
- **Evidence (code facts):**
  - In rusqlite 0.43.0, `ToSql` for `u64`/`usize` is gated by `#[cfg(feature = "fallible_uint")]` (`types/to_sql.rs:276-279`). So is `FromSql` (`types/from_sql.rs:143-146`).
  - That feature is not a default (`default = ["cache", "ffi-sqlite-wasm-rs"]`).
  - No workspace crate enables it. I checked all four manifests that use rusqlite and `git grep fallible_uint`.
  - The new code binds and reads `u64`/`usize` throughout: `Option<u64>` limits, `spent`, `cursor`, `estimate`, `cost`, `next`/`end`, `handoff_bytes: usize`, `row.get::<_, usize>`, `row.get::<_, u64>`.
  - Existing code converts explicitly instead, for example `limit as i64` (`storage.rs:504`) and `u64::try_from(row.get::<_, i64>(4))` (`history/native/codex.rs:639`).
- **Consequence:** error E0277 under every feature set. arco-desktop and arco-windows-cpui depend on arco-core by path, so neither builds. The "unexecuted" tests cannot even compile.
- **Fix:** convert with `i64::try_from` / `u64::try_from`, as the existing code does. Alternatively, add `fallible_uint` to arco-core's rusqlite features (no lockfile change).
- **Verification gap:** `cargo check --locked -p arco-core --features codex,claude,acp`, `cargo test -p arco-core conversation`, and the CPUI build. None could be run.

### C1-02 · Major · The approved wire contract is replaced by a different ad hoc one

- **Where:** `crates/arco-proto/src/conversation.rs:1-60`; `rpc.rs:398-444`; phase strings at `conversation.rs:183`, `:499`, `:652`, `:705`, `:834`, `:907-909`, `:939`.
- **Trigger:** any client following Appendix A/B or the amendments.
- **Evidence (code facts):**
  - Appendix A specifies about 26 methods and 2 events, with `Op`, `Phase` (the 10 lower-case values), `Approval` and `Preview{previewId, sections, permissions…}`, plus `{storeId, clientMessageId}` keys.
  - The code has 7 different methods: `targets({cwd})->Target[]`, `preview(Intent)`, `submit(Intent)->ThreadResult`, `cancel({threadId})`, `usage`, `page` and `acknowledgeUnknown`.
  - The phase values `accepted` and `acknowledged` are outside the closed enum. There is no CHECK constraint, no hold-reason set and no `Op` return.
  - `usage` and `page` return untyped `serde_json::Value` (`:947-1016`) rather than arco-proto types.
  - Error codes differ from Appendix B. Budget pauses return `bad_request` (`:143`, `:649`, `:891`) instead of a hold. `"Takeover cancelled"` and `"Target unavailable"` use `bad_request` instead of a cancelled phase or `auth_required`/`agent_unavailable`. Duplicate managed keys return `delivery_unknown` (`:897`) instead of the operation's disposition.
  - `docs/API.md` accurately lists the 7 implemented methods. The generated browser bindings are unaffected (the new types do not derive TS).
- **Consequence:** these required capabilities are missing: store health, recovery and reset, membership lookup and events, queued review, labels, grants and revocation, policies, receipt lookup, release decisions (continueWithoutResend / sendAgain / acceptSettings), continueAll, and overlay update. No design revision approves the substitution.
- **Fix:** implement Appendix A/B, or get a revised contract approved first. At minimum: typed DTOs, a closed `Phase` with a DB CHECK, `Op` and receipt returns, and the documented error mapping.
- **Verification gap:** contract tests in `arco-proto`/`arco-core`.

### C1-03 · Major · The store has no versioning, health check or recovery, yet every send depends on it

- **Where:** `conversation.rs:34-79`, `:334-346`; `service.rs:167-172`; `sessions.rs:1459-1470`.
- **Trigger:** `conversations.sqlite3` exists (created by any preview, any Σ click or any takeover) and is corrupt, locked by another process for more than 5 s, or unreadable.
- **Evidence:**
  - *Code facts:*
    - The path is `ARCO_HOME/conversations.sqlite3`, not `conversations/conversations.db`. There is no marker or store ID, no `user_version`, no WAL, no backup before migration and no reset journal.
    - `schema()` runs every `CREATE … IF NOT EXISTS` on each new connection, and each ledger call opens a new connection.
    - `has_routes` becomes true whenever the file exists. `send_inner` then calls `admit_native` for every thread, including unbound ones. That opens the database and takes an IMMEDIATE lock before deciding the thread is unbound.
    - Any error propagates with `?` as `internal`.
  - *Inference:* after a single preview or Σ click, every later Arco process pays a blocking-pool SQLite open and the schema statements per send, with no way to recover from a broken file.
- **Consequence:** unbound native sends are no longer independent of the new store. The design's "Initialization and recovery" steps 1–5 are missing.
- **Fix:**
  - Implement Appendix C initialization, the health probe and reset.
  - Keep one owner connection behind a bounded writer.
  - Resolve membership from an in-memory index so unbound sends never touch SQLite.
  - Expose store health and reset in the UI.
- **Verification gap:** V5 fault cases (corrupt, missing or locked file) and an unbound-send latency comparison against 1.0.

### C1-04 · Major · "Never send twice" and outcome classification are not implemented

- **Where:** `sessions.rs:534-545`, `:1539-1541`; `service.rs:1292-1311`; `conversation.rs:705-708`, `:725`, `:744`, `:905-910`; `sessions.rs:1473-1475`, `:1678`.
- **Trigger:** an agent returns `AuthRequired` after the write; an ACP error arrives after the write; a definite failure happens before sending but after the fence; the bookkeeping write fails after a successful native send.
- **Evidence (code facts):**
  - **(a) Auth retry can resend.** A fresh destination goes through `Core::start` → `user_agent_call_on`. After `AuthRequired` and a successful `recover_auth`, that calls `agent.start(StartRequest{content})` a second time. Resumed and plain managed sends go through `send_now` → `user_agent_call`, which retries `session.send` the same way. The design requires at most one submission per attempt, including authentication retries.
  - **(b) Acceptance is recorded on a local write.** `settle_native` maps `Ok` to `accepted`. For queued sends that means queue custody only; for Claude and ACP it means a successful pipe write. Every error other than `DeliveryUnknown` becomes `rejected`, including ACP -32603, which the design maps to unknown.
  - **(c) Definite pre-send failures freeze the route.** "Model no longer available", a failed option change and launch errors are recorded as `unknown` (`:705`). That freezes the whole route behind the `one_dispatch` index until the user finds the Σ "I checked history" unlock. The native view shows only the generic busy text.
  - **(d) A successful send can be reported as an error.** If the final ledger write fails (`:707`) or `settle_native` fails, the RPC returns that error and discards the successful native result. CPUI then keeps the draft and shows an error after the message was delivered.
  - **(e) Steer plus drain can duplicate.** A managed `steerQueued` that returns `delivery_unknown` leaves the entry queued, and the automatic drain can send it again (1.0 behaviour; design rule 3 requires a hold).
- **Fix:**
  - Add a managed single-submit path with retries disabled.
  - Classify outcomes per adapter (proof, rejection, unknown).
  - Record definite pre-send failures as rejected.
  - Return the native result and record unknown when bookkeeping fails.
  - Put uncertain steers on hold.
- **Verification gap:** a fake agent returning `AuthRequired` after the write; the ACP error matrix; killing Core between the native send and the ledger update.

### C1-05 · Major · Reservation while a turn runs, stop and queue order do not work in practice

- **Where:** `conversation.rs:510-533`, `:586-590`; `backend.rs:911`; `application.rs:2301-2302`, `:2620-2635`; `completions.rs:655-664`; `sessions.rs:1683-1719`, `:2584-2589`.
- **Trigger:** taking over from A while A's turn is running, or while A has held queued input.
- **Evidence:**
  - **(a) Approval is checked before the wait** (code fact). The approval is compared at `:516` before waiting at `:525`. The handoff and `through` come from the pre-wait snapshot. While A streams, the digest changes and the result is busy. CPUI keeps the stale preview and resubmits the same digest (`:2622-2628`), so the user loops. If the digest happens to match, B receives a handoff without A's final turn. The design says to defer review until the barrier releases.
  - **(b) CPUI times out after 30 s** (code fact). The CPUI backend gives `conversations.submit` the default 30 s deadline, then reports `delivery_unknown` and moves the thread to recovery. "Cancel pending takeover" disappears. The remaining "× Cancel takeover" only removes the local selection. *Inference:* Core still dispatches to B later, after the user believes they cancelled.
  - **(c) A held queue blocks forever** (code fact). The wait needs `!has_work()`, which includes a non-empty queue. A held queue never drains: a failed drain, a closed session, or the new managed stop (`sessions.rs:1697-1706`) all leave it held, so the takeover waits indefinitely. Meanwhile `interrupt` cancels the reservation (`:1693`), so "stop A, then switch" is impossible.
  - **(d) The reservation lives in memory only.** It is the `route_gate` lock. Later submissions are rejected as busy instead of being queued behind the switch.
- **Fix:**
  - Do the final review after the barrier.
  - Make the reservation a durable queued operation returned at once, or give the method a long deadline plus a status channel.
  - Make the CPUI cancel button call `conversations.cancel`.
  - Park held A entries per Appendix B rule 4.
- **Verification gap:** V4 cases; a CPUI run with a source turn longer than 60 s.

### C1-06 · Major · Token accounting is wrong

- **Where:** `conversation.rs:54-63`, `:786-847`, `:879`, `:896`; `acp/session.rs:1548`; `claude/session.rs:1207-1236`; `claude/history.rs:739-750`; `sessions.rs:2003-2013`.
- **Trigger:** normal use of ACP or Claude, queued sends, side questions, or a model change.
- **Evidence:**
  - *Code facts:*
    - `observe` treats `ThreadUsage.total` as a lifetime cumulative counter per thread.
    - ACP overwrites `total` with the latest turn's counters.
    - Claude's live `total` is the process's `modelUsage`; its history `total` is the sum over the whole transcript.
    - A decrease is ignored and the high-water mark stays (the test at `:1117-1139` encodes this).
    - The whole delta between samples goes to the last `TurnEnd` only.
    - The model is taken at sample time (`:831`), and `admit_model_change` does not sample before a change.
    - Only the newest `accepted` operation per thread is corrected (`:832-836`). Side questions are `accepted` immediately, so they can absorb that correction.
    - `exposure` is lifetime with no reset, and mixes estimates with measured values.
  - *Inference:*
    - Example: ACP turns of 1000, 900, then 1500 input tokens record only +500.
    - Every uncorrected operation leaves `(context+content+64)×3+1024` phantom tokens, about 300k at a 100k context, and these pile up.
    - The result is spurious "Token/Model budget paused" errors with no reset path.
- **Consequence:** requirements 3.1, 3.3, 3.4 and 3.5 are unmet; budget pauses fire wrongly.
- **Fix:**
  - Capture per-adapter observations before the legacy conversion (the design's `CounterKind`).
  - Key meter cursors by binding, stream and counter reset (amendment 6).
  - Settle each operation from its own turn.
  - Keep estimates and measurements in separate columns.
  - Add measured totals per conversation and per model.
- **Verification gap:** V7 fixtures. I inferred the ACP and Claude semantics from adapter code; no live check.

### C1-07 · Major · A model budget blocks model changes on unbound threads

- **Where:** `sessions.rs:1730-1733`; `conversation.rs:850-871`.
- **Trigger:** any model budget exists, and the user changes the model on an unbound thread.
- **Evidence (code facts):**
  - `set_option` calls `admit_model_change` for every thread once `has_routes` is set.
  - `route()` returns a default route for non-members.
  - The check then returns busy for any running thread whose new model has a limit. Otherwise `check_model(...,1)` returns `bad_request("Model budget paused this send")`.
- **Consequence:** this changes 1.0 `threads.setOption` for unbound threads, violating "Managed conversations only" and "keep unbound native behavior". It also contradicts API.md's "covers managed sends".
- **Fix:** return early when the thread is not a member.
- **Verification gap:** a unit test with an unbound thread and an exhausted model budget.

### C1-08 · Major · Coverage advances over content that was never delivered

- **Where:** `conversation.rs:586-590`, `:698-700`, `:182-214`, `:224-227`; `sessions.rs:3016-3021`.
- **Trigger:** a handoff with omissions, an edited handoff, a rollback on a member, or a chain of three agents.
- **Evidence:**
  - *Code facts:*
    - `through` is the source's last ordinal at preview time, even when items were omitted (budget, filter, multi-block, or outside the 96-item window).
    - No coverage is recorded when the user edited the handoff.
    - Ordinal is `index + 1`, so positions are reused after a rollback.
    - `strip_prior_handoffs` removes A's handoff from B's messages before a B→C handoff.
    - Rollback is not fenced for members.
  - *Inference:*
    - Omitted A content is never offered to B again.
    - Edited handoffs get re-offered, which is repeated injection.
    - New A items after a rollback with ordinals at or below the cursor are skipped.
    - C never receives A's context.
- **Fix:** use verified turn anchors and span-level coverage with holes, record coverage for the edited representation, add epochs on rollback, and track provenance for multiple hops.
- **Verification gap:** V6 rollback and multi-hop cases.

### C1-09 · Major · The handoff is not the required structured summary

- **Where:** `conversation.rs:216-282`, `:352`.
- **Trigger:** any cross-tool takeover.
- **Evidence (code facts):**
  - Only the last 96 items are read; the earliest user messages, usually the original goal, are never included.
  - User messages with more than one block are dropped entirely (`:249-256`).
  - Tool evidence is just `"{kind:?} · {status:?}"`, with paths, commands and exit codes deliberately removed (`:230-242`).
  - The secret filter `contains("sk-")` drops ordinary text such as "task-", "disk-" and "risk-", and misses most real credential formats (`:263-266`).
  - There are no goal, constraint, decision or next-step sections, and plan status is not included.
- **Consequence:** requirement 2.4 is not met, and goals can disappear without the user seeing which ones.
- **Fix:** implement the design's ranked extraction (earliest user messages, pins, failures, edits with locations, commands with exit codes, plans), a proper credential filter, and an omission list in the preview.
- **Verification gap:** V6 tier fixtures.

### C1-10 · Major · Takeover can widen permissions without review

- **Where:** `conversation.rs:663-670`, `:711-746`, `:311`; `arco-proto/src/conversation.rs:40-52`.
- **Trigger:** the source is in plan, read-only or a narrow sandbox, and the destination's defaults, or the user's own agent config, are wider. Or the user resumes a member whose earlier options are wider.
- **Evidence (code facts):**
  - A fresh destination starts with only `{model_option: model}`.
  - A resume checks only the model option.
  - The preview carries no permissions.
  - `normalize_option_danger` is never compared between source and destination.
- **Consequence:** violates AGENTS.md "Never silently grant broader access" and the design's adapter-contract permission checks.
- **Fix:** compare effective mode, sandbox and approval options; carry over comparable narrow settings to the start; pause for explicit review when access is wider or unknown.
- **Verification gap:** V3 "plan to write" and dangerous-default cases.

### C1-11 · Major · No logical row, and new destinations are visible at once

- **Where:** `sessions.rs:593-596` (reached via `conversation.rs:663-672`); `application.rs:1756-1765`; `SECURITY.md:58-60`.
- **Trigger:** a takeover to a fresh destination.
- **Evidence (code facts):** `Core::start` immediately calls `thread_changed`, `publish_projects` and `request_index`. CPUI adds the destination as a separate row. There are no membership events.
- **Consequence:**
  - The "one stable timeline" requirement is only partly met.
  - Paired devices see the new thread, handoff included, and can answer its approvals before confirmation.
  - SECURITY.md says new destinations stay hidden until confirmed; that is not true.
- **Fix:** implement candidate hiding and a logical row, or correct the documentation and treat this as a known gap.
- **Verification gap:** V1/V3 visibility checks.

### C1-12 · Major · Switching back is permanently impossible if the bound member is gone

- **Where:** `conversation.rs:41-43`, `:97-103`, `:392-396`, `:534-536`, `:583-585`.
- **Trigger:** the member for an agent is deleted, cannot resume, or is busy.
- **Evidence (code facts):**
  - `UNIQUE(root, agent)` allows one member per agent, and `route()` always picks it.
  - `thread()` returns not_found for a deleted thread; `ensure_idle` returns busy when `!resumable`.
  - There is no way to start a fresh binding with visible missing context, and no way to detach the member.
- **Consequence:** neither preview nor submit to that agent ever succeeds again for this conversation.
- **Fix:** offer a fresh binding with a visible gap, and allow replacing a member that is a tombstone.
- **Verification gap:** a unit test with a deleted member.

### C1-13 · Major · Budget warnings and configuration are incomplete

- **Where:** `conversation.rs:448-451`, `:697`; `completions.rs:685-708`; `application.rs:2605-2617`.
- **Trigger:** any managed send after a limit is set.
- **Evidence (code facts):**
  - The warning is computed only inside the preview, never for ordinary sends or when a threshold is crossed.
  - Limits can be entered only in the takeover panel and are saved only when a takeover succeeds.
  - Smart is fixed at 6000 instead of adjustable from 4k to 8k.
  - There is no way to view, clear or reset model exposure.
- **Consequence:** requirement 3.6 is partly met. Combined with C1-06, the user cannot recover from a pause.
- **Fix:** add a policy surface (`setBudget`/`policies`), warn once per threshold, add period reset and an adjustable smart tier.
- **Verification gap:** V7.

### C1-14 · Minor · Managed queue controls differ from the design

- **Where:** `sessions.rs:1463`, `:1613-1625`, `:1645-1658`, `:1697-1706`.
- **Evidence (code facts):**
  - The desktop (device key `"local"`) cannot edit or steer a paired device's entry; the design says the desktop may manage all entries.
  - Stopped holds can only be discarded; there is no resume (amendment 9).
  - Every send is refused until all held entries are gone.
  - Busy text is generic instead of "Inactive conversation member", "Held messages are waiting" and similar.
- **Fix:** let the desktop manage all entries, add resume for stopped holds, and use specific messages.

### C1-15 · Minor · Documentation and claims are inaccurate

- **Where:** `docs/API.md`, sections "1.1 desktop conversation methods" and "Design targets under review"; `SECURITY.md:56-60`.
- **Evidence:**
  - They describe behaviour that does not exist: hidden candidates, desktop-only provisional approvals, separate streams, rejection of stale interrupts, holds for uncertain steers, priority for access reductions, and specific busy messages.
  - Result schemas for `usage` and `page` are only described in prose.
  - `preview` is said to take "Intent without approval", but `clientMessageId` is mandatory.
  - "Model budget covers managed sends" is contradicted by C1-07.
- **Fix:** label these as not implemented, or implement them.

### C1-16 · Minor · CPUI interaction gaps

- **Where:** `application.rs:2487-2495`, `:2620-2635`; `completions.rs:114-125`, `:305-328`, `:485`, `:722`.
- **Evidence:**
  - The stale preview is not cleared after a busy reply.
  - If `conversations.targets` fails or the connection drops, `unresolved_model()` stays true for that owner, so every non-empty `@` send is blocked.
  - Models are listed before files, so pressing Enter on `@o` can pick a model.
  - There is no undo to restore the typed query.
  - The approval flag is consumed before early returns.
  - The "account" shown is a plan label, and the cross-account notice appears on every cross-tool takeover regardless of account.

### C1-17 · Minor · Edge cases around content

- **Where:** `conversation.rs:596`, `:606-619`.
- **Evidence:** a handoff placed before a body that starts with `/command` changes the command's meaning; the design says to disable the transfer in that case. A File block whose path is not typed in the text is rejected.

### C1-18 · Minor · Hygiene

- **Line endings:** the added `pub mod conversation;` (`arco-proto/src/lib.rs:802`) and `mod conversation;` (`arco-core/src/lib.rs:47`) end with CRLF, although `.gitattributes` sets `eol=lf`. Both are placed after functions instead of with the other module declarations.
- **Probable clippy failure:** `for i in 0..4` at `conversation.rs:818` will likely trip `needless_range_loop`, and CI runs clippy with `-D warnings`. I inferred this; I did not run clippy.
- **Formatting:** several long statements in `conversation.rs` are not rustfmt-formatted; rustfmt skips statements that contain long strings.

### Areas checked with no findings

- **Version metadata:** 1.1.0 is consistent across the root manifest, the CPUI manifest, Tauri, the web package, and both lockfiles (12 root and 10 standalone Arco packages).
- **`PROTOCOL_VERSION`:** unchanged.
- **Browser bindings:** unchanged.
- **Persisted state:** no 1.0 data is rewritten; downgrading leaves native threads intact.
- **Foreign stores:** stay read-only.
- **Remote authorization:** every `conversations.*` method calls `client.desktop()` in Core. Beyond C1-14, there are no findings.

## 5. Claims in `implementation.md` that are wrong or overstated

- **"per-thread dispatch exclusion":** the exclusion is per route, through the unique index `one_dispatch ON operation(root)`.
- **"The managed ledger records native API acceptance":** it records a local write or queue custody (C1-04).
- **"New Rust cases cover…":** they cannot compile (C1-01).
- **"Native totals are sampled… Multiple turns between samples… need reconciliation":** this understates the problem. For ACP even a single turn is measured wrongly, and Claude's live and history totals use different baselines (C1-06).
- **Unacknowledged deviations:** the record presents the change as implementing "the local extension". It never says that Appendix A/B/C, store recovery, candidate hiding, permission comparison and the adapter single-submit contract were replaced or left out (C1-02, C1-03, C1-04, C1-10, C1-11). It also does not mention the CPUI 30 s deadline (C1-05).
- **Admitted gaps that do break requirements:** the in-memory reservation (1.14), ordinal coverage (1.6 and 2.9), and sampled totals (3.1 and 3.3).

## 6. What the change gets right

- The `conversations.*` methods are desktop-only, enforced in Core.
- The protocol version, native payloads and bindings are unchanged.
- The ledger is a separate file and does not touch existing data.
- The handoff is a separate first block, and the body's bytes are untouched.
- The `@` chip removes only the typed query span.
- Explicit preview and approval are required.
- Receipt plus fingerprint deduplication is in place, and `recoverOnly` never replays.
- An unknown outcome freezes the route instead of falling back.
- An inactive member is refused, so there is no silent send to the old model.
- Approvals and interrupts are not blocked by the reservation.
- Admission is atomic in IMMEDIATE transactions with checked arithmetic.
- All database work runs in `spawn_blocking`, and every read is bounded.
- Adapter validation reuses each adapter's own encoder.
- Removal of earlier handoff prefixes checks a digest and stays on UTF-8 boundaries.
- Paste, code-span, email and escape triggers are handled, and stale replies are ignored by epoch.

## 7. What I could not check

- No build, test, clippy or rustfmt run; these were not allowed and no build host was available.
- CPUI SDK calls were checked only against how the baseline uses them.
- How live agents treat multiple text blocks and slash commands.
- Whether Claude's `modelUsage` resets per process; this is inferred from the code.
- The exact CPUI recovery-banner flow after a timeout.
- Rendered UI, performance, and the model and effort actually applied on the server.