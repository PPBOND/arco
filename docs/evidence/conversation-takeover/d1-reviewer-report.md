# D1 independent design review: `docs/conversation-takeover.md` (Revision D0)

**Path shorthand used below:** `core/` = `crates/arco-core/src/`, `proto/` = `crates/arco-proto/src/`, `api/` = `crates/arco-agent-api/src/`, `codex/`, `claude/`, `acp/` = `crates/arco-agent-{codex,claude,acp}/src/`, `cpui/` = `apps/windows-cpui/src/`, `web/` = `apps/web/src/`. `API.md`, `ARCHITECTURE.md` and `DESIGN.md` are under `docs/`. The `*-notes.md` files are under `docs/agents/`. `L<n>` means line n of the design file at the verified hash.

## 1. Identity evidence

- **Model ID in my system prompt (verbatim):** "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."
- **Raw output** (Git Bash, worktree root):
  ```
  $ claude --version; echo "---"; printenv CLAUDE_EFFORT; echo "exit=$?"
  2.1.346 (Claude Code)
  ---
  max
  exit=0
  ```
- **Concrete model = Claude Opus 5.5:** confirmed only by the exact ID `claude-opus-5-5` in the system prompt, not by any alias. I cannot inspect the API request itself.
- **Effort = max:** `CLAUDE_EFFORT=max` shows the effort configured for this process. The system prompt does not state an effort, and I cannot confirm the effort the API actually applied. Record it as "configured max, effective effort unverified".
- **Design file:** `sha256sum` gives `472f6e9bf03c42f2af383aeb47a89ce1bff579e7a70ccfa4ffc7ff5429401d22`. This matches the expected `472F6E9B…1D22`. The file has 165 lines and is Revision D0.
- **Baseline:** `git rev-parse HEAD` gives `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. `git status --short` shows only `?? docs/conversation-takeover.md`.
- **What I did:** I read code only from this worktree, with Read, grep and sed. Nothing was created, edited, built or run beyond the read-only commands above. The session context was compacted once during the review. Afterwards I re-ran the identity, hash and HEAD commands and got identical output.

## 2. Verdict

**REVISE.** There are 3 blocking, 11 major and 15 minor findings.

## 3. Premise check

| # | Claim (design line) | Verdict | Evidence |
|---|---|---|---|
| P1 | Completions recognize file and agent mentions (L13) | Holds. "Agent mentions" are agent catalog entries (skills and commands), not models. | `cpui/completions.rs:13–36, 209–240, 244–293`; `proto/lib.rs:200–212` |
| P2 | `send_draft_in` assembles text, replies, reviews and attachments, then calls `threads.start` or `threads.send`; recovery exists (L13) | Holds. Replies, text and reviews are joined into one text block separated by blank lines. | `cpui/application.rs:2430–2555, 2574–2619` |
| P3 | Send keys are scoped to device and thread (L14) | Holds. Every local client shares the device key `local`. | `core/server/rpc.rs:81–96`; `core/server/auth.rs:149–154` |
| P4 | Sessions can steer or queue, then call `Session::send` (L14) | Holds. The default mode steers whenever the agent supports mid-turn input. | `core/sessions.rs:1440–1470`; `API.md:57` |
| P5 | Thread events are sequenced and clients reopen on gaps (L14) | Holds | `core/sessions.rs:3076–3088`; `core/server/rpc.rs:99–118`; `cpui/backend.rs:900` |
| P6 | Receipts are bounded, in memory, support `recoverOnly` and are not durable (L14) | Holds. Nuance: the receipt is recorded at enqueue time, and interrupt later clears the queue (see D1-01). | `core/server/rpc.rs:41–79, 398–435`; `core/sessions.rs:83–84, 2977, 1605` |
| P7 | The agent API takes content on start, and adapters can send before returning (L15) | Holds. Codex creates the thread, then starts the turn; on failure it detaches without reporting the thread ID. | `api/lib.rs:342–348, 433–434`; `codex/lib.rs:363–387`; `claude/lib.rs:434–452`; `acp/lib.rs:807–859` |
| P8 | The Core auth helper can repeat a call (L15) | Holds. It wraps both start and send. | `core/service.rs:1268–1306`; `core/sessions.rs:501–594, 1491–1493` |
| P9 | Neither a pipe write nor a generic error settles acceptance (L15) | Partly. True for Claude and ACP. Codex already tells `DeliveryUnknown` apart from definite error responses (see D1-13). | `claude/session.rs:561–602`; `acp-notes.md:49–53`; `codex/lib.rs:804–828`; `api/jsonrpc.rs:87–89` |
| P10 | The search index can be rebuilt (L16) | Holds. A corrupt index is deleted and recreated. | `core/storage.rs:22, 290–356` |
| P11 | Single-owner lock, atomic `state.json` writes and rusqlite are available (L47) | Holds. `state.json` has no catch-all for unknown fields (see D1-19). | `core/home.rs:38–56, 362–369, 482–498, 681–687`; `crates/arco-core/Cargo.toml:25` |
| P12 | Shape of `TokenUsage` and `ThreadUsage` (L122) | Holds. There is no cache-write field. | `proto/lib.rs:598–612, 688–695` |
| P13 | Codex meter offers `last` and `total` with turn identity (L88) | Holds as a source. The current TurnEnd usage is taken from `last` (see D1-06). | `codex/session.rs:110–137, 435–438` |
| P14 | Codex: correlate the ordered `turn/start` response and the turn ID (L88) | Holds | `codex/session.rs:251–325`; `codex/lib.rs:804–828` |
| P15 | Codex "pinned turn model" (L88) | Cannot verify. Current code changes the model through `thread/settings/update` and sends only effort on the turn. | `codex/catalog.rs:303–325`; `codex/session.rs:853–912`; `codex-notes.md:34–36` |
| P16 | Claude `set_model` and the replayed user UUID (L89) | Holds | `claude/session.rs:119–145, 622–669, 797–809` |
| P17 | Claude meter sources: message-ID revisions, `result.usage`, `modelUsage` (L89) | Holds. The adapter folds cache creation into input. | `claude/session.rs:1186–1241, 1581–1591`; `claude/history.rs:1672–1676`; `claude-notes.md:50` |
| P18 | ACP `usage_update` used and size describe context occupancy (L90) | Holds. The adapter also reads non-standard counters and writes one snapshot to both `total` and `last_turn`. | `acp/session.rs:1536–1554`; `acp-notes.md:56–60` |
| P19 | Codex and Claude can omit the redundant file hint (L24) | Holds. `claude-notes.md:80` is stale (see D1-29). | `codex/mapping.rs:57–63`; `claude/session.rs:1427` |
| P20 | Unknown methods on an old host can be detected (L30) | Holds: the host returns `not_found` "Unknown RPC method". Hello requires an exact protocol version. | `core/server/rpc.rs:764–767, 222–226` |
| P21 | Paired clients can read native histories (L43) | Holds. They can also send, steer, queue, interrupt and answer approvals (see D1-12). | `SECURITY.md:58–62` |
| P22 | Approvals belong to one native thread (L43, L78) | Holds | `core/sessions.rs:1670–1704` |
| P23 | Implicit in L25 and L69: "stop" can release the switch barrier | Does not hold. Interrupt neither keeps the queue nor ends descendant processes (see D1-01, D1-02). | `core/sessions.rs:1600–1612, 1275–1280`; `ARCHITECTURE.md:101, 142` |
| P24 | Implicit in L22: the model catalog is cheap to query | Partly. Cached lookups are cheap. A cache miss can start runtimes or create ACP probe sessions (see D1-04). | `core/service.rs:1424–1497`; `acp-notes.md:13–16` |

## 4. Findings

### Blocking

**D1-01 · blocking · Takeover state machine, Waiting (L25, L43, L69, L78; V4 at L151)**
*How the native queue, steering and interrupt behave in a bound conversation is undefined, and "stop A then switch" silently drops queued prompts.*
- **Defect.**
  - *Initial state:* A is running and Core holds native queued prompts for A. Core queues when the agent can't take mid-turn input or the client asked to queue.
  - *Trigger:* the user schedules B and picks "stop A then switch" (L25).
  - *Violated:* L69 ("Drain pre-existing native work in order"), the queue-order and stop requirements, and AGENTS.md "Keep … queued prompts … alive".
  - *Consequence:* the only stop primitive clears the native queue before interrupting. Those prompts vanish, yet their receipts already count as accepted, so a `recoverOnly` retry answers "accepted" and the client never resends.
  - *Further gaps:* the design keeps two queues (native `Thread.queue` and the logical Operation order) without defining how they are merged. A plain send while A runs steers into A's turn by default. Core's event loop drains the native queue without passing RPC ingress, so the L43 gate never sees those sends unless the drain itself is rewired.
- **Code facts:**
  - `core/sessions.rs:1600–1612`: interrupt calls `clear_queue` at 1605.
  - `core/sessions.rs:2977`: the receipt is recorded at enqueue.
  - `core/sessions.rs:1416–1419`: `confirm_send` checks recorded receipts.
  - Automatic drain path: `core/sessions.rs:1110–1113`, then `1519–1524`, then `1529–1553`.
  - Default steering: `core/sessions.rs:1440–1457` and `API.md:57`.
  - `cpui/chat.rs:2091–2093`: the CPUI stop only calls `threads.interrupt`. I found no code that restores the cleared entries.
  - `API.md:59` documents no semantics for interrupt.
- **Fix:**
  1. In a bound conversation, logical operations never enter `Thread.queue`. The actor is the only queue, dispatches one operation at a time and never steers a takeover.
  2. State whether a plain send on the same route may steer. Recommendation: only when no logical operation is pending ahead of it.
  3. Make stop non-destructive: interrupt only the running generation. Pre-existing native entries become editable holds behind the switch and are never sent to A after the user chose stop. Their receipts are revoked or marked "returned".
  4. For bound threads, route `drain_queue` through the gate.
  5. Add a V4 case for each path.

**D1-02 · blocking · Waiting (L69), V4 (L151)**
*The switch barrier waits for "protected descendants", which can run indefinitely.*
- **Defect.**
  - *Initial state:* during a turn, A's agent started a dev server, file watcher or background shell. This is common.
  - *Trigger:* the user schedules B, or picks "stop A then switch".
  - *Violated:* the switch must proceed once A's turn has ended, and stop must work.
  - *Consequence:* L69 waits for descendants. Interrupt does not end them, and L69 also says interrupt success alone cannot release the barrier. The takeover therefore waits for hours, or until the user kills the processes and loses that work.
- **Code facts:**
  - `api/lib.rs:534–537` defines background descendants.
  - `ARCHITECTURE.md:142`: they persist across turns, and Arco never prompts the agent when they finish. See also `:101`.
  - `core/sessions.rs:1600–1612`: interrupt only stops the turn.
  - `core/sessions.rs:1275–1280`: descendants already block only runtime restarts.
- **Fix:** define the barrier as `has_work()` without descendants: no active turn, open request, queued input, steering or side question (`core/sessions.rs:2443–2449`). A switch to another binding leaves A attached, so its descendants stay protected without blocking. Only steps that release or restart A's runtime wait for them, and that is already enforced. If L69 meant "don't release" rather than "wait for", say so.

**D1-03 · blocking · User interaction (L20, L26), RPC (L32–39, L43), records (L49–53)**
*The logical conversation is not represented in the thread list, search, notifications or overlays, and there is no batched membership lookup.*
- **Defect.**
  - *Initial state:* Codex thread A is in the sidebar.
  - *Trigger:* the first takeover creates a native Claude session B through Core.
  - *Violated:* requirement 1 (one logical conversation) and L20 ("Keep the existing thread row … stable").
  - *Consequence:* B becomes a new root thread that Arco created, published to every connection through `threads.list`, `threads.active` and `threads.upserted`. Search hits, `thread.completed`, unread state and the title, pin, archive and delete overlays are all per native thread. Without rules:
    - CPUI shows two rows per takeover.
    - A search hit in B opens B, not the conversation.
    - B's completion badge lands on B's row.
    - Archiving A leaves B visible.
  - The only mapping path in the RPC table is one `conversations.open` call per row.
- **Code facts:**
  - `core/sessions.rs:555–560, 589`: `created_here` and the thread-list change.
  - Per-thread list, search and events: `API.md:48–50, 71, 111–112`.
  - `core/home.rs:77–95`: overlays are keyed by native ID.
  - `threads.lookup` (`API.md:50`: desktop only, up to 128 IDs) is a precedent for a batched lookup.
- **Fix:**
  - Add a desktop-only `conversations.lookup(threadIds ≤ 128)` that returns, per thread, `{conversationId, role: active | member | tombstone}`. Carry membership changes on the logical event stream.
  - Show one sidebar row per conversation, anchored at the original row. Members are reached from the takeover marker.
  - Make title, pin, archive, delete and unread logical properties, and write them through to member overlays so paired browsers and a 1.0.0 downgrade stay consistent.
  - Map search hits and completion notifications to the conversation.
  - Key CPUI drafts by conversation.

### Major

**D1-04 · major · User interaction (L22), `targets` (L34)**
*The design doesn't say where the model catalog comes from, and the existing options path can start runtimes and leave probe sessions in foreign stores.*
- **Defect.**
  - *Trigger:* typing "@" while some agents or accounts have no cached option catalog.
  - *Violated:* AGENTS.md "Respect the source of each session", and bounded work off the UI thread.
  - *Consequence:* if `targets` reuses the options path, a cache miss calls the adapter's `options` or `prepare_options` and persists the result. That happens always for agents that don't need a session, and for session-based agents when `prepare` or auto-prepare is set. ACP probes create sessions that agents without `close` or `delete` keep in their own store.
- **Code facts:**
  - `core/service.rs:1424–1435`: cache hit.
  - `core/service.rs:1473–1479`: short-circuit that returns `needs_session` without launching.
  - `core/service.rs:1480–1497`: runtime call, then persist.
  - `acp-notes.md:13–16`; `ARCHITECTURE.md:92`.
- **Fix:** `targets` reads only the versioned option cache and the account registry. A miss shows a per-agent "Load models" action, which is an explicit `prepare`. The picker never starts a runtime.

**D1-05 · major · Route selection (L92), Preparing (L70)**
*"Never broaden access" has no rule for comparing permissions across tools, and new sessions start at native defaults.*
- **Defect.**
  - *Initial state:* Claude A is in plan mode.
  - *Trigger:* takeover to a new Codex session.
  - *Violated:* L92 and `DESIGN.md:19` (leaving planning must not silently enable auto-approval).
  - *Consequence:* Arco sends approval policy and sandbox only when the user changed them, so B starts at Codex's native defaults, which are typically able to edit the workspace. Each tool names permissions differently, so L92 can't be enforced as written.
- **Code facts:**
  - `ARCHITECTURE.md:63`: approval policy and sandbox are sent only when the user changed them.
  - `codex/catalog.rs:303–325`.
  - `api/lib.rs:29–85`: `normalize_option_danger` already flags dangerous choices, such as approval `never` or autopilot on.
- **Fix:** compare effective values using the existing `danger` flag plus planning and read-only state. If the destination is dangerous or unknown where the source was not, hold the takeover in "Needs review" for explicit confirmation. Allow narrowing automatically. Record the decision in the takeover marker.

**D1-06 · major (protocol semantics are inferred) · Adapter meter (L88), accounting (L126)**
*Codex per-turn usage currently comes from `tokenUsage.last`, which is probably one model request rather than the whole turn.*
- **Defect.**
  - *Initial state:* a Codex turn with several tool calls, so several model requests.
  - *Trigger:* `turn/completed`.
  - *Violated:* correct per-turn totals. L126 says to prefer authoritative final turn counts.
  - *Consequence:* if the implementation treats the existing TurnEnd usage as the authoritative turn count, it undercounts multi-request turns, and budgets with them.
- **Code fact:** TurnEnd usage is the last `last` snapshot seen for that turn (`codex/session.rs:134–136, 435–438`).
- **Inference** (not checkable here; `codex-notes.md` does not document it): in the Codex protocol, `last` is the most recent model response and `total` is cumulative.
- **Fix:** define Codex per-turn usage as the change in `total` within one runtime epoch, attributed by `turnId`. Capture the baseline at turn start: the previous final total, or explicit reset handling. Never use `last` as a turn count. Add a V7 fixture with a multi-request turn, and verify against the installed app-server schema.

**D1-07 · major · Admission (L131), sizing (L114)**
*The reservation estimate is undefined, and it leaves out the dominant cost: re-reading the context.*
- **Defect.**
  - *Initial state:* a session with a 150k-token context.
  - *Trigger:* a short message under a 1M budget.
  - *Violated:* the warn-and-pause requirement.
  - *Consequence:* "proposed input" reads as typed text plus handoff. But L124 counts cache reads as input, and an agent re-reads the context on every model request in a turn. Real consumption can be 10–100× the reservation, so admission almost never pauses before an overrun.
- **Code facts:** one Claude fixture message has `cache_read_input_tokens` of 312,416 (`claude/history.rs:1672–1676`). The adapter folds cache reads and creation into input (`claude/session.rs:1581–1591`).
- **Fix:** reservation = context occupancy (or last observed input) × expected requests per turn + output allowance. Take the expected request count from rolling p50/p90 per binding and model, and label the result as an estimate. Let each policy choose which dimensions count, for example excluding cache reads or showing them separately. The UI should state that overrun is expected.

**D1-08 · major · Source selection (L98), ranking (L116)**
*The extractive index promises classification by meaning, which a deterministic extractor can't deliver.*
- **Defect.**
  - *Violated:* L98 forbids model calls, yet requires picking out "decisions and constraints", "next actions" and "inferred state", and linking contradictory decisions to the newer correction.
  - *Consequence:* rules applied to free prose that mixes languages will misclassify. Smart and full previews can't meet the stated quality, and V6 "conflicting evidence" can't be tested.
- **Code facts:** structured sources already exist: tool calls with kinds and locations, diffs, terminal exit codes, and plan entries with status (`proto/lib.rs:400–424, 437–450, 476–488`), plus user messages and turn ends.
- **Fix:**
  - Extract only by structure:
    - user messages verbatim (the goals and constraints are what the user wrote);
    - the final assistant message of each turn;
    - edited files from Edit and Diff locations;
    - commands with exit codes ("passed" only for exit code 0);
    - plan entries, error notices and approval outcomes.
  - Drop prose classification and contradiction linking.
  - Define a starting point for legacy threads with no index: the first K user messages plus the last W items.

**D1-09 · major, includes a trade-off · Delivery option 3 (L108), extraction (L98)**
*A separate context turn invites autonomous action and doubles cost, and excluding "handoff artifacts" can erase real edits from later handoffs.*
- **Defect.**
  - *Initial state:* destination B is in a permissive mode.
  - *Trigger:* the user sends the reviewed handoff as its own turn before the real message.
  - *Violated:* no privilege escalation, and the handoff staying separate from the user's body without side effects.
  - *Consequence:* B treats the context as a prompt. The handoff's "next actions" invite edits and commands before the user's real instruction arrives, and the context is re-read on two turns. If L98 excludes the whole context turn, including B's response, any real changes B made in that turn disappear from later handoffs.
- **Fix (a trade-off for the user to decide):**
  - **(a)** One submission with two visible blocks, the reviewed handoff and the user's body. Both are shown in the composer and sent only on explicit send. That is one turn, leaves no gap for autonomous action, and is still exactly what the user submits.
  - **(b)** Keep option 3, but make the visible, editable default text ask the agent only to acknowledge. Show B's permission mode in the preview. Exclude only the context user message from extraction, not B's resulting items.

**D1-10 · major · Interfaces (L30–41), records (L49–56), phases (L66–76), adapter contract (L84)**
*The design is not concrete enough to implement or verify.*
- **Missing:**
  - field-level request and response types for every method;
  - the logical event's method name and payload;
  - an error code for each failure (stale revision, conflict, paused, each hold reason) mapped to `ErrorCode`, which has no conflict code (`proto/rpc.rs:31–47`);
  - SQLite DDL, keys, indexes and migration numbering;
  - a phase enum with guards, saying which writes must be durable;
  - adapter trait signatures and the outcome enum;
  - actor lifecycle: when actors start and stop, and a bound on their number;
  - module placement, e.g. `core/conversations/{actor,store,meter,context}.rs`;
  - how CPUI maps a logical page cursor onto native ordinal and `snapshotSeq` paging (`cpui/backend.rs:900`);
  - what happens to in-flight native receipts at first bind.
- **Consequence:** implementers will invent the contracts, and reviewers can't check exactly-once delivery and rollback against concrete transitions.
- **Fix:** add a contract appendix with Rust type sketches, a transition table with guards and durable writes, the DDL, the error mapping and the file layout.

**D1-11 · major · Actor (L64), gate (L43)**
*The lock order between the conversation actor and `Thread::operations` is undefined, and L64 conflicts with how native writes work today.*
- **Defect.**
  - *Initial state:* send, drain, steer, interrupt, setOption and respond all hold `Thread::operations` (an async mutex) while awaiting the runtime.
  - *Trigger:* implementing the gate and budget checks inside the drain.
  - *Violated:* L64, "Never hold the actor or a mutex across a runtime wait".
  - *Consequence:* dispatching through the existing `Thread` methods breaks L64 by construction. If the drain awaits a reply from the actor or the budget writer while holding `operations`, and the actor awaits `operations`, they deadlock. A stop queued behind a long `operations` hold is delayed.
- **Code facts:** the lock is taken at `core/sessions.rs:1427, 1520, 1567, 1601, 1618, 1671`. The runtime is awaited under the lock at `1491–1493`.
- **Fix:** define the order. The actor never awaits `operations`; it posts commands and gets results through its mailbox. Budget admission is a non-blocking reservation taken before `operations`. Either relax L64 for the single native write, or move that write out of `operations`.

**D1-12 · major · Gate (L43), compatibility (L30)**
*Legacy writes to member threads are ambiguous, have no error code, and change paired-client behavior without documentation.*
- **Defect.**
  - L43 says both "reject stale or inactive native sends" and "a legacy active send stays on its explicit native thread". When a paired browser sends to A after B became active, the design doesn't say which rule applies.
  - "Conflicting legacy writes" is undefined.
  - Paired clients may send, steer, queue and interrupt today, so a rejection is a visible behavior change.
- **Code facts:** `ErrorCode` has no conflict code (`proto/rpc.rs:31–47`). CPUI reads codes as strings (`cpui/backend.rs:80`) and the browser passes them through (`web/api/ws.ts:192`). A new code is therefore compatible on the wire but displays only generically. See `SECURITY.md:58–62`.
- **Fix:** add a matrix of member role × operation × pending switch, giving allow or reject, the code and the message. Add `conflict`, or reuse `busy`. Update `API.md` and the paired "Allowed" list in `SECURITY.md`.

**D1-13 · major · Delivery unknown (L75), Rejected (L74), `resume` (L38), admission (L131)**
*Unresolvable holds have no way out for the user, reservations can be held forever, and error responses from the agent are not treated as definite.*
- **Defect.**
  - *Initial state:* a Codex `turn/start` response is lost (`DeliveryUnknown`), and the text matches an earlier message. Codex user messages carry no client ID.
  - *Trigger:* the user wants to continue.
  - *Violated:* never send twice, but also never stay stuck.
  - *Consequence:*
    - L38 lets resume proceed only once non-delivery is established, and L131 releases reservations only on proof or settlement. Without proof, the route stays frozen and the reservation is never released.
    - L84 lists only "definite pre-write rejection" as a definite outcome. A correlated error response from the agent, such as an invalid-model reply to `turn/start`, also ends up as "unknown".
    - A failed option restore (L74) freezes the route "until verified", with no way out.
- **Code facts:** `codex/lib.rs:804–828` already separates `DeliveryUnknown` from definite errors; see also `api/jsonrpc.rs:87–89`.
- **Fix:**
  - Add "continue without resending": mark the attempt as possibly delivered, lift the freeze on later writes, and turn the hold into a visible provisional charge.
  - Add a separately confirmed "send again (may duplicate)".
  - Treat "rejected by the agent" as definite non-delivery.
  - Give a failed restore an explicit "accept current settings" action.

**D1-14 · major · Budgets (L129, L131), lazy materialization (L20)**
*The scope of a model budget, and how a model is identified, are undefined.*
- **Defect.**
  - The design doesn't say whether a model budget "across conversations" counts only materialized conversations or every thread using that model, including unbound threads and paired-client sends.
  - It doesn't say how a model is identified across tools, accounts and aliases, for example the same model reached through Claude Code and through ACP.
  - Counting unbound threads requires metering and admission on every thread, which contradicts lazy materialization. Not counting them lets any plain thread bypass the budget.
- **Fix:** either define model scope as every turn Arco dispatches whose confirmed model matches a canonical (provider, model ID) key, metering unbound threads only for turns Arco dispatches; or limit 1.1 model budgets to materialized conversations and say so in the UI.

### Minor

- **D1-15 · Protocol version (L30, L34).** `app.hello` requires an exact match (`core/server/rpc.rs:222–226`), so bumping `PROTOCOL_VERSION` locks out every paired browser bundle. State that it stays at 1 and that the capability revision is separate. For remote callers the probe returns `unauthorized` (`core/server/auth.rs:224–232`), not `not_found`; handle both.
- **D1-16 · Two sources of truth for options (L52, L70, L80).** Native thread options already live in `state.json` overlays and are restored on attach (`core/sessions.rs:1295–1311, 1352–1385, 1658–1668`). Define precedence: the overlay stays authoritative, the binding keeps a snapshot, and restores go through `save_option`.
- **D1-17 · Draft and blob ownership duplicated (L58).** CPUI already persists drafts and image blobs (`cpui/drafts.rs:153–217, 552–599`). Core should hold a payload only from acceptance to settlement, with no reference counts across drafts.
- **D1-18 · Receipt retention unbounded (L54).** Add a bound on count or age per device.
- **D1-19 · Creation marker can vanish after a downgrade (L47).** `State` has no catch-all for unknown fields (`core/home.rs:38–56`), so when 1.0.0 rewrites the file through `change_state` (`core/home.rs:362–369`) it drops any new top-level field. Store the marker under `prefs`, which is kept as raw JSON, or beside the database. Define what happens when the database exists but the marker is missing.
- **D1-20 · Short-lived target keys vs long waits (L22, L34, L68–69).** Store a stable target description in the operation (agent instance, origin or account, model ID, options) and revalidate it at dispatch.
- **D1-21 · Destination sessions created before consent (L70–71, L84).** Creating the destination during Preparing leaves orphans when review is declined. ACP sessions on agents without delete stay in their store (`acp-notes.md:13–16`). Create destinations on another binding at dispatch, and prepare only option changes on the same session.
- **D1-22 · Detecting exhausted quota is unspecified (L25).** Name the signal for each adapter (Codex rate limits in `ThreadUsage`, error classes for Claude and ACP), and keep manual target selection always available.
- **D1-23 · Usage provenance type (L122, L124).** `TokenUsage` has no cache-write field (`proto/lib.rs:598–612`). The Claude adapter folds cache creation into input, and when one side is missing `add_tokens` returns the other, so partial input looks complete (`claude/session.rs:1581–1591, 1603–1608`). Make the internal observation type concrete before conversion: separate cache read and write, and distinguish absent from zero.
- **D1-24 · ACP acceptance evidence (L90).** "Verified acceptance event" is undefined, and ACP prompts carry no client message ID. Define it, for example as the first `session/update` for that session after the write while no other prompt is in flight. State that later writes stay frozen for the whole turn until then.
- **D1-25 · Redaction conflicts with verbatim logs (L118).** `SECURITY.md:47–50` and `ARCHITECTURE.md:171–173` keep prompts, replies and tool payloads verbatim in wire logs so users can verify nothing was injected. Decide explicitly; I recommend keeping local logs verbatim and redacting only exported or public artifacts.
- **D1-26 · Process content in a tracked document (L7, L139–140, L157, L161–163).** The main checkout's state, machine selection, "verify the user's NAS identity" and reviewer counters are workflow notes, not product design (AGENTS.md: no private evidence in commits). Move them to an untracked plan.
- **D1-27 · Name collision (L38).** `conversations.resume` collides with native session resume. Use `release` or `retryHold`.
- **D1-28 · Preview churn, a trade-off (L104).** Invalidating the preview after any running turn finishes forces a re-review in every "wait, then switch" flow. Either allow approving "this preview plus whatever A's finished turn adds at the same tier", or defer the preview until the barrier releases.
- **D1-29 · Documentation drift the design relies on.**
  - `API.md:110` omits the `queue` event, which exists as `ThreadEvent::Queue` (`proto/lib.rs:748–776`).
  - `API.md:59` gives interrupt no semantics, though it clears the queue.
  - `claude-notes.md:80` says file blocks cause `bad_request`, but the adapter filters them out (`claude/session.rs:1427`).

  Fix these alongside the design.

## 5. Over-engineering and simplification opportunities

1. **Record segment boundaries instead of one timeline row per item (L53, L60, L137).** Store only the switch boundaries (binding, native start cursor, native end cursor or open) and one slot per operation. Read item content through the existing native readers. *Safe because* L60 already relies on native before-cursors for the prefix. This removes per-item writes during streaming (each one fully synced), the `(binding, lineage, native item key)` index, sub-ordinals and most echo reconciliation.
2. **Drop option 2 (L107).** L110 says no baseline adapter has a native context channel, so nothing in 1.1 would use it.
3. **Skip model tokenizers (L116).** A labeled byte or character estimate with a margin is enough for tier targets, and real usage comes from the meters anyway.
4. **Skip historical meter backfill (L127).** Budgets count from activation (L129), so enforcement doesn't need history.
5. **Use one cached catalog, filtered in the client (L22, L34).** A few dozen targets need no server paging, cancellation or short-lived keys. Revalidate a stable target description at dispatch (D1-20).
6. **Let the reviewed send be the grant (L118).** Sending a preview that names the source and destination accounts is the explicit authorization; keep an audit row. Drop transitive provenance tracking. *Safe because* L98 already excludes imported handoffs from extraction, so imported material can only leave again through a new reviewed preview.
7. **Core holds payloads only from acceptance to settlement (L58).** Drafts stay with CPUI (D1-17).
8. **Persist per-turn contributions, not every raw observation (L56).** Save each turn's contribution plus a per-stream high-water mark at turn end and on a timer. *Safe because* a crash loses at most one provisional in-flight value, which the next cumulative reading rebuilds.
9. **Create destination sessions at dispatch (L70, L84).** This avoids orphans; review can use cached capabilities.
10. **Use fewer version counters (L51, L54, L64, L70).** The route version can be the conversation revision. The lease is redundant because one actor already serializes each conversation.
11. **Track coverage more coarsely (L55, L100).** Per binding, keep the last native position, the last transferred logical sequence and a list of summarized ranges. That is enough to show omissions and avoid sending the same context twice.
12. **Split durability by need (L47).** Use fully synced writes only for operations, receipts, reservations and bindings. Put extracts and rollups in a rebuildable file with normal sync. *Safe because* losing a "potentially sent" mark could cause a duplicate send, while losing derived data cannot.
13. **Don't export the local-only payloads to TypeScript (L41).** Paired clients can't call these methods, so `web/api/bindings` can stay unchanged.
14. **Send the handoff and the message in one turn.** This is a trade-off; see D1-09.

## 6. What the design already gets right

- Before the single native write it records the exact payload as "potentially sent", and the write happens outside the transaction. A crash means "unknown", nothing is retried automatically, and auth and adapter retries are bypassed for submission (L72, L75, L80). This matches the real risk in `core/service.rs:1268–1306`.
- The authoritative store is separate from the rebuildable index, and receipts are never rebuilt from the index (L47), consistent with `core/storage.rs:329–345`.
- Receipts are durable and keyed by device and `clientMessageId`, with a request digest. A duplicate is answered before the revision check (L54, L64).
- Changes are additive: new methods only, no new variants or required fields on existing streams, and an `not_found`-based capability probe (L30, L41).
- Approvals stay with their binding and runtime generation (L43, L78), matching `core/sessions.rs:1670–1704`.
- The meter rules are careful: snapshots are replaced by revision, high-water marks are kept, intervals are quarantined on reset, `last` is never added to `total`, and leftovers go to an unallocated bucket (L124–127).
- It is honest that budgets are a soft limit (L133).
- Tier sizing clamps optional context and never truncates the current input (L114).
- Protection against accidental triggers builds on the existing completion rules (L23; `cpui/completions.rs:13–36, 146–158`).
- Logical identities are created lazily, with no import wizard or transcript migration (L20).
- The acceptance plan separates simulated, live-CLI and native-UI evidence (L155, L157).

## 7. What I could not check, and why

- **Installed agent protocols and live behavior.** I couldn't check the Codex `turn/start` model override or what `last` means, the scope of Claude's `modelUsage` across resume, or whether the user UUID Arco assigns is kept in Claude's transcript (needed for proof after a restart). I also couldn't check usage in ACP prompt results, early ACP acceptance events, or whether an empty Codex or Claude session leaves a stored record. Starting agents was not allowed.
- **Runtime behavior and performance.** No builds, tests or measurements were allowed, so every performance remark is static reasoning.
- **The main checkout's uncommitted work (L7).** It was excluded by instruction, so I did not assess how it interacts with this design.
- **CPUI timeline internals** (`cpui/timeline.rs`, `cpui/history_load.rs`). I only skimmed them. The logical-cursor gap in D1-10 comes from the paging call (`cpui/backend.rs:900`), not from a full trace.
- **The effective reasoning effort of this review** (see §1).
