# C5 code review: Arco 1.1.0 conversation takeover (focus: performance, memory, long histories, interaction latency)

**Verdict: CHANGES REQUIRED.** There are no blocking findings. There are 5 new major findings (C5-01 to C5-05) and 5 new minor ones (C5-06 to C5-10). Several earlier items are still open.

I wrote nothing, built nothing, ran no tests or binaries, contacted no remote machine and started no agents. Every command I ran was read-only (`git status`/`diff`, `sha256sum`, `grep`, `sed`, `ls`, `cat`). All conclusions below come from reading the frozen tree. Pass counts and timings are the implementer's record.

## 1. Identity evidence, hashes, worktree state

**Model ID in my system prompt** (quoted): "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."

```
$ claude --version
2.1.346 (Claude Code)
$ printenv CLAUDE_EFFORT
max
```

- **Concrete model is Claude Opus 5.5:** confirmed as stated in my system prompt and as sent. At the final check, this session's local transcript had 111 api-request entries, and all 111 name `claude-opus-5-5`. None names another model. The model actually served cannot be observed from here.
- **Effort is max:** confirmed as requested and sent. `CLAUDE_EFFORT=max`, and all 111 api-request entries carry effort `max`. Responses do not echo effort, so the effort the server applied cannot be observed.

**Hashes.** All were identical at the start and the end of the review.

| Item | Value |
|---|---|
| HEAD | `d47a1dc2852aa2d6fee03e96546c2f3b40294087` |
| `git diff --binary \| sha256sum` | `b88060f6e2a4e750cb8f9869838d25f4a60a4bf754990e90e1b8bf461851bae8` (34 files, +4152/−239) |
| Core `conversation.rs` | `e35f853e0bd8c411e9c555bef28412578822c86fe1c7b94cba31b7fead409052` (4949 lines) |
| Proto `conversation.rs` | `633a0119444861898f10559bcd94e3e088857cfa88216227628f48bf3836815b` (280 lines) |
| Design `docs/conversation-takeover.md` | `574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3`, matches |

**`git status --short`, identical at start and end:**
- 34 modified tracked files, the brief's list, from `Cargo.lock` to `docs/agents/claude-notes.md`.
- Untracked: `crates/arco-core/src/conversation.rs`, `crates/arco-proto/src/conversation.rs`, `docs/conversation-takeover.md`, `docs/evidence/conversation-takeover/`.

## 2. Verdict

**CHANGES REQUIRED**

- **Blocking:** none. The git-ignored logs show the frozen Rust inputs compiled, with 531 Linux passes and 660 Windows passes. They also contain the earlier failing focused run (262 passed, 1 failed) that the response describes.
- **New major:**
  - C5-01: preview and submit load whole transcripts or launch runtimes.
  - C5-02: typing `/` can launch a provider.
  - C5-03: startup cost grows with the ledger.
  - C5-04: Claude's first `modelUsage` sample is differenced from zero (conditional).
  - C5-05: failure excerpts are lost for outputs over 8 KiB.
- **New minor:** C5-06 to C5-10.
- **Still open from earlier rounds:**
  - C2-03, now mostly resolved: unmeasured non-side turns keep a ×3 estimate, with no way to close it.
  - C2-04, partly resolved: matching is still by position.
  - C1-08, partly resolved and declared.
  - C1-04(c), declared; I rate the remainder minor because an exit exists.

## 3. Recheck

All line numbers refer to this worktree. `conversation.rs` means the Core file.

### C4 findings

| ID | Status | Evidence | Still missing or new defect |
|---|---|---|---|
| C4-01 | Mostly resolved | Confirmation now releases the reserve for both `possible` and `confirmed` (`:3358-3363`). A matched turn end in any observed window also releases it (`:2316-2317`). A newly attributed zero Codex delta settles at 0 (`:2421-2426`, `:2604-2613`). Reset now records a cutoff, and a trigger moves late changes of older rows into the old baseline (`:3569-3583`, `:298-310`). | No "close provisional charge" action. An unmeasured non-side turn keeps 3×(C+1.25U+64) as its permanent charge within the period (C2-03). |
| C4-02 | Mostly resolved; new defect | The adapter differences per-model `modelUsage` and emits `TurnBreakdown` for managed prompts (`claude/session.rs:1213-1253`, `:1362-1370`). Core stores provider rows and splits them once (`:2620-2648`, `:2323-2367`, `:2481-2486`). Fallback is `partialMainLoop`. | The first sample in each process is differenced from zero (`claude/session.rs:1233-1238`): see C5-04. The breakdown write is awaited inside the event loop: see C5-06. |
| C4-03 | Resolved | `context_used` comes from the last main-lane request (`claude/session.rs:456-466`, `:1147`, `:1298-1304`). Claude never falls back to summed input (`:465-472`). | — |
| C4-04 | Resolved (probabilistic) | The live instance is SipHash(random seed, counter) and is never 0 (`acp/session.rs:34-45`, `:229`). Restart drops ordinal matches and reserves (`:174-176`). | Coverage anchors still include ordinals (C3-06). |
| C4-05 | Resolved | Side questions reserve one request (`:2712-2716`). On success only the ×1 `sideEstimate` remains (`:2810-2817`, `:2901-2913`). | — |
| C4-06 | Resolved | Cutoffs plus trigger correction (`:298-310`, `:3569-3583`). Model resets are independent (`:3518-3526`). `carried` is shown (`:3775-3781`). | The model-baseline trigger ignores phase, while the conversation baseline excludes queued, held, dispatching and unknown rows (`:301-309`). Minor. |
| C4-07 | Resolved | "Running tasks may exceed the limit" (`completions.rs:1198`) and "This is not a hard cap" (`:1778`). Model budget view and editor (`:1857`, `:1937`). Source per turn (`:2061`). Missing values print "—". | — |
| C4-08 | Mostly resolved | Unmatched samples on members go to `gaps` (`:2509-2516`). A later match removes them (`:2518-2521`). | Pre-enrollment turns inside the 192- and 96-item windows become "Unallocated turns". The design says to begin accounting at activation and not to backfill (line 189). The response partly acknowledges this. |
| C4-09 | Resolved | Output-on-error confirmation applies to managed prompts only (`claude/session.rs:1258-1266`). | — |
| C4-10 | Mostly resolved | Generic aliases are refused under a model limit (`:403-423`). Concrete provider IDs receive split usage (`:2348-2363`). | Other aliases, and the same model reached through two agents, remain separate buckets (declared). |
| C4-11 | Resolved | 25% margin (`:476-485`). Unknown context is disclosed (`:1253-1255`, `billing.unknown_context`). Headroom divided by K bounds the handoff (`:1256-1269`). Queued messages are re-priced at dispatch (`:2978-2985`). | Fixed 64-token overhead (declared). |
| C4-12 | Resolved | Account labels (`:1292-1304`). Core requires every "Earlier source" label to be approved (`:1578-1588`). CPUI approval per source (`completions.rs:1228-1246`). | Labels are not proof of identity (disclosed). |
| C4-13 | Resolved | The vm2 record is marked superseded. The test `cross_tool_preview_requires_both_consents_and_preserves_the_body` (`completions.rs:810`) uses the real header. | — |

### Earlier findings still open after C4

| ID | Now | Evidence and what is still missing |
|---|---|---|
| C3-06 | Partly (unchanged) | `anchor()` still hashes `section.ordinal` (`:588-596`). |
| C3-09 | Resolved | A rejection holds the route, keeps custody and notifies the user (`:2082-2100`, `sessions.rs:1878-1885`). |
| C2-02 | Mostly (unchanged) | Preview and submit each wait and extract again. Nothing is held between them. Plain sends are busy while a wait holds `route_gate` (`:1476-1491`, `:1556-1563`, `sessions.rs:1498-1501`). The cost side is C5-01. |
| C2-03 | Partly → mostly | Reserves are released, side questions use ×1 and reset is correct. Still open: unmeasured non-side turns keep a ×3 estimate, and there is no close action. |
| C2-04 | Partly (unchanged) | Matching is still "newest awaiting row with first ≤ ordinal" (`:2299-2308`, `:3336-3345`). Restart now drops matches instead of misattributing them. |
| C2-06 | Mostly (unchanged) | Late proof works (`:2173-2226`). There is still no "Send again (may duplicate)": no `sendAgain` exists anywhere. |
| C2-14 | Partly → mostly | Receipts now carry persisted hold reasons (`:3600`). A duplicate key after restart still returns `delivery_unknown` (`:1550-1555`, `:2798-2803`) (declared). |
| C2-17 | Mostly (unchanged) | Earlier-member stripping still runs on an async worker (`:1286`). `prior_prefixes` is unbounded (`:504-520`). Coverage keeps only the newest 512 anchors (`:1120-1131`). See C5-07 and C5-08. |
| C1-02 | Partly (declared) | Subset contract, documented in `API.md`. |
| C1-03 | Mostly (unchanged) | The reset rename loop has no journal (`:975-986`). Startup cost is C5-03. |
| C1-04 | Partly; part (c) declared | `submit_once` (`service.rs:1272`) maps launch and sign-in failures to `delivery_unknown`, which freezes the route until acknowledged. An explicit exit exists. Minor. |
| C1-05 | Mostly (unchanged) | The wait is in memory. A `waiting` row becomes a recovery copy on restart (`:187`). Sends are busy during the wait. |
| C1-06 | Partly → mostly | Remaining: C2-03, C2-04 and C5-04. |
| C1-08 | Partly (declared) | Bounded tails of up to four earlier members (`:1274-1288`). No multi-hop provenance. |
| C1-09 | Mostly (unchanged) | The earliest goals are not seeded beyond the 192-item window. See also C5-05. |
| C1-10 | Mostly (unchanged) | Access is checked before writing (`arco-agent-api/src/lib.rs:73`). Plan or read-only source settings are not carried to a fresh destination. |
| C1-11 | Not resolved (documented) | Disclosed in `SECURITY.md`. |
| C1-12 | Mostly (unchanged) | Only deleted members are replaced (`:1178-1180`). A non-resumable member still blocks takeovers to its agent (`:2256-2267`). |
| C1-13 | Resolved | Model view, limits, warning and reset (`completions.rs:1857-1937`, `:3498-3531`, `:3079-3088`, `:3729-3734`). The smart tier is adjustable. |
| C1-14 | Mostly (unchanged) | Paired devices can discard their own entries and entries held by stop, but cannot resume holds. |
| C1-15 | Mostly | Remaining inaccuracies are listed in §7. |

### Judgement of "Scope retained for review" in `c4-response.md`

1. **C1-04(c) and C2-14:** failing closed is acceptable for genuinely ambiguous attempts. It is not right for failures that provably happen before any prompt write, such as a spawn failure or sign-in required during initialize. Those should be `rejected`. I rate this minor because acknowledgement provides an exit.
2. **C2-03 and C2-04:** retiring matches at restart and the unallocated bucket are acceptable. Within one process, the "latest eligible boundary" heuristic is acceptable only as a documented approximation; native turn identity should win where adapters provide it. The permanent ×3 estimate is acceptable only as a labelled strict default. A close action is still recommended.
3. **C1-08, C1-11, C1-02, C1-13:**
   - C1-08 is acceptable as a declared partial result.
   - C1-11 and C1-02 are acceptable as documented deviations.
   - C1-13 is resolved.
4. **Protocol and browser logic unchanged:** confirmed. `PROTOCOL_VERSION` is still 1, and arco-proto only adds `pub mod conversation;`.

**C4 judgement 3, "a fresh preview can prepare a session":** C4 accepted this only with a visible warning. The CPUI still shows none; only `API.md` mentions it. It is folded into C5-01.

## 4. New findings

### C5-01 · Major · Preview and approve-and-send load complete native histories, and can launch runtimes, for the destination and up to four earlier members; the full extraction runs twice per takeover

**Where:**
- Core:
  - `conversation.rs:1186`: destination opened with `Some(1)`.
  - `:1274-1288`: earlier members opened with `Some(32)`.
  - `:1226-1240`: options lookup for a fresh destination, with `prepare:true` when a session is needed.
  - `:1563`: `takeover` recomputes `prepare_route`.
  - `:1565-1570`: the digest must match.
- Thread loading:
  - `sessions.rs:295-355`: only Codex has the paged path.
  - `:462-506`: `Core::thread` reads the whole transcript.
  - Dormant cache limits: 64 threads, 90 s, 16 MiB (`:19`, `:79-80`).
- Adapters:
  - `arco-agent-acp/src/lib.rs:796-814`: ACP `read` falls back to `read_replay`, which launches the runtime and calls `session/load`.
  - `arco-agent-claude/src/history.rs:110-116`, `:413-417`: full JSONL parse; the cache holds 3 files and 96 MiB.
  - `arco-agent-claude/src/lib.rs:159-188`: on an options-cache miss, `probe` launches a Claude CLI.
- CPUI: `application.rs:2537-2556` automatically requests a fresh preview after "Review refreshed context before sending".

**Trigger:** a takeover where the destination or an earlier member is a Claude or ACP thread that is not in memory. That is the case for any member idle for more than 90 s, or larger than the 16 MiB dormant budget. Example: Codex source, a Claude member with a 30 MB JSONL file, and an ACP member without a local store reader.

**Facts:**
- For non-Codex members, `open_with_output` calls `Core::thread`, which reads the whole transcript just to take 1 or 32 items.
- For ACP agents without a store reader, it launches the runtime and replays the session.
- Submit runs the same work again, usually after the members have been evicted.
- Any change between preview and submit produces a digest mismatch, and the CPUI starts a third pass.
- For a fresh destination, even `prepare:false` reaches `agent.options()`/`probe()` on a cache miss. For ACP, `prepare:true` can create a native session.

**Inference (assumed sizes):**
- Four 30 MB Claude members at 50–150 MB/s of parsing cost about 0.8–2.4 s per pass, twice per takeover.
- Peak memory rises by roughly the parsed size of each transcript; the Claude cache comment says a parsed state costs about its source size again.
- An ACP replay costs a runtime start plus time proportional to the history.

**Consequence:**
- Preview and approval latency grow with the total history of other members. The design targets switch work independent of transcript length (line 205).
- Runtimes start, and native sessions may be created, before consent. The design says to create or attach a destination only after consent and preliminary admission (line 116).
- The preview gives no warning.

**Fix:**
1. Read bounded tails without materializing a thread. Reuse Codex paging. Add a tail reader for Claude JSONL that seeks from the end. Never replay an ACP member just for a preview: omit it with an explicit load action.
2. Do not open the destination's history during preview. Use the index summary, the cached options and the stored last usage.
3. Bind approval to stable inputs: source sequence and `history_since`, member positions, target, permission fingerprint and draft digest. Cache the computed preview so submit validates cheaply instead of extracting again.
4. Show "may start \<agent\>" whenever a probe is needed.

**Verification gap:** not measured. A NAS A/B comparison should run a direct 1.0 resume against a candidate takeover, with members of 1k and 30k items (Claude 1 MB and 50 MB, plus an ACP replay member), cold and warm. It should report preview and submit p50/p95, peak process-tree RSS, and the number of runtime launches before consent, which must be zero.

### C5-02 · Major · Typing `/` can start a provider runtime or a Claude CLI probe

**Where:**
- CPUI `completions.rs:283-319`:
  - `can_target` no longer excludes the slash trigger; 1.0 had `&& !trigger.command`, so `/` made no RPC.
  - `agents.options` with `prepare:false` is called when a route chip is selected or the thread has no native commands.
  - `agents.mentions` is called for agents with mention targets.
- Core `service.rs:1408-1525`: `agent_options` calls `agent.options()` on a cache miss. `service.rs:1349-1369`: mentions are not cached in Core.
- Adapters:
  - `arco-agent-claude/src/lib.rs:372-378`: `options()` is `probe()`, which launches a process.
  - `arco-agent-codex/src/lib.rs:314-333`: `options` and `mentions` call `self.app()`.
  - `arco-agent-acp/src/lib.rs:720-733`: Kiro starts its runtime even with `prepare:false`.
- The test `slash_discovers_native_skills_and_inserts_the_provider_spelling` asserts this request.

**Trigger:**
- (a) Choose another agent's model, then type `/`. The options key includes `selected`, so the cache misses, and the target agent's probe or runtime starts.
- (b) An opened Claude thread with no cached commands for its working directory.
- (c) Any Codex thread: `/` calls `skills/list` and starts the app-server if it is stopped.

**Evidence:** the code path is a fact. The cost is inference: a Claude probe takes about 1–3 s and a transient CLI process, while the popover shows a spinner.

**Consequence:**
- It contradicts design line 22 ("No runtime, network, default options probe or session creation on typing").
- It contradicts V2, which lists slash and asserts zero launches while typing.
- The 1.0 `/` menu was in memory and instant; now it can launch a process.

**Fix:** serve `/` from memory only: native commands, the options cache for (agent, version, cwd) including its `commands`, and a Core-side mention cache filled only by live sessions or explicit actions. On a miss, show an explicit "Load commands (may start \<agent\>)" entry, like the existing "Load models".

**Verification gap:** a test with a fake agent that counts launches while typing `/` in each state (live, cached, uncached, route selected) and asserts zero. Also the latency of the first `/` against 1.0.

### C5-03 · Major · Startup runs an O(ledger) integrity check and table scans synchronously inside `Core::new`, and the ledger is never compacted

**Where:**
- `service.rs:167`: `Ledger::open` is called inside `Core::new`.
- `conversation.rs:54-100` (open), `:108-114` (`PRAGMA quick_check(1)`), `:146`, `:159-190` (`reconcile_startup`).
- `reconcile_startup` runs about 12 statements. All but one scan or materialize `operation` by `phase`, and no index supports that.
- Schema `:192-327`: there is no deletion path for `operation`, `billing`, `attribution`, `meter`, `provider_delta`, `attributed_delta`, `gaps`, `delivered`, `segment` or `hold_reason`. `evidence` keeps rows for operations that are never confirmed.
- CPUI `backend.rs:336-353` and `:496`: the first replies wait for `core_host::start()`.

**Trigger:** every launch once the ledger file exists. The file is created by the first preview or the first Usage open on any thread (`ledger()`, `:1052-1063`), not only by a managed send.

**Facts:**
- `quick_check` reads every page; SQLite documents it as O(N).
- Reconciliation makes about 11 full scans of `operation`.
- Membership is loaded in full.
- Data written:
  - Each managed turn adds one `operation` row and its 5 index entries, plus `billing`, `attribution` and `meter` rows, and Claude `provider_delta` rows.
  - Each takeover adds up to 256 `delivered` anchors, plus segment and evidence rows.

**Inference:**
- Growth is about 1–2 KB per turn and 30–60 KB per full-tier takeover.
- 50k turns and 1k takeovers give about 100–150 MB.
- `quick_check` then takes about 0.1–0.2 s warm and 0.5–1 s cold, plus about 0.1–0.3 s of scans, all before the session catalog appears.

**Consequence:** time from launch to catalog grows without bound with lifetime use. The design calls for short transactions and compaction (lines 51, 397, 615).

**Fix:**
1. Run `quick_check` in the background after the app is ready, or only after an unclean-shutdown marker.
2. Drive reconciliation from a partial index over open phases, for example `ON operation(phase, seq) WHERE phase IN ('queued','held','dispatching','unknown','possible','confirmed')`.
3. Open the ledger asynchronously, using the membership backup in `state.json` until it is ready.
4. Compact:
   - Drop `evidence` and pending anchors of terminal operations.
   - Cap `delivered` per destination.
   - Roll old meter rows into totals.
   - Set `journal_size_limit`.

**Verification gap:** `scripts/bench/core.mjs` cold-start and restart on NAS with ledgers of 0, 10k and 100k operations plus 1k takeovers, against 1.0, measuring time to health and time to catalog.

### C5-04 · Major (conditional) · Claude: each process's first `modelUsage` sample is treated as a delta from zero

**Where:**
- `arco-agent-claude/src/session.rs:1213-1253`: when `model_counters` is empty, `prior = previous.unwrap_or_default()`. The counters start empty for every new process.
- Core accepts the breakdown whenever it is at least the main-loop usage (`conversation.rs:2481-2486`) and settles it as measured `providerModelDelta` (`:2588`, `:2604-2613`).

**Trigger:** the first managed result after a session is resumed in a new process (after idle release, restart or detach), if the CLI restores the cumulative usage of the earlier process.

**Evidence:**
- Fact: the code ignores the design rule "Establish an existing session's initial total as a baseline" (line 183) and has no sanity bound.
- Inference, not verified here: I believe Claude Code restores session cost state on resume for the project's latest session. The repository calls `modelUsage` cumulative and uses it as the session total (`docs/agents/claude-notes.md:50`).

**Consequence:** if the CLI restores, the whole earlier session usage is charged to one turn and to the conversation and model budgets. That causes false pauses and wrong per-model statistics. If it does not restore, there is no harm.

**Fix:** treat the first sample of a process as a baseline unless the process was launched fresh for this managed prompt with a new `--session-id`. Otherwise fall back to `partialMainLoop`.

**Verification gap:** one cheap live check: resume a session, then compare the first `modelUsage` with the turn's `usage`. Add a fixture whose first sample far exceeds `result.usage`.

### C5-05 · Major · Extraction reads deferred pages, so failure excerpts disappear for terminal output over 8 KiB

**Where:**
- `conversation.rs:1075` and `:1275`: `open_with_output(..., true)`.
- `sessions.rs:20`: `INLINE_OUTPUT_BYTES = 8 KiB`.
- `sessions.rs:24-75`: `page_item` blanks larger terminal output of finished tools.
- `conversation.rs:615-686`: the excerpt comes from that output, and empty strings are filtered out at `:678-684`.

**Trigger:** a failed command whose output exceeds 8 KiB, which is typical for test and build failures.

**Evidence (fact):** the section keeps the command and exit code but drops the error tail, and reports no omission.

**Consequence:** the most important failure evidence the requirement asks for is lost. C4 marked C3-02 resolved without noticing this.

**Fix:** for failed Execute tools chosen by the extraction, fetch the last 1.5 KiB of the deferred output through the existing tool-output path. Otherwise report "failure output truncated".

**Verification gap:** a unit case with a 20 KiB failing output that ends in an assertion message; assert that the quoted section contains the tail.

### C5-06 · Minor · Ledger writes are awaited at per-thread serialization points, contrary to Appendix B rule 5

**Where:**
- With the per-thread `operations` lock held:
  - `send_inner` (`sessions.rs:1512` with `:1541-1543` and `:1567`).
  - Queue drain under `send_queued` (`:1681-1686`, `:1714-1745`).
  - Cancel (`:1770-1776`), steer (`:1806`, `:1841-1849`) and resume of a takeover (`:1899-1917`).
  - The confirmation task, which takes `operations` and then awaits the ledger (`:1168-1177`).
- Inside the event loop: `TurnBreakdown` is awaited inline before the next event is handled (`:1127-1140`).
- `interrupt` takes `operations` (`:1970`).
- `ledger()` (`conversation.rs:1031-1068`) allows 16 permits. Each waiting call parks a blocking-pool thread on one `std::sync::Mutex` and checks the file with a stat on every call.

**Consequence:**
- Stop and the next queued send on a managed thread wait behind the global ledger queue (another conversation's preview or Usage transaction) plus 1–2 FULL commits.
- A managed Claude `TurnEnd` is applied only after a commit.
- Up to 16 parked threads. Bounded, but it couples latency across conversations. Worst case is about 0.1–0.3 s (inference).

**Fix:** use a single writer thread with an ordered mailbox. Release `operations` before awaiting post-write settlement. Post `TurnBreakdown` to the writer without awaiting; the ordered mailbox keeps it ahead of the confirmation.

### C5-07 · Minor · Whole-conversation scans and missing indexes; read paths write

**Usage open:** `conversation_usage` (`:3474-3496`) runs an IMMEDIATE transaction containing `observe` over 96 items plus `read_usage`. `read_usage` makes three O(T) scans (aggregate `:3775-3781`, `unresolved` `:3675-3683`, the turn join `:3637-3658`) and writes warning latches (`:3729-3741`).

**Preview and confirmation:**
- `prior_prefixes` (`:504-520`) scans and sorts every operation targeting the thread, through `target_ops`, for each member on every preview.
- `reconcile_proof` (`:2180-2200`) scans `evidence`, which has no index (`:253-255`), on every confirmation.
- The newest-512 `delivered` read scans and sorts every anchor for the destination (`:1120-1131`).

**Other scans:**
- `reconcile_received` (`:2141-2154`) scans all routes on every `Received`.
- `invalidate_coverage` (`:3395-3405`) and a model reset (`:3519-3526`) scan whole tables.

**Estimate:** 10k operations make Usage open take about 10–40 ms inside the global mutex (inference).

**Fix:**
- Maintain counters for partial, side, carried and unknown-context totals with triggers, as is already done for exposure.
- Indexes: `operation(target, seq) WHERE handoff_hash IS NOT NULL` and `evidence(target, body_hash)`.
- Use `WHERE root=(SELECT root FROM operation WHERE seq=?)` in `reconcile_received`.
- Make Usage a read-only transaction.

### C5-08 · Minor · CPU-heavy work on runtime workers; redaction falls back to slow regex engines on non-ASCII text

**Where:**
- Extraction, `tool_evidence` and `redact` run inline in async code (`:694-840`, called at `:1290-1307`). So do earlier-member stripping (`:1286`) and `approved_anchors`, which is O(sections × length) (`:842-860`).
- Content, including base64 images, is serialized and hashed 4–5 times per submit (`:1417`, `:1499-1511`, `:1686`, `:1719-1721`) and twice per managed send (`:2717-2719`).
- `state.json` is rewritten synchronously inside async code (`:1980-1988`).
- The redaction pattern uses Unicode `\b` (`:563-570`). In regex-automata 0.4.19, the lazy DFA then quits on the first non-ASCII byte, so Chinese text goes through the PikeVM or backtracker.
- The unoptimized profile, whose text includes an emoji, took about 204 ms per 96-message extraction. That is consistent with this slow path (inference).

**Consequence:** the CPUI backend runtime has 4 workers shared with the desktop transport (`backend.rs:336-340`). Tens of milliseconds per preview on one worker delays other replies.

**Fix:**
- Run extraction and stripping in `spawn_blocking`.
- Use `(?-u:\b)` in the redaction pattern.
- Hash content once and reuse it.
- Move `state.json` writes off the async workers.

### C5-09 · Minor · Custody stores full content, including base64 images, in SQLite before every managed dispatch, with no byte caps

**Where:** `:1782-1786` and `:2829-2833`. The design requires staged, content-addressed files and caps of 64 MiB per conversation and 256 MiB globally (line 72). Only a 32-entry queue cap exists (`sessions.rs:1537`).

**Consequence:**
- Pre-write latency grows with attachment size: the WAL write, the fsync and a later checkpoint copy.
- The database file stays at its high-water mark, which also slows C5-03's check.
- The privacy aspect is disclosed in `SECURITY.md`; the performance aspect is not.

**Fix:** stage blobs off-thread and store references, and enforce caps before taking custody.

### C5-10 · Minor · The CPUI renders the full handoff and large Usage details without collapse or virtualization; this is unmeasured

**Where:**
- `document.rs:713-724`: the timeline renders the whole quoted history, up to a 256 KiB envelope, as an always-expanded note (`lib.rs:2137-2139`). The design asks for a compact, expandable marker.
- Every frame of the open preview lays out up to 256 multiline inputs (`completions.rs:1282-1297`).
- The Usage details view renders up to 128 turns, 64 segments and 48 rows of 4096 characters with a fresh `format!` per frame (`:2006-2070`).

**Fix:** a compact handoff marker that expands on demand, a virtualized `list` for sections, cached row strings.

**Verification gap:** frame timings for a full-tier preview, a timeline with 20 handoff rows, and the details view at its caps, against 1.0.

### Areas examined with no findings

- **Unbound sends:**
  - No SQLite access: an in-memory member check (`sessions.rs:1528`, `:2708-2710`).
  - No ledger file is created by a send.
  - The only addition is a non-blocking `route_gate.try_read`.
- **Streaming:** no ledger work per streamed item. Writes happen per send and per turn end only.
- **Admission and settlement:** indexed statements (O(log N)), with exposure rollups kept by triggers.
- **Locking:** no lock cycles or deadlocks. Ledger closures take no thread locks, and `acknowledge_unknown` uses `try_lock` for the second thread.
- **Closed Usage panel:** no RPC, no popover, no clone (`completions.rs:1406-1411`), and the icon bitmap is cached.
- **Model menu and `@` model list:** read only from the cache; no launch on open. The model list is fetched once per owner and filtered locally. Stale replies are rejected by epoch, generation and request counter.
- **CPUI UI thread:** no I/O or RPC waits in the new code.
- **Metering:** Codex cumulative logic, period cutoffs and side K=1 arithmetic.
- **Contract:** protocol version, browser bindings, and desktop-only `conversations.*`.

## 5. Cost model as implemented

| Path | Work | Bounds and divergence |
|---|---|---|
| Unbound send | In-memory set lookup plus `try_read` | O(1), same as 1.0 |
| Managed plain send | `admit_native` (IMMEDIATE transaction: `observe` over ≤8 items, about 10 indexed statements, 3 triggers, custody with the full JSON body) → native write → `settle_native`; all three while holding `operations`. Then a reply transaction (`Received` scans routes). Content is serialized twice on a runtime worker. | O(log N + R + body); 3 FULL commits, 2 of them under `operations` |
| Streamed item | None | — |
| Turn end | Claude breakdown commit, awaited in the event loop. Confirmation task: `operations`, evidence scan, `observe` over ≤8 items, 1 commit. | O(log N + E) |
| Queue drain | `queued_transition` (≤16 items, re-price) → write → settle → reply | 3 commits under `operations` |
| Same-tool model change | `admit_model_change` (1 item) plus native option change | Cheap |
| Preview | Wait (200 ms polling, holding `route_gate`), 192-item snapshot, IMMEDIATE transaction (`observe` over 192 items, ≤4 members, newest-512 anchors with a full scan and sort, O(T) prefix scan), strip, destination open, options probe, ≤4 earlier members (open, prefix query, strip), extraction per source on a runtime worker, digest | Candidate selection bounded (≤256 candidates, 256 KiB, 64 KiB each). Loading transcripts is unbounded for non-Codex members (C5-01). |
| Submit | Wait again, full preview again, anchor matching, custody transaction (≤256 anchors), `state.json` rewrite, dispatch (fresh destination: runtime launch), final transaction, reply, confirmation | About 5 commits and a second extraction |
| Startup | If the ledger exists: `quick_check` over all pages, about 11 scans of `operation`, member load, possible `state.json` write, all in `Core::new` | Unbounded (C5-03). Zero if no ledger exists. |
| Model menu open | `conversations.targets` (O(cached keys), in memory) | No launch |
| `@` | Per owner: targets, plus `fs.find` after 80 ms, plus Codex mentions (1.0 behavior). Per keystroke: O(files + models + skills). | Fine |
| `/` | May call mentions (Codex app-server) or options (Claude probe, Kiro runtime) | Launch while typing (C5-02) |
| Usage open | Two RPCs, 96-item open, transaction with 3 O(T) scans | Closed: no RPC |

**Memory:**
- Core:
  - All managed IDs stay in memory and in `state.json`, which is rewritten on every state change.
  - A preview loads up to four transcripts into the thread cache (dormant budget 16 MiB, 90 s) and into the Claude history cache (96 MiB).
- CPUI: `routes` keep the intent JSON with attachments plus preview text until the message is sent or cancelled, not when the user navigates away. Usage data is dropped on close.

**Threads:** up to 16 blocking threads parked on the ledger mutex, plus probe and replay processes.

**Polling:** the Core wait polls every 200 ms for up to 23 h; the CPUI polls `conversations.status` every 2 s while a takeover is pending. Both cost little but are not event-driven.

## 6. Answers to the user's questions

**(a) Can the model be switched at any point without losing context?** No, on both counts.

**Same agent (`threads.setOption`):** the native session keeps its full context. Managed threads refuse the change in three cases:
- while a turn runs, if the new model has a model limit (`:2681-2696`);
- on an inactive member;
- while a route hold is open (`:2676-2680`).

**Another agent:** you can request the switch at any time, but it executes only at a turn boundary. Preview and submit wait until the source has no running turn, approval, queue or side question (`:1396-1474`, `:2256-2267`). The switch is blocked in these cases:
- while a delivery is unknown or a rejection hold is open;
- while held messages exist;
- for slash commands;
- when the target agent's existing member cannot resume;
- for unsupported images;
- for agents without takeover support.

**What carries over:**
- Returning to an earlier member resumes that member's own full native history, plus a bounded handoff of what happened elsewhere.
- A fresh destination receives only the handoff.

**What the handoff drops:**
- It is capped at the tier (1.5k, 4–8k or 16k tokens), also clamped by the destination window and the budget.
- It is drawn from the last 192 source items and the last 32 items of up to four earlier members.
- Older history is omitted, with a note.
- The earliest goals are not seeded.
- Attachments are not carried, and user messages over 64 KiB are dropped.
- Large failing output loses its tail (C5-05).
- Coverage remembers only the newest 512 anchors.

**(b) Can different models answer the same question for comparison?**

**Today: not as a feature.**
- A logical conversation has one active member.
- Plain sends go only to that member; inactive members are refused (`:2748-2752`).
- A takeover moves the route.

**Workarounds:**
- Separate new conversations, one per model.
- Fork a thread (same agent only) and change the model in the fork.
- Switch A→B→A in sequence. The second model then sees the first answer through the handoff, so the answers are not independent, and each switch needs a preview approval.

**Missing for a real comparison:**
- A send of one immutable block vector to N targets that does not change the active route.
- The same context snapshot for every candidate, with each candidate isolated from the others' answers.
- Side-by-side display.
- Admission for N× the cost and cost attribution per candidate; the per-model meter could support this.
- Cancelling the other candidates.
- "Continue with this answer".

The design excludes group chat, and adding this is the user's decision, so I do not count it as a defect.

## 7. Claims that are wrong or overstated

- **"Arco avoids starting every installed provider to populate a menu" (slash):** this omits that `/` can start the current or selected provider (C5-02).
- **Render medians:** the numbers match the logs.
  - They measure the first offscreen frame after injecting a tiny pre-fetched payload: no RPCs, no Core or ledger work, details collapsed.
  - `openFrames` = 41 means both surfaces hit the settle loop's ceiling. The totals are truncated, and the panel was never shown to go idle after opening.
  - There is no 1.0 baseline, although the model picker exists in 1.0.
  - The run was not on the NAS, and the log retains medians only, not raw samples.
- **`bounded_handoff_profile`:**
  - "Validates allowance bounds" is accurate.
  - About 204 ms per extraction in the unoptimized build goes unmentioned.
  - The run overlapped a build.
  - It uses the test helper only (one source, user messages only, no tools, ledger, members or digest).
  - It is not comparable to any baseline, and `performance.md` requires release settings.
- **"Startup peak working set 64,704,512 bytes":** measured with no ledger present, so it does not cover the cost this change adds at startup (C5-03).
- **C4-02, "a missing or decreasing series invalidates the difference":** true, but every process's first sample is differenced from zero (C5-04).
- **C4-08, "sampled again before reuse":** that sampling also turns pre-enrollment turns into unallocated usage.
- **The earlier C3-02 claim of output tails:** the tails are lost for outputs over 8 KiB (C5-05).
- **`API.md`:**
  - The note that preview may need to prepare a session is accurate, but the UI gives no warning, and even `prepare:false` can launch a process on a cache miss.
  - "The UI does not poll" is true for Usage; the route panel polls status every 2 s while a takeover waits.

## 8. What the change gets right

- **Unbound threads are isolated:** an in-memory membership check, no SQLite access, no ledger file until a managed or ledger action happens.
- **Bounded, non-scanning hot paths:**
  - Ledger writes happen per send and per turn, never per streamed item.
  - Admission uses trigger rollups, so a send does not scan history.
  - Snapshots on send, drain and confirmation are bounded (8 or 16 items).
  - Extraction, pages, Usage rows and anchors are capped.
- **No dropped bookkeeping:** permits are awaited.
- **CPUI correctness:**
  - It never blocks on RPCs.
  - Replies are correlated, and the Usage panel ignores stale ones.
  - A closed panel makes no RPC, and closing drops the data.
  - The model catalog is read from the cache only.
- **The C4 metering fixes are sound:** reserves released at confirmation, Codex zero settlement, period cutoffs with late corrections, K=1 for side questions, last-request occupancy, random ACP live IDs, an unallocated bucket.
- **The evidence logs agree with the reported pass counts, and the disclaimers are honest.**

## 9. What I could not check

- **Builds, tests, benchmarks, EXPLAIN plans and live providers:** all forbidden. Query plans and costs above are inferred from the schema.
- **CPUI internals:** the CPUI SDK source is not in this worktree, so I could not check text-layout caching or whether `scroll().children` virtualizes.
- **Claude Code's `modelUsage` on resume:** decides whether C5-04 occurs.
- **Actual timings:** regex engine selection, transcript parse throughput, ACP replay times and Windows flush latency.
- **Environment:** the NAS, and the model and effort the server actually applied.