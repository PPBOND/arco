# C4 code review: Arco 1.1.0 conversation takeover

**Verdict: CHANGES REQUIRED.** I found no blocking issues. There are 5 new major findings, all in metering and budgets (this round's focus), plus 8 new minor ones. Several earlier major items remain open.

I wrote nothing, built nothing, ran no tests and started no agents. Every check below is static reading of the frozen tree.

## 1. Identity evidence, hashes, worktree state

**Model ID in my system prompt** (quoted): "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."

```
$ claude --version
2.1.346 (Claude Code)
$ printenv CLAUDE_EFFORT
max
```

- **Model = Claude Opus 5.5:** confirmed as configured and sent, not as served. In this session's transcript, every api-request entry that names a model names `claude-opus-5-5` (about 107 entries, none naming another model). The count is slightly inflated because my own grep commands are logged too.
- **Effort = max:** confirmed as requested and sent, not as applied. `CLAUDE_EFFORT=max` is set and every api-request entry carries `effort: max`. Responses do not echo effort.

**Hashes, all identical at start and end of the review:**

| Item | Value |
|---|---|
| Design `docs/conversation-takeover.md` | `574c664f…02ed3`, 629 lines, matches |
| HEAD | `d47a1dc2852aa2d6fee03e96546c2f3b40294087` |
| `git diff --binary \| sha256sum` | `780ddb3417018f38270ed943115914b00bd619416f3ba040e581e6cf053a7a39` (31 files, +2277/−91) |
| Core `conversation.rs` | 4395 lines, `a70cb8a3…c27d` |
| Proto `conversation.rs` | 258 lines, `f1fba26c…d86f` |

**`git status --short`, identical at start and end:** 31 modified tracked files, the same list the brief gives, starting with `Cargo.lock` and ending with `docs/agents/claude-notes.md`. Untracked: `crates/arco-core/src/conversation.rs`, `crates/arco-proto/src/conversation.rs`, `docs/conversation-takeover.md` and `docs/evidence/conversation-takeover/`.

## 2. Verdict

**CHANGES REQUIRED**
- **Blocking:** none.
- **New major:** C4-01 to C4-05.
- **New minor:** C4-06 to C4-13.
- **Still open from earlier rounds (major):**
  - C2-03 / C1-06: unmeasured costs stay charged permanently.
  - C2-04: turn matching is still by item position.
  - C1-04(c): launch or sign-in failures freeze the conversation as `unknown`.
  - C1-08: multi-hop handoff is still bounded and partial.
  - C1-13: no model-budget view, reset or warning.

## 3. Recheck

All line numbers are in this worktree. `conversation.rs` means the Core file unless stated otherwise.

### C3 findings

| ID | Status | Evidence | Still missing |
|---|---|---|---|
| C3-01 | Resolved (static) | The refresh code now sits in the `Pending::Sent` arm with `method`/`params` bound (`application.rs:2439-2474`). It clears consent (`:2447-2454`) and asks for a new preview with a fresh key (`:2471-2473`). | Compile evidence is only the implementer's vm2 record. |
| C3-02 | Resolved | Commands, exit codes, "exit unknown" and redacted output tails (`conversation.rs:559-636`, `:542-557`). Error notices, past permission outcomes and abnormal turn ends (`:736-761`). | Changed files show file names only, no directories. |
| C3-03 | Resolved | Users first, newest first (`:661-668`); only the latest plan (`:717-726`). | A user message over 64 KiB is dropped whole (`:679-682`). The design's "four earliest user messages" are not seeded. |
| C3-04 | Resolved | Order: user 0, failures 1, change 2, command 3, plan 4, assistant 5 (`:629-635`, `:706`, `:765`). The same order applies across sources (`:1187-1197`). Keyword labels are gone. | — |
| C3-05 | Resolved | JSON-lines rows (`:806-811`), header and parser (`arco-proto/src/conversation.rs:209-225`), checked by Core before dispatch (`:1456-1476`). | Accounts of earlier members are not shown (C4-12). |
| C3-06 | Partly | Keys no longer hash item or turn IDs (`:532-540`), but still include the native ordinal. | ACP live and replay ordinals differ (disclosed). The test keeps the ordinal fixed (`:3702-3706`). |
| C3-07 | Resolved, with a side effect | Codex reports acceptance at turn/start (`codex/session.rs:321-326`). ACP uses its reply (`acp/session.rs:277-292`). Coverage is recorded on acceptance (`:1976-1983`). Claude confirms when there is output (`claude/session.rs:1188-1192`). | The Codex change causes the reserve leak in C4-01. |
| C3-08 | Resolved | Handoff blocks are stripped regardless of phase (`:478-484`), legacy prefixes for all phases (`:448-464`), forks via their origin (`:1032-1035`, `:1076-1078`), header skipped in extraction (`:705`). | — |
| C3-09 | Mostly | Route hold on proven rejection (`:1947-1959`). Custody keeps the handoff and body: the handoff is inserted at `:1555` before the custody body is serialized at `:1587`. Notice (`:2585-2606`), choice via acknowledge (`:2817-2885`), recovered context in CPUI (`application.rs:2883-2909`). | — |
| C3-10 | Resolved | The title skips the handoff block (`sessions.rs:525`). | — |
| C3-11 | Resolved | `:2143`, `:2174`, `:2238-2254`; test `:3792-3822`. | The turn that triggers the rebase is itself unmeasured and keeps its estimate (acceptable quarantine). |
| C3-12 | Resolved | `:159-190`: hold reasons are a set, `recovery` is added, `possible` is not promoted, superseded custody is cleared, unknown custody stays private. | `Op.reasons` is still empty (C2-14). |
| C3-13 | Resolved (heuristic) | `:500-519`; edited quotes are refused if redaction would change them (`:1469`); test `:3710-3735`. | Harmless prose such as "token: 4096" also gets redacted. |
| C3-14 | Resolved | Disclosure text (`completions.rs:904-905`); `Handoff` rows in the segment page (`:2935-2951`); document renderer (`document.rs:716-724`). | — |
| C3-15 | Resolved | Preview runs in a spawned task (`rpc.rs`); a key is generated when missing (`:1291-1295`); the waiting record is deleted (`:1342-1351`). | — |
| C3-16 | Resolved | My scan found no host names, ports, transcript paths or UUIDs in the evidence documents. | — |
| C3-17 | Resolved | `:1755-1761`, `:2170`, `:3034-3038`. | — |
| C3-18 | Resolved | ACP `Ok` → Received (`acp/session.rs:101-105`); `Unknown` only from `possible` (`:1961-1967`); Received reconciles the route (`:2000-2013`); test `:3774-3789`. | — |
| C3-19 | Resolved | Original blocks are kept and reused (`application.rs:2755-2774`, `:2883-2909`); restore needs an empty draft (`:1481-1497`). | — |

### C2 findings still open after C3

| ID | Status | Evidence and what is still missing |
|---|---|---|
| C2-02 | Mostly | Preview waits, submit waits again, CPUI asks for a fresh review. Nothing is held between preview and approval: the gate drops when preview returns (`:1355-1370`). Sends to the source get busy while a preview or takeover waits (`sessions.rs:1483-1486`). |
| C2-03 | Partly; regressed for Codex | Unmeasured turns keep the ×3 admission estimate permanently: the only settle path is `:2361-2371`. The reserve leaks when a provider reply arrives before turn-end confirmation (C4-01). Stale `possible`/`confirmed` rows that still have a turn-match row keep estimate and reserve forever: restart skips them (`:174-176`) and so does reset (`:3220-3229`). Side questions use ×3 (C4-05). |
| C2-04 | Partly | Both matchers now take the newest row (`:2160-2163`, `:3020-3022`); managed steering is refused (`sessions.rs:1801-1806`). Matching is still `awaiting.first <= ordinal`. Problems: live ordinals stored before a restart are compared with replay ordinals after it; ACP keys repeat (C4-04); a Codex delta goes to the last turn end in the window (`:2275-2279`). So one missed confirmation moves usage to the next turn and model, while the missed turn keeps its estimate (counted twice in exposure). |
| C2-06 | Mostly | Late proof works (`:2032-2085`, `:2000-2013`). There is still no "send again (may duplicate)" decision. |
| C2-11 | Resolved | `:159-190`; preview runs in a spawned task. |
| C2-14 | Partly | `Op.reasons` is always empty (`:3270`). A duplicate managed key after restart returns `delivery_unknown` (`:2521-2526`). |
| C2-17 | Mostly | For earlier members, prefix stripping runs on an async worker (`:1177-1178`). It hashes every stored handoff length up to each message length (`:485-495`), so cost grows with the number of handoffs a thread has received. Coverage lookup reads only the latest 512 anchors (`:1062-1072`), so older coverage is forgotten and content can be offered again. |
| C2-18 | Resolved | The preview key is generated when omitted. |

### C1 findings still open after C3

| ID | Status | Evidence and what is still missing |
|---|---|---|
| C1-02 | Partly (unchanged) | `Op.reasons` is empty; "Target unavailable" returns `bad_request` (`:1520`); `sendAgain` and `acceptSettings` are absent. |
| C1-03 | Mostly (unchanged) | The reset rename loop has no journal (`:919-930`). |
| C1-04 | Partly | Part (c) is unchanged. A fresh destination starts through `submit_once` (`sessions.rs:556-557`), which turns launch or sign-in failures into `delivery_unknown`. The takeover is recorded `unknown` (`:1789-1822`), and the conversation is frozen until acknowledged. |
| C1-05 | Mostly | CPUI fresh review is fixed. The reservation is still not durable, and sends are busy during the wait. |
| C1-06 | Partly | See C4-01 to C4-05, C4-08 and C4-10. |
| C1-08 | Partly | Up to four earlier members (32 items each) are now consulted (`:1049-1060`, `:1162-1206`), so A→B→C carries some of A. Still bounded, with only an omission note. Edited sections never become coverage (`:786-804`). Rollback deletes all coverage involving the thread (`:3073-3102`). The coverage lookup is capped at 512 anchors. |
| C1-09 | Mostly | Tool evidence is fixed. The earliest goal is not seeded. |
| C1-10 | Mostly | Destination defaults are shown (`:1135-1159`). The reviewed access is checked before writing in all three adapters and in `send_now` (`arco-agent-api/src/lib.rs:73-87`, `codex lib.rs:383`, `claude lib.rs:456`, `acp lib.rs:878`, `sessions.rs:1622`). A plan or read-only source is still not carried over. |
| C1-11 | Not resolved (documented) | `SECURITY.md` discloses it. |
| C1-12 | Mostly (unchanged) | A non-resumable member that is not deleted still blocks takeovers to that agent (`:1532-1534`). |
| C1-13 | Partly (unchanged) | A model limit can be set only through the takeover intent (`:1615-1621`, `completions.rs:871-874`). There is no model exposure view, no model period or reset and no model warning. `setBudget` requires an idle thread (`:3187-3189`). |
| C1-14 | Mostly (unchanged) | Paired devices cannot release holds. |
| C1-15 | Mostly | New inaccuracies are listed in §6. |

### Judgement of the "Remaining differences" in `c3-response.md`

1. **Earlier members read from bounded tails.** Acceptable as partial with an omission note. The preview does not show those members' accounts (C4-12).
2. **Access checked from reported controls.** Acceptable with the existing disclosure.
3. **Fresh preview can prepare a session.** Acceptable only with a visible warning; today it is silent (minor).
4. **Multi-hop provenance, pins and membership API below the design.** Declared; acceptable this round only as documented deviations.
5. **Native rows and provisional destinations visible to paired devices.** Declared and disclosed (C1-11).
6. **Unknown fresh sessions without an ID need inspection.** Acceptable.
7. **Matching by dispatch ordinal.** Not acceptable as it stands. Combined with repeated ACP keys and ordinal drift after restart, it misattributes usage and leaks reservations permanently (C4-04, C2-04).
8. **Cache creation and strict enforcement.**
   - Cache creation *is* included in Claude input (`claude/session.rs:1598-1608`); only the separate breakdown is missing, which is acceptable.
   - Missing strict enforcement is acceptable only if the UI says so, and it does not (C4-07).
   - The real gap, not declared, is that Claude subagent and auxiliary usage is never counted (C4-02).
9. **Unmeasured terminal costs keep a provisional estimate.** Not acceptable in its current form. The estimate is sized with K=3, can never be closed, and survives a budget reset when the reserve also leaks (C4-01).

## 4. New findings

### C4-01 · Major · Reserves are not released for finished turns that a provider reply confirmed first, and a budget reset cannot clear them

- **Where:**
  - Core: `conversation.rs:1968-1975` (Received keeps `reserved`); `:3034-3049` (`native_confirmation` deletes the turn-match row and releases only `WHERE phase='possible'`); `:2151-2157` and `:2176` (the release in `observe` is skipped once an attribution exists); `:2361-2370` (only a measurement releases); `:3220-3229` (reset baseline requires `reserved=0`); `:174-176` (restart release).
  - ACP: the reply goes out at `acp/session.rs:291`, before `complete_prompt` at `:312` emits the turn end and `TurnConfirmed` (`:636-649`). Turn usage comes from `usage_update` (`:697`, `:1588-1604`), which carries only window and cost (`docs/agents/acp-notes.md:56-57`).
  - Codex: Received at turn/start (`codex/session.rs:321-326`), `TurnConfirmed` at turn/completed (`:436-446`); Core returns early on a zero delta (`:2234-2236`, `:2266-2268`).
- **Trigger:**
  - (a) A managed ACP turn that ends normally (end_turn, max_tokens or refusal) with an agent that reports only occupancy.
  - (b) A Codex turn that is accepted but uses no tokens: it fails at the first model request, or is stopped before the first response. A usage-limit failure takes this path if Codex reports it as a failed turn (not verified live). A Codex counter decrease (quarantine) has the same effect.
- **Code facts:**
  - The Received reply moves the row to `confirmed` and keeps `reserved` = 1024.
  - `native_confirmation` then attributes the turn and deletes the turn-match row, but releases nothing because the phase is no longer `possible`.
  - Later `observe` calls skip the turn because it is already attributed.
  - Without counters, the row stays `confirmed` with `estimate = (C+U+64)×3` and `reserved = 1024`.
  - Reset excludes rows with `reserved>0`. Restart clears `reserved`, but the baseline is not recomputed.
- **Inference:**
  - For ACP the reply almost always reaches the ledger first: it is sent before the turn-end events, and its task needs no operations lock.
  - For Codex, Received is applied seconds before the turn ends.
- **Consequence:**
  - Example: ACP at 50k occupancy, 10 turns → about 1.5M provisional plus 10k reserved. A 1M limit pauses sends. "Start new budget period" still shows about 1.5M. Only a restart followed by a second reset clears it.
  - A Codex turn that consumed nothing (e.g., quota exhausted) at 150k context adds about 451k to both the conversation and the model budget. That can block the manual takeover the user then needs (`:1609-1621`).
  - This contradicts the design: "Replace the hold with measured or visible provisional cost at settlement, or release on proven rejection" and "carry outstanding exposure … until settlement".
- **Fix:**
  - Release `reserved` whenever a turn end is attributed, in phase `possible` or `confirmed`.
  - For Codex, settle an unchanged cumulative total across a confirmed turn as a measured zero; later deltas still add to that turn.
  - Compute the reset baseline from terminal or attributed state, not from `reserved=0`.
  - Add an explicit "close provisional charge" action.
- **Verification gap:**
  - A Core case: `possible` → Received → `native_confirmation`. Run it once with an ACP turn end that has no usage and once with unchanged Codex totals. Assert `reserved=0`, then reset and assert `spent=0`.
  - Live runs with an occupancy-only ACP agent and a Codex usage-limit failure (not done).

### C4-02 · Major · Claude turns exclude subagent and auxiliary usage, yet are recorded as fully measured

- **Where:** `claude/session.rs:1223` (turn usage = `result.usage`), `:1224-1253` (`modelUsage` feeds only the session total), `:1294-1298`; `docs/agents/claude-notes.md:50`; Core `conversation.rs:2280-2284` and `:2361-2370`.
- **Trigger:** a managed Claude turn that runs Task subagents or auxiliary model calls.
- **Code facts:**
  - The repository's own Claude notes say `result.usage` "covers the main agent loop for that turn" and that the cumulative `modelUsage` "includes subagents and auxiliary calls".
  - Core settles non-Codex turns from the turn-end usage only (cost = input + output), with source `nativeTurn` and no partial flag. `modelUsage` is never used for metering.
  - All of a turn's usage is attributed to the operation's model, so auxiliary models never appear in the per-model totals.
- **Inference:** the missing amount depends on subagent use and can exceed the main loop.
- **Consequence:** conversation and model budgets under-count silently, and per-model statistics are wrong. This contradicts requirement 3 and the design rules "Reconcile result and modelUsage only with proven scope" and "Preserve … partial observations … separately".
- **Fix:** derive per-turn, per-model amounts from the deltas of cumulative `modelUsage` within one Claude process, rebasing when the totals drop on a process restart. Keep `result.usage` for reconciliation. Alternatively, mark the turn partial whenever `modelUsage` grows by more than `result.usage`.
- **Verification gap:** a fixture whose `modelUsage` growth includes a subagent model; a live Claude Task run (not done).

### C4-03 · Major · Live Claude reservations use the whole previous turn's summed input as the context size

- **Where:**
  - Core: `occupancy` (`conversation.rs:419-422`), `reserve` (`:426-433`), used in plain sends (`:2439`), takeovers (`:1570-1577`) and previews (`:1124`, `:1227`).
  - Claude adapter: `claude/session.rs:1223`, `:1254-1256`, `:1598-1608`.
  - For contrast, the history reader sets `context_used` from the last assistant request (`claude/history.rs:713-719`).
- **Trigger:** a managed Claude thread with a limit set, after any live turn that made several requests.
- **Code facts:**
  - The live adapter sets `last_turn` to `result.usage`, which is summed over all requests in the main loop. Its input includes cache reads and cache creation. It has no `context_used` and no `context_window`.
  - `occupancy()` falls back to `last_turn.input`, and `reserve()` multiplies by 3.
- **Example:** 20 requests at 60k context → input ≈ 1.2M → reservation ≈ 3.6M. A 2M limit then pauses the next message ("Token budget paused this send"), even though that turn may cost far less.
- **Further effects:**
  - If the turn ends up unmeasured, the inflated estimate becomes the permanent charge.
  - Live Claude destinations get no capacity clamp for the handoff, because window and usage are missing.
- **Consequence:** spurious budget pauses. The design defines C as "current occupancy or last credible request input".
- **Fix:** track the last main-loop request's usage in the live adapter (input + output), as the history reader does, and use that as `context_used`.
- **Verification gap:** a unit case with a summed live `last_turn`; a live multi-tool Claude turn with a limit set.

### C4-04 · Major · ACP attribution keys repeat across Arco restarts

- **Where:**
  - ACP: the live instance counter starts at 1 in every process (`acp/session.rs:32`, `:211-215`); ids `acp:{instance}:{kind}:{counter}` (`:1348-1351`); turn ids (`:909-910`, `:1198-1199`); the turn end carries the turn id (`:1353-1358`); each attach creates a new live session (`acp/lib.rs:930-937`).
  - Core: `UNIQUE(thread,turn)` (`conversation.rs:259-260`); attribution checks at `:2150-2157`, `:2291-2298` and `:2999-3016`; restart release at `:174-176`.
- **Trigger:**
  - A managed ACP thread and an Arco restart, after which the first live ACP session gets the same instance number again.
  - With `session/resume` (no replay), the per-session counter restarts at 0, so the first turns after restart reproduce earlier keys systematically.
  - With `session/load`, replayed updates also consume ids, so collisions are only coincidental (inference).
- **Code facts:**
  - When the key already exists, `observe` skips the turn end, and `native_confirmation` acts on the old operation instead of the new one.
  - The new operation's turn-match row is never consumed.
  - Restart does not release rows that still have a turn-match row.
  - The late-proof insert is also ignored for that key.
- **Consequence:**
  - The new operation's estimate and reserve leak permanently, and the operation stays `confirmed`.
  - If the agent reports counters, the new turn's usage overwrites the old operation's meter row and cost, so per-turn and per-model figures become wrong.
  - Budgets pause on phantom exposure.
  - This contradicts the design: "For true deltas require unique IDs", contribution keys tagged by native turn key, and amendment 6 (key meter cursors by binding, stream and counter reset).
- **Fix:** scope keys by runtime generation or a random per-live-session nonce, or include binding and generation in the attribution key. Treat an existing attribution that belongs to a terminal operation as a collision when a newer pending operation exists.
- **Verification gap:** a test that pre-inserts `(thread, "acp:1:turn:2")` for a settled operation, then adds a new pending operation and a turn end with the same key, and asserts the new operation gets attributed. Live: a resume-capable ACP agent across a restart.

### C4-05 · Major · Side questions are reserved with K = 3 and charged that amount permanently

- **Where:** `conversation.rs:2439` (the same `reserve()`, ×3), `:2516` (`possible`), `:2533` (no turn-match row), `:2615-2627` (on success `settle_side` keeps the estimate as `confirmed`); `sessions.rs:2278-2302`; the reply carries no usage (`claude/session.rs:778-784`). Design: lines 197 and 222.
- **Consequence:** each side question permanently adds 3×(C+U+64) — about 450k at 150k occupancy — instead of the design's `ceil(C_side+U+M)+O_side`. This causes spurious pauses and appears only in the aggregate "Estimated" figure. The design's V7 case "Verify a side question with K = 1" is unmet.
- **Fix:** use K = 1 for side questions, label the charge as a side-question estimate, and optionally reconcile it from the `modelUsage` delta (see C4-02).
- **Verification gap:** a V7 case asserting K = 1.

### C4-06 · Minor · Budget periods: open rows go to the new period, the baseline can drift, and the Σ panel mixes period and lifetime figures

- **Where:** `:3220-3229`, `:370-376`, `:3327-3334`; `completions.rs:1138-1156`.
- **Facts:**
  - Rows still open at reset charge their later measured cost to the new period. The design says old holds stay with the original period and late adjustments go to that period (line 615).
  - If a baseline row's estimate later drops (late Codex measurement, late ACP rejection), `max(0, exposure − baseline)` hides that much new usage.
  - The panel shows period exposure next to lifetime "Estimated", "reserved" and model totals.
- **Fix:** record the policy period on each operation and keep per-period totals.

### C4-07 · Minor · The budget UI and docs never say the limit is not a hard cap, and model budgets are invisible

- **Where:** `completions.rs:755-765`, `:870-885`, `:1137-1219`; `conversation.rs:1264`; `API.md:149`.
- **Facts:**
  - Nothing tells the user that running output, tool loops, provider retries or late counters can exceed the limit. The requirement asks to "state clearly where a hard limit is impossible".
  - The preview label "spent + reserve" shows only the current spend, not this request's reserve.
  - Model exposure, model limit and model warnings are never shown, so "Model budget paused this send" cannot be explained.
  - Stored meter sources and partial or unmeasured turns are not displayed.
  - Missing per-model values print as `null`.
- **Fix:** add an explicit "pause limit, not a hard cap" statement, a model-scope view, and source and partial counts.

### C4-08 · Minor · Usage that matches no operation is dropped silently

- **Where:** `:2255-2258` (Codex counters advance first), `:2291-2298` (`continue` when there is no attribution).
- **Facts:**
  - Autonomous ACP turns and Codex turns without a matching operation lose their usage.
  - Codex usage made outside Arco on an inactive member is charged to that thread's next managed turn.
  - The design asks for an unallocated bucket and a gap flag (line 184).
- **Fix:** record the leftover amount in a per-conversation unallocated row and show the gap.

### C4-09 · Minor · The broader Claude confirmation changes 1.0 behavior for unbound threads

- **Where:** `claude/session.rs:1188-1192`, `:1213-1220`, `:1303-1305`; `sessions.rs:1195-1201`, `:2759-2768`.
- **Facts:**
  - The Claude adapter now sends `TurnConfirmed` for error results that produced output.
  - An error result whose stop reason is `max_tokens`, `model_context_window_exceeded` or `refusal` maps to MaxTokens or Refusal.
  - On unbound threads that now publishes a completion notification (`ThreadCompleted`), which 1.0 did not do.
  - `c3-response.md` discloses only the broken-pipe change for unbound sessions.
- **Fix:** limit the broader confirmation to managed sessions, or document the change.

### C4-10 · Minor · Model budgets are keyed by agent and option value, not by concrete model

- **Where:** `:2496-2503`, `:1615-1621`, schema `:200-202`.
- **Facts:**
  - Aliases such as `default` or `opus` and concrete model IDs are separate buckets.
  - The same model reached through two agents is counted separately.
  - There is one shared `unknown` bucket per agent, across accounts.
  - So a "Model token limit across conversations" can be bypassed by sending through an alias.
  - The design (line 191) asks for concrete model IDs and a hold when the model cannot be resolved. This was partly declared in `c1-response.md`.

### C4-11 · Minor · Estimates deviate from the design and tend to under-reserve

- **Facts:**
  - The token estimate has no 25% margin (`:414-417`).
  - Unknown or fresh occupancy is treated as 0 without any flag (`:1124`, `:1570-1577`, `:2439`). A fresh session's system prompt and tools are typically 10-20k tokens per request.
  - Queued messages are not re-estimated when they are dispatched (`:2689`).
  - The handoff is not limited by the remaining budget divided by K (`:1102-1133`).
- **Design references:** lines 172, 174, 195, 197.

### C4-12 · Minor · The preview does not show the accounts of earlier members it includes

- **Where:** `:1049-1060`, `:1162-1206`; source label `:1246-1254`; sections are labeled only by agent and model (`:650-654`).
- **Consequence:** text from a third account is forwarded under a generic consent. The design asks to list every source account and confirm cross-account transfer per source.

### C4-13 · Minor · Evidence inconsistencies

- `vm2-verification.md` reports 517/653 passes and desktop SHA `5a0b…` for an earlier tree, while `c3-response.md` reports 524/655 and `2cdec665…` for the frozen tree. The older record is not marked as superseded.
- The CPUI consent test sends the handoff text "Reviewed context" (`completions.rs:601-644`). Core would reject that text (`:1456-1461`), so the test never exercises a handoff format Core accepts.

### Areas examined with no findings

- **Exposure totals:**
  - Conversation and model exposure always equal the sum of `estimate + reserved` over their operations.
  - No update changes an operation's root, agent or model, and no operation row is deleted.
  - Triggers cover insert and every change of `estimate` or `reserved` (`:214-230`).
  - The rollup tables are kept in the same statements or transactions (`:269-287`, `:2320-2360`).
- **Racing admissions:** every admission tests and inserts inside one IMMEDIATE transaction on the single connection, so two requests cannot spend the same headroom, for conversations or models.
- **Codex cumulative logic:**
  - Duplicate and stale lower samples are ignored (`:4236-4279`).
  - A counter drop is quarantined and rebased only at a newly attributed turn end.
  - The synthetic context fill (all breakdown values set to zero) is treated as a drop, so it is never charged.
  - The single-response `last` value is never used.
- **Absent versus zero:** kept distinct through the meter and model rollups.
- **Repeats:** late proof and Received cannot double count (unique attribution; a measurement replaces the earlier value).
- **Arithmetic:** the reservation formula is checked, and costs saturate.
- **Unix kill order in `descendants.rs`:** process identity checks are kept, and the leader is still recorded first. No 1.0 regression; Windows is unchanged.
- **Claude broken-pipe change:** waits at most 2×300 ms, and changes `internal` to `agent_unavailable` with a redacted stderr tail. Retry behavior is unchanged.
- **Codex Received:** sent only while a managed submission is in progress. The new access check does nothing on unbound threads.
- **Handoff envelope:** the size is bounded, newlines are escaped, and the format survives ACP merging.
- **Desktop-only enforcement:** unchanged for all `conversations.*` methods.

## 5. Metering and budget model as implemented

**Tables:**
- `operation`: estimate, reserved, phase, agent, model, root.
- `route.exposure` and `model_budget.exposure`: maintained by triggers as Σ(estimate + reserved).
- `period`: baseline and warning latch; spent = max(0, exposure − baseline).
- `provisional`: lifetime sums of estimates and reserves.
- `awaiting`: turn matching by item position.
- `attribution`: one row per (thread, turn).
- `meter` and `model_total`: measured amounts per turn and per conversation, agent and model.
- `counters` and `stream`: Codex cumulative high-water mark and reset count.

**Admission:**
- R = (C + U + 64) × 3 + 1024.
  - C = `context_used`, else last-turn input, else 0.
  - U = text estimated as ASCII bytes ÷ 3 plus other bytes ÷ 2, 2048 per image, the path text for files; the handoff is included for takeovers.
- Conversation pause: spent + R > limit. Model pause: model exposure + R > model limit.
- Queued messages recheck only spent > limit at dispatch.
- A running model change is refused when the new model has a limit.

**Settlement per adapter:**
- A turn end is matched to the newest pending operation at or before its position.
- **Codex:** the delta of the thread's cumulative totals goes to the last turn end in the window.
- **Claude:** `result.usage` of the main loop.
- **ACP:** the last `usage_update` of the turn, which in practice carries only occupancy.
- When input and output are both present, estimate = input + output, reserve = 0, phase = `settled`. Otherwise the ×3 estimate stays permanently.
- Rejected or cancelled: 0/0. Unknown: kept. Acknowledged: estimate kept. Late proof: `confirmed`. Side questions: ×3 estimate kept.

**Warnings and resets:**
- Warnings exist only for the conversation. They latch on plain sends and on opening Σ, and re-arm on Save.
- Reset baseline = Σ estimates of rows with no reserve and a terminal phase.

**What the UI shows:**
- Σ panel: period exposure "incl. estimates and reserves", lifetime Estimated and reserved, measured input and output per model, the last 128 measured turns without their source, and segments.
- Takeover panel: current spend, warning flag, three budget fields.

**Where this diverges from the requirements:**
- No strict or non-strict policy, no option to exclude cache reads, no adaptive K, no model period, reset or warning.
- Claude subagent and auxiliary usage is not counted (C4-02).
- Side questions use K = 3 (C4-05).
- Permanent provisional charges with no way to close them (C2-03, C4-01).
- Attribution keys are not unique (C4-04).
- Matching is by item position (C2-04).
- No bucket for unallocated usage (C4-08).
- No separate cache-write breakdown.
- Model budgets are keyed by alias (C4-10).
- No statement that the limit is not a hard cap (C4-07).

## 6. Claims that are wrong or overstated

- **`c3-response.md`, "Unmeasured terminal costs retain a provisional estimate":** it omits that the 1,024-token reserve also stays for ACP successful turns and Codex zero-token turns, and that a reset cannot clear them (C4-01).
- **`c2-response.md` C2-03, "retain an estimate and release reserve":** false for turns confirmed by a provider reply (C4-01).
- **`c3-response.md` C3-07:** coverage on acceptance works, but the new Codex Received broke reserve release for zero-token turns (C4-01).
- **"Matching still uses a dispatch ordinal when there is no direct identity proof":** understated. The ACP native turn identity itself repeats across restarts (C4-04).
- **"The counter model lacks complete provider-specific cache creation":** cache creation is included in Claude input. The real gap is subagent and auxiliary scope (C4-02).
- **`API.md:149`, "Other adapters use the end-of-turn usage supplied by the reader":** does not say that Claude's figure excludes subagents. **`API.md:139`, "retaining outstanding exposure":** that exposure includes leaked reserves of finished turns.
- **C3-06 test claim:** the test changes ids but keeps the ordinal, so it does not show that real ACP replay is handled.
- **Tests that codify the permanent provisional charge:** `missing_first_count_does_not_shift_the_second_model` (asserts exposure 74 including an unmeasured estimate) and `finalization_waits_for_a_busy_ledger_and_releases_side_reserve` (asserts the side-question estimate stays). They match the code but encode behavior the design does not ask for.
- **`concurrent_model_admission_cannot_spend_the_same_headroom`:** exercises `check_model` plus a raw insert, not the production admission paths.
- **No test covers the order "Received, then turn-end confirmation".**
- **`vm2-verification.md` and the CPUI consent test:** see C4-13.

## 7. What the change gets right

- Exposure and rollups are maintained by triggers, so they cannot drift from the operation rows.
- Admission is transactional; racing admissions cannot overspend.
- Codex cumulative accounting handles duplicate, stale and reset samples. The synthetic context fill and the single-response `last` value are never charged.
- Absent and zero amounts stay distinct.
- Late proof and repeated events do not double count.
- All C3 handoff findings (C3-02 to C3-05, C3-08) are well addressed: quoted JSON-lines rows with escaping, users ranked first, real command and exit evidence, strict validation before dispatch.
- Rejection holds, the private custody of approved handoffs, startup reconciliation and the C3-01 compile fix are all present.

## 8. What I could not check

- **Builds and tests:** forbidden; all compile and runtime assessments are static, and the vm2 results are the implementer's record.
- **Live provider behavior:**
  - whether Codex restores cumulative totals when a thread is resumed (if not, each resume quarantines one turn);
  - whether Codex reports usage-limit failures as accepted turns;
  - whether any ACP agent puts token counts in `usage_update` (if they are session-cumulative, the meter would over-count);
  - which ACP agents use `session/resume` (this decides how often C4-04 occurs);
  - how large Claude subagent usage is in practice.
- **Timing:** the exact interleaving of the reply task and turn-end confirmation (inferred from code order).
- **Product checks:** rendered UI frames, OS input and performance.
- **Server side:** the served model and the applied effort (see §1).