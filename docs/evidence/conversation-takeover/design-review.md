# Conversation takeover design review record

Original hashes refer to the private pre-redaction copies. The working documents omit internal identifiers.

This file records the independent design reviews of [the 1.1.0 design](../../conversation-takeover.md). Design reviews D1–D6 are counted here. Code reviews C1–C6 are counted separately in a later file. Earlier entries are preserved when later rounds are added.

| Counter | Value |
| --- | --- |
| Design reviews completed | 5 of at most 6. Design review is closed: D5 approved Revision D4. |
| Latest design verdict | D5: APPROVED |
| Approved design | Revision D4, `docs/conversation-takeover.md`, SHA256 `95c15116c8ff9864769bf762388d860965034dc74dfeb2c3e7bf2c5a6e816532` |
| Code reviews completed | Counted separately in [code-review.md](code-review.md) (8 of 12 after C8; the user extended the code reviews from 6 to 12) |

## D1

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-12 18:02:33 to 18:40:12 |
| Reviewed revision | D0, `docs/conversation-takeover.md`, SHA256 `472f6e9bf03c42f2af383aeb47a89ce1bff579e7a70ccfa4ffc7ff5429401d22`, 165 lines. Rechecked by the coordinator before and after the review. |
| Code baseline | `d47a1dc2852aa2d6fee03e96546c2f3b40294087` in the workflow worktree. The only change in the worktree was the untracked design file, before and after the review. |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Instructed to read only: no edits, builds, agents or subagents. |
| Full report | [d1-reviewer-report.md](d1-reviewer-report.md), private identifiers removed from the reviewer's final message (36,463 characters) |
| Verdict | **REVISE**: 3 blocking, 11 major and 15 minor findings. This round is not a pass. |
| Prior-round recheck | None. D1 is the first round. |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 85 API requests in the reviewer's local Claude Code transcript (18:02:33Z to 18:38:17Z) carry `"model":"claude-opus-5-5"`. All 260 model fields in that transcript, including those in API responses, are `claude-opus-5-5`. The final reply message `msg_011ChxKQDNu1dMGrfqbAPbRc` reports `claude-opus-5-5`. The reviewer quoted the same ID from its own system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max` in its process. All 85 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. Responses do not echo an effort, so the effort the server applied cannot be observed. |
| Reviewer independence | The reviewer's brief contained the user's requirements, the review focus and the paths. It contained no coordinator conclusions. Its context was compacted once. Afterwards it re-ran the identity, hash and HEAD checks and got identical output. | Recorded |

The coordinating session (Kettu `[private session]`, Claude Code session `[private session]`) runs `claude-opus-5-5` at effort **xhigh**, as shown by its request log and `CLAUDE_EFFORT=xhigh`. That does not match the required max effort, so this session wrote no D1 findings. It only checked the reviewer's citations and one upstream protocol fact, as listed below.

### Findings

Severity and wording follow the reviewer. The "Coordinator check" column marks citations the coordinator re-read in the baseline worktree. Findings marked "reviewer only" were not independently re-verified and should be treated as reviewer records.

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| D1-01 | blocking | How the native queue, steering and interrupt behave in a bound conversation is undefined. "Stop A then switch" goes through `interrupt`, which clears the native queue whose receipts were already recorded as accepted. The automatic queue drain bypasses the proposed ingress gate. | Make the conversation actor the only queue for logical operations, never steer a takeover, define when plain sends may steer, make stop non-destructive with editable holds and revoked receipts, route `drain_queue` through the gate, and add V4 cases. | Confirmed: `crates/arco-core/src/sessions.rs:1600-1612` (`clear_queue` at 1605 runs before `session.interrupt`), enqueue records the receipt (`record_send` in `enqueue`, around 2977), and the event loop drains at 1110-1113. |
| D1-02 | blocking | The switch barrier waits for protected background descendants, which interrupt does not end and which can run for hours. | Release the barrier on `has_work()` without descendants. Keep A attached so its descendants stay protected. Only runtime release or restart waits for them. | Confirmed: `sessions.rs:2445-2450` (`has_work` excludes descendants), `sessions.rs:1275-1280` (descendants block only restarts), `docs/ARCHITECTURE.md:142`. |
| D1-03 | blocking | The logical conversation is absent from the thread list, search, notifications and overlays. Each new native member becomes its own sidebar row. There is no batched membership lookup. | Add a desktop-only `conversations.lookup` (128 IDs or fewer) and stream membership changes. Show one row per conversation. Make title, pin, archive, delete and unread logical properties that write through to member overlays. Map search hits and completions to the conversation. Key drafts by conversation. | Confirmed: overlays keyed by native thread ID (`crates/arco-core/src/home.rs:41-46, 80-96`) and `created_here` at `sessions.rs:557`. |
| D1-04 | major | The source of the `@` model catalog is undefined. The existing options path can launch runtimes and leave ACP probe sessions in foreign stores when the cache misses. | Have `targets` read only the option cache and the account registry. A miss shows an explicit per-agent "Load models" action. The picker never launches a runtime. | Confirmed: `crates/arco-core/src/service.rs:1424-1497` calls `options` or `prepare_options` on a miss and persists the result. |
| D1-05 | major | "Never broaden access" has no rule for comparing permissions across tools. New native sessions start at native defaults. | Compare effective values using the existing `danger` flag plus planning and read-only state. Hold a broadening or unknown change for explicit review. Narrow automatically. Record the decision in the marker. | Confirmed: `docs/ARCHITECTURE.md:63`, `normalize_option_danger` at `crates/arco-agent-api/src/lib.rs:29`. |
| D1-06 | major | Codex per-turn usage comes from `tokenUsage.last`, which is one upstream response, not the whole turn. | Count Codex turn usage as the change in `total` within one runtime epoch, attributed by `turnId`, never as `last`. Add a fixture with a multi-request turn. | Confirmed in code at `crates/arco-agent-codex/src/session.rs:134-136, 435-437`. The protocol meaning is confirmed upstream: in `openai/codex` `codex-rs/protocol/src/protocol.rs` (tag rust-v0.63.0), `append_last_usage` adds `last` to `total` and stores only the latest increment in `last`. Coordinator addition: upstream `fill_to_context_window` rewrites `total` to the context window, which the meter must treat as a reset. Upstream `TokenUsageBreakdown` on main adds `cacheWriteInputTokens`, which the current mapping ignores. |
| D1-07 | major | The reservation estimate is undefined and leaves out re-reading the context on every model request, which can make real use 10–100 times the reservation. | Estimate from context occupancy or last observed input times expected requests per turn, plus an output allowance. Let policies choose which dimensions count. State in the UI that overrun is expected. | Fixture fact confirmed: `crates/arco-agent-claude/src/history.rs:1674` has 312,416 cache-read tokens on one message. The estimate formula is the reviewer's proposal. |
| D1-08 | major | The extractor promises classification by meaning (decisions, inferred state, contradiction links) without model calls, which deterministic rules cannot deliver or test. | Extract by structure only: verbatim user messages, final assistant messages, edit and diff locations, commands with exit codes, plan entries, notices and approval outcomes. Define a starting point for legacy threads. | Reviewer only (design reasoning; cited structures at `crates/arco-proto/src/lib.rs:400-488`). |
| D1-09 | major, includes a trade-off | A separate context turn invites autonomous action before the real message, doubles context reads, and excluding whole handoff turns can erase real edits from later handoffs. | Choose between (a) one submission with two visible, reviewed blocks, or (b) keep the separate turn with an acknowledge-only default, show the destination permission mode, and exclude only the context message from extraction. | Reviewer only (trade-off for the design author to decide with rationale). |
| D1-10 | major | The design is not concrete enough to implement or verify. | Add a contract appendix: request and response types, the logical event payload, error mapping, SQLite DDL and migrations, a phase enum with guards and durable writes, adapter trait signatures, actor lifecycle and bounds, module layout, logical-to-native paging and first-bind handling of in-flight receipts. | Confirmed by inspection of the design: none of these artifacts are present. |
| D1-11 | major | The lock order between the conversation actor and `Thread::operations` is undefined. The existing native writes await the runtime under that mutex, which conflicts with the design's rule. | Define the order: the actor never awaits `operations`, budget admission is reserved first without blocking, and either relax the rule for the single native write or move that write out of `operations`. | Confirmed: `sessions.rs:1427, 1520, 1567, 1601, 1618, 1671` take the lock, and 1491-1493 await the runtime under it. |
| D1-12 | major | Legacy writes to member threads are ambiguous, lack an error code and change paired-client behavior without documentation. | Add a matrix of member role × operation × pending switch with allow or reject, code and message. Add `conflict` or reuse `busy`. Update `docs/API.md` and `SECURITY.md`. | Confirmed: `ErrorCode` has no conflict variant (`crates/arco-proto/src/rpc.rs:31-47`). |
| D1-13 | major | Unresolvable holds have no exit, reservations can be held forever, and a correlated agent error response is not treated as definite. | Add "continue without resending" (provisional charge, freeze lifted), a separately confirmed "send again (may duplicate)", treat a rejection by the agent as definite non-delivery, and give a failed restore an "accept current settings" action. | Confirmed: `crates/arco-agent-codex/src/lib.rs:804-828` already separates `Unconfirmed` from other errors. |
| D1-14 | major | The scope of a model budget and the identity of a model across tools, accounts and aliases are undefined, and conflict with lazy materialization. | Either meter every turn Arco dispatches under a canonical (provider, model ID) key, or limit 1.1 model budgets to materialized conversations and say so in the UI. | Reviewer only (design gap). |
| D1-15 | minor | Bumping `PROTOCOL_VERSION` would lock out paired browsers. Remote probes return `unauthorized`, not `not_found`. | Keep version 1 and a separate capability revision. Handle both codes. | Confirmed: `crates/arco-core/src/server/rpc.rs:222-226`. |
| D1-16 | minor | There are two sources of truth for native options. | The overlay stays authoritative. The binding keeps a snapshot. Restores go through `save_option`. | Reviewer only |
| D1-17 | minor | Draft and blob ownership are duplicated between Core and CPUI. | Core holds payloads only from acceptance to settlement. | Reviewer only |
| D1-18 | minor | Receipt retention is unbounded. | Bound it by count or age per device. | Reviewer only |
| D1-19 | minor | The creation marker in `state.json` would be dropped when 1.0.0 rewrites the file. | Store it under `prefs` or beside the database. Define the case of a database without a marker. | Confirmed: `State` uses `#[serde(default)]` without a catch-all field (`home.rs:39-56`). |
| D1-20 | minor | Short-lived target keys do not survive long waits. | Store a stable target description and revalidate it at dispatch. | Reviewer only |
| D1-21 | minor | Destination sessions created before consent can be orphaned. | Create other-binding destinations at dispatch. Prepare only same-session option changes. | Reviewer only |
| D1-22 | minor | Detection of exhausted quota is unspecified. | Name the signal per adapter. Keep manual selection always available. | Reviewer only |
| D1-23 | minor | The usage provenance type is not concrete. The Claude mapping folds cache creation into input and treats a partial sum as complete. | Define the internal observation type with separate cache read and write and absent distinct from zero. | Confirmed: `crates/arco-agent-claude/src/session.rs:1581-1608`. |
| D1-24 | minor | ACP "verified acceptance event" is undefined. | Define it, for example as the first `session/update` after the write with no other prompt in flight, and keep later writes frozen until then. | Reviewer only |
| D1-25 | minor | Redacting RPC diagnostics conflicts with verbatim local wire logs. | Keep local logs verbatim and redact only exported or public artifacts. | Reviewer only |
| D1-26 | minor | Workflow notes (main checkout state, machine selection, NAS identity, review counters) sit in a tracked product document. | Move them to an untracked plan or this evidence folder. | Confirmed by inspection of design lines 7, 139-140, 157 and 161-163. |
| D1-27 | minor | `conversations.resume` collides with native session resume. | Rename it, for example `release` or `retryHold`. | Reviewer only |
| D1-28 | minor, trade-off | Invalidating the preview after every finished turn forces re-review in every "wait, then switch" flow. | Allow approving "this preview plus A's finished turn at the same tier", or defer the preview until the barrier releases. | Reviewer only |
| D1-29 | minor | Documentation the design relies on has drifted (`queue` event, interrupt semantics, Claude file blocks). | Fix it alongside the design. | Reviewer only |

### Simplifications the reviewer recommends

These are not blocking. The design author should accept or reject each with a reason in the next revision.

1. Store segment boundaries and one slot per operation instead of one fully synced timeline row per streamed item.
2. Drop delivery option 2, since no baseline adapter has a native context channel.
3. Use a labeled byte or character estimate instead of model tokenizers.
4. Skip historical meter backfill, since budgets count from activation.
5. Use one cached target catalog filtered in the client, revalidated at dispatch.
6. Treat the reviewed send as the cross-account grant, with an audit row, and drop transitive provenance tracking.
7. Core holds payloads only from acceptance to settlement.
8. Persist per-turn contributions and per-stream high-water marks, not every raw observation.
9. Create destination sessions at dispatch.
10. Use fewer version counters. The route version can be the conversation revision, and the lease is redundant under one actor.
11. Track coverage per binding as last native position, last transferred sequence and summarized ranges.
12. Use fully synced writes only for operations, receipts, reservations and bindings. Keep derived extracts and rollups in a rebuildable store with normal sync.
13. Do not export the local-only payloads to the TypeScript bindings.
14. Send the handoff and the message in one turn (see D1-09).

### What must change before D2

1. Resolve D1-01, D1-02 and D1-03.
2. Address D1-04 to D1-14, with a rationale for any rejected fix or chosen trade-off (D1-09, D1-28).
3. Respond to each minor finding and each simplification, at least with accept or reject and a reason.
4. Keep the D0 to D1 change list so D2 can recheck every fix and look for regressions.

### Process notes

- The workflow step asks for a commit on the branch. The task forbids commits and `AGENTS.md` forbids delegated workers from committing. These files are therefore left uncommitted in the worktree.
- No builds, tests, agent launches or remote machine access happened in this round.

## D2

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-12 18:53:19 to 19:24:32 |
| Reviewed revision | Design Revision D1, `docs/conversation-takeover.md`, SHA256 `7298c57bc2d19ad1e2dfea0be929ea8ea8c6aed76065fae439240615f034c44e`, 376 lines. Rechecked by the coordinator before and after the review. Also reviewed: the author's [D0 to D1 change list](d1-response.md) (SHA256 `2bb31e897d918fd52475b75f3cef8a5a19740cfdba1997e173a173134c142652`) and the working-tree edits to `SECURITY.md`, `docs/API.md` and `docs/agents/claude-notes.md`. |
| Code baseline | `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. The worktree status was the same before and after the review: three modified tracked docs, the untracked design and this evidence folder. |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | A fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Instructed to read only. It did not share context with the D1 reviewer. It received the D1 report and the change list as inputs to recheck, and no coordinator conclusions. |
| Full report | [d2-reviewer-report.md](d2-reviewer-report.md), private identifiers removed from the reviewer's final message (33,013 characters) |
| Verdict | **REVISE**: no blocking finding. D1-10 (major) is only partly resolved, and the revision introduced 7 major and 12 minor findings (D2-01 to D2-19). This round is not a pass. |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 77 API requests in the reviewer's local transcript (18:53:20Z to 19:22:51Z) carry `"model":"claude-opus-5-5"`. All 232 model fields in that transcript, including those in API responses, are `claude-opus-5-5`. The final reply message `msg_011ChxNoLkPwmZmotmJdKR1p` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 77 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |

As in D1, the coordinating session runs at effort xhigh and wrote no D2 findings. It only checked the reviewer's citations.

### Recheck of D1 findings

The reviewer rechecked every D1 finding and simplification against Revision D1. Its full table is in the report.

| Status | IDs |
| --- | --- |
| Resolved | D1-02, D1-04, D1-05, D1-06 (in the design; installed protocol still to validate), D1-07, D1-08, D1-11, D1-13, D1-15, D1-16, D1-17, D1-20, D1-21, D1-22, D1-23, D1-25, D1-26, D1-27, D1-29 |
| Resolved, with a justified trade-off or minor gaps | D1-03, D1-09 (option A), D1-14 (managed conversations only), D1-28 (deferred preview) |
| Partly resolved | D1-01 (see D2-03, D2-04, D2-09), D1-10 (see D2-04, D2-06, D2-07, D2-08), D1-12 (see D2-04, D2-09, D2-10), D1-18 (see D2-02), D1-19 (see D2-05), D1-24 (see D2-01) |
| Not resolved | None |
| Simplifications | Resolved: S01–S05, S07–S09, S13, S14. Partly: S06 (no storage for lineage or grants), S10 (separate layout revision and duplicate lineage and epoch counters remain), S11 (justified), S12 (storage of rebuildable data unspecified). |

### New findings

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| D2-01 | major | ACP acceptance proof is the `session/prompt` result, which arrives only when the turn ends. B's live output has no segment, a crash mid-turn always ends in Unknown, and an error after tool updates could be treated as a rejection and resent. | Open a provisional segment at the write. Treat any successful result, including `cancelled`, as proof. Count an error as non-execution only when no `session/update` arrived after the write. Make "Continue without resending" the restart default. Disable the adapter's -32000 resubmission in `submit_once`. Add V3 and V5 cases. | Confirmed: `crates/arco-agent-acp/src/session.rs:545-560` completes the turn on the prompt reply; `session.rs:235-271` resubmits after -32000; `docs/agents/acp-notes.md:49-53, 119-123` shows updates before the result. |
| D2-02 | major | The device sequence fence fails under concurrent requests (a lower sequence committed after a higher one looks retired) and under time-based eviction. | Preferred: keep logical receipts for as long as operation history and drop epochs, sequences, `device_fence` and ordered allocation. Otherwise define a watermark and evict in ascending sequence only. Replace the 65,536-key legacy cliff and define renewal for the shared `local` device. | Code facts confirmed: requests are spawned concurrently (`crates/arco-core/src/server.rs:647`), `docs/API.md:24` allows out-of-order completion, and every local client shares device key `local` (`crates/arco-core/src/server/auth.rs:149-154`). The failure is design reasoning. |
| D2-03 | major | First-bind migration can bring back a queued message that was cancelled or edited between the snapshot and the commit. | Put cancel, edit and steerQueued under the permit gate. Compare live queue IDs with the snapshot at commit and abort on mismatch. Add the race to V4. | Confirmed: `cancel_queued` takes only the state lock (`crates/arco-core/src/sessions.rs:1555-1564`) and both RPCs call it directly (`crates/arco-core/src/server/rpc.rs:436-449`). |
| D2-04 | major | Queued content and holds have no defined path to CPUI or legacy clients. `Op` carries no content, browsers lose their own queued rows, per-device filtering of the broadcast `queue` event leaks content or causes sequence gaps, and a legacy send that is accepted then held has no response shape. | Mirror the actor FIFO, holds included, into the native queue view with stable slot IDs as 1.0 does, or specify per-connection rewriting under the same sequence. Give CPUI a content-carrying DTO. Refuse legacy sends that would be held, with a specific `busy` reason. | Confirmed: `QueuedMessage` has no device field (`crates/arco-proto/src/lib.rs:732-738`), snapshots carry `queue` (`crates/arco-proto/src/rpc.rs:375`), and browsers reopen on any sequence gap (`apps/web/src/state/store.ts:480-481`). |
| D2-05 | major | Store initialization and loss can lock managed writes out permanently: a crash between marker and commit, or loss of the database without a backup, blocks writes with no in-app recovery. | Two-phase marker (`initializing`, then `committed`). Add a confirmed "Reset managed conversations" action. Take periodic verified backups or stop relying on backup as the only recovery. | Confirmed by inspection of design lines 42 and 299. |
| D2-06 | major | The two phase tables use different names. "Possible" and "Settled" appear in only one. Several transitions are missing, and the restart rules conflict. | One canonical phase enum with wire strings, a complete guarded table including the missing rows, and restart behavior for every phase. | Confirmed by inspection of design lines 61-77 and 258-275. |
| D2-07 | major | The schema and contracts lag behind the prose: no storage for extracts, grants, audit, revocation, source-account lineage or configuration history; no methods for membership subscription, grant revocation, model-policy listing or queued content; Core-owned identifiers placed in adapter types; ambiguous cursor, usage and marker types. | Add the tables, fields and methods. Move Core-owned identifiers out of adapter types. Define subscription semantics. | Confirmed by inspection: Appendix C has no grant, extract or configuration-history table, and Appendix A has no membership subscription or revocation method. |
| D2-08 | minor | Persisted segment bounds must not be Core ordinals, which are rebuilt list indexes. | Store native item or turn keys and resolve them per snapshot. | Confirmed: ordinal is index plus one (`crates/arco-core/src/sessions.rs:2876-2880`). |
| D2-09 | minor | An explicit steer on a managed thread fails with `busy` where 1.0 falls back to queuing. | Fall back to queuing with a notice, or document the change. | Confirmed: `apps/windows-cpui/src/chat.rs:1250-1256` steers only on preference and otherwise queues. |
| D2-10 | minor | A legacy interrupt cannot name a generation. | Target the generation running when Core receives it. | Reviewer only |
| D2-11 | minor | `conversations.changed` mixes the global membership sequence with the per-conversation sequence. A new `ServerEvent` variant would change the exported browser binding. | Separate the streams. Mark the variant `#[ts(skip)]` or use a separate event type. | Confirmed: `ServerEvent` derives `TS` with `#[ts(export)]` (`crates/arco-proto/src/rpc.rs:70-74`). |
| D2-12 | minor | Core overlays have no unread state. Unread is per-device CPUI preference data, and there are no native acknowledgements. | Seed unread from desktop preferences and drop native acknowledgement projection. | Confirmed: no `unread` in `crates/arco-core/src/home.rs`; `prefs.unreadCompleted` in `apps/windows-cpui/src/catalogue.rs:95-168`. |
| D2-13 | minor | An unused candidate session appears as its own row in every client. | Keep unused candidates as hidden members and document it for paired clients. | Reviewer only (consistent with `created_here` at `crates/arco-core/src/sessions.rs:557`). |
| D2-14 | minor | Preview sizing lacks input sizes, `Preview` lacks fields promised in prose, returned content needs block roles, and checking `expectedRevision` on plain submits causes spurious `busy`. | Add the fields, keep block roles on return, and check the revision only on explicit route changes. | Reviewer only |
| D2-15 | minor | Image bytes are placed in the operation transaction while another section says to store references to large payloads. | Write content-addressed files synced before the transaction and keep hashes in the operation. | Confirmed by inspection of design lines 53 and 143. |
| D2-16 | minor | Catalog age has no stored timestamp. | Store the age separately so browser bindings stay unchanged. | Reviewer only |
| D2-17 | minor | The "registry gate" name collides with the agent `Registry`, whose guard is taken while `operations` is held. Attach and idle release must honor the in-flight flag. | Rename the gate, take `Registry::enter` outside `operations` on managed submit, and require the in-flight check. | Confirmed: `registry.enter` at `crates/arco-core/src/service.rs:1284`. |
| D2-18 | minor | Deferred review has no surface or notification, so an unattended "wait, then switch" stalls silently. | Define a review surface separate from the composer and a notification. | Reviewer only |
| D2-19 | minor | Pre-existing: `threads.steerQueued` is missing from the API method catalogue. | Document it. | Confirmed: handled at `crates/arco-core/src/server/rpc.rs:450`, absent from `docs/API.md`. |

### Simplifications the reviewer recommends

1. Keep receipts as long as operation history and remove device epochs, sequences, `device_fence` and the legacy cap (resolves D2-02).
2. Keep Waiting and Preparing in memory, persist only Queued, Held, Dispatching, Unknown and terminal phases, and add a one-transaction fast path for idle submits without review. The current table forces three or four fully synced commits before the native write.
3. Keep 1.0 queue visibility for every subscriber (resolves D2-04).
4. Drop the 32-account lineage cap.
5. Merge `layout_revision` into the conversation revision and use one name for lineage and epoch.
6. Reduce `conversations.capabilities` to store health and key data, since CPUI and Core ship together.
7. While a model policy is active, enroll new CPUI-started threads automatically and show the covered share (D1-14).

### What must change before D3

1. Resolve D2-01 to D2-07, which also completes D1-01, D1-10, D1-12, D1-18, D1-19 and D1-24.
2. Respond to each minor finding D2-08 to D2-19 and each simplification above with accept or reject and a reason.
3. Keep a D1 to D2 change list so D3 can recheck every fix and look for regressions.

### Process notes

- Same commit conflict as D1: the files stay uncommitted.
- No builds, tests, agent launches or remote machine access happened in this round.

## D3

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-12 19:34:19 to 20:03:37 |
| Reviewed revision | Design Revision D2, `docs/conversation-takeover.md`, SHA256 `e41a158cd6f1fc6271f3fc77a5e182a7e766fb0a77ad8195829af842077ca6f0`, 482 lines. Rechecked by the coordinator before and after the review. Also reviewed: the author's [D1 to D2 change list](d2-response.md) (SHA256 `6fb755fdb42db160663e8cae3ce55e06eb7fc619becfa75b5136738d86664140`) and the working-tree edits to `SECURITY.md`, `docs/API.md` and `docs/agents/claude-notes.md`. |
| Code baseline | `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. The worktree status was the same before and after the review. |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | A fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Instructed to read only. No context shared with earlier reviewers. Inputs to recheck: the D2 and D1 reports and both change lists, with no coordinator conclusions. |
| Full report | [d3-reviewer-report.md](d3-reviewer-report.md), private identifiers removed from the reviewer's final message (29,761 characters) |
| Verdict | **REVISE**: no blocking finding. Every earlier blocking and major finding (D1-01 to D1-14, D2-01 to D2-07) is resolved. D2-08 and D2-10 (minor) are partly resolved. The revision adds 1 major (D3-01) and 9 minor findings (D3-02 to D3-10, of which D3-10 is pre-existing). This round is not a pass. |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 68 API requests in the reviewer's local transcript (19:34:19Z to 20:01:06Z) carry `"model":"claude-opus-5-5"`. All 199 model fields in that transcript, including those in API responses, are `claude-opus-5-5`. The final reply message `msg_011ChxRiXDeEQhSMA5xD2a2Y` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 68 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |

The coordinating session still runs at effort xhigh and wrote no D3 findings. It only checked the reviewer's citations.

### Recheck of earlier findings

| Status | IDs |
| --- | --- |
| Resolved | D2-01 to D2-07, D2-09, D2-11 to D2-19; D2 simplifications 1 to 7; D1-01, D1-10 (for what it listed), D1-12 (minor gaps), D1-18 (trade-off justified), D1-19, D1-24 |
| Partly resolved | D2-08 (ACP, Devin and Antigravity have no stable item keys, see D3-01), D2-10 (only the runtime generation exists, see D3-03) |
| Not resolved | None |
| Regression spot check | No regression in D1-02, D1-04, D1-05, D1-06, D1-07, D1-08, D1-09, D1-11, D1-13, D1-16, D1-21, D1-23, D1-25 or D1-28 |

### New findings

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| D3-01 | major | `coverage.lo/hi`, `checkpoint.transferred_through`, `Section.first/last` and `extract.seq` are integers with no defined meaning. The only integer positions in the code shift after restarts or rebuilds, and ACP item IDs never match after a restart, so returns can repeat or omit context and ACP boundaries stay permanent gaps. | Define one durable position (binding, epoch, native user-turn number) recorded at settlement with the native key when present and a user-message digest. Use it for coverage, checkpoints, sections, extract keys and as the segment fallback. A digest mismatch starts a new epoch. Add V1 and V6 cases for restart, extract rebuild and history rebuild. | Confirmed: ACP IDs are `acp:{instance}:{kind}:{counter}` (`crates/arco-agent-acp/src/session.rs:1296-1299`) with a per-process live instance and 0 for replay (`session.rs:184-188`); `store_ids: true` for Devin (`crates/arco-agent-acp/src/devin_history.rs:138`) and Antigravity (`crates/arco-store-antigravity/src/lib.rs:604`); ordinals are list indexes (`crates/arco-core/src/sessions.rs:2876-2880`). |
| D3-02 | minor | Which ACP error codes count as a definite refusal is not listed. | Add a table: -32700, -32600, -32601, -32602 and -32000 with continuous observation and no update are rejected; -32800 is receipt after any update, otherwise unknown; -32603 and others are unknown unless execution is proven. | Confirmed: the adapter maps -32800 to cancelled and every other error to error (`crates/arco-agent-acp/src/session.rs:561-571`). |
| D3-03 | minor | A legacy interrupt can still stop the next turn, because the only generation is the runtime generation, which consecutive turns share. | Capture a per-dispatch identity (attempt ID or a per-thread turn counter) at RPC ingress and compare it at the gate, or drop the API.md claim. | Confirmed: generation changes only at `crates/arco-core/src/sessions.rs:1215, 1395, 2024`; `threads.interrupt` carries only a thread ID (`crates/arco-core/src/server/rpc.rs:459-463`). |
| D3-04 | minor | Paired-client queue controls are ambiguous: ownership of "own unsent slot", mirroring of entries that carry a handoff, a misleading "change pending" reason for held entries, and undocumented head-only steering. | Define ownership, never mirror handoff-bearing entries, add a "Held messages are waiting" reason with a way for a device to discard its own holds, and document head-only steering. | Reviewer only (consistent with `QueuedMessage {id, content}` at `crates/arco-proto/src/lib.rs:735-738`). |
| D3-05 | minor | Hiding candidates misses `ThreadCompleted` and summary upsert broadcasts and index writes. The docs understate that candidates stay hidden for their whole unconfirmed turn. | Name every filter point (`publish_thread_change`, `ThreadCompleted`, index writes, `threads.active`, `threads.lookup`, search), test them, and reword API.md and SECURITY.md. | Confirmed: `ThreadCompleted` is published at `crates/arco-core/src/sessions.rs:1141`. |
| D3-06 | minor | First bind does not block history rollback, so a binding can be created over a just-rewritten history at epoch 0. | Add rollback, rewindFiles and setOption to the permit list, or add a native history-revision counter to the commit-time check. | Confirmed: `editable_history` checks only `has_work` (`crates/arco-core/src/sessions.rs:2451-2457`); rollback is reachable at `crates/arco-core/src/server/rpc.rs:391-395`. |
| D3-07 | minor | A steer reserves the full context budget a second time, roughly doubling exposure for one turn. | Define R per dispatch kind: turn as now, steer as ceil((U+M)×K)+O attached to the owning attempt, side question with K = 1. | Reviewer only (design arithmetic). |
| D3-08 | minor | Remaining schema gaps: provenance rows per operation versus "by reference", no location for the recovery journal, no request count for K, nullable turn for unknown attempts, no desktop steer method for `canSteer`, 1.0 outbox records mistaken for managed artifacts, and missing CPUI files in the layout. | Fix each item as listed in the report. | Reviewer only, except (f): 1.0 send-recovery records exist in `apps/windows-cpui/src/drafts.rs` as cited. |
| D3-09 | minor | Phase-table ambiguities: no row for "Send again", no hold reason for dependents of a "possible" attempt, and no ordering rule for active-route `setOption`. | Add the row and reason, and choose whether `setOption` waits behind queued entries. | Confirmed by inspection of design lines 78, 309, 311, 319, 341 and 354. |
| D3-10 | minor, pre-existing | In 1.0 a failed `steerQueued` keeps the entry, so a steer with unknown delivery is sent again after the turn, unlike `drain_queue`. The new API row omits this. | Document the behavior in API.md. Fixing 1.0 behavior is outside this design. | Confirmed: `SteerQueueGuard` only clears `steering_queue` (`crates/arco-core/src/sessions.rs:106-112`); the entry is removed only on success (`sessions.rs:1594-1597`); `drain_queue` drops unknown-delivery entries (`sessions.rs:1548-1551`). |

### Simplifications the reviewer recommends

1. Drop periodic backups and Restore for 1.1. Keep the pre-migration backup and Reset, since native histories remain the source of truth. The current rusqlite build lacks the `backup` feature; `VACUUM INTO` avoids a dependency change if backups stay.
2. Remove "require fresh pairing after destructive recovery", since device credentials live in `state.json`, which recovery does not touch.
3. Answer missing desktop receipts definitively with a Core boot ID, keeping `unknown` for legacy keys and current-boot keys.
4. Optionally continue plain, never-dispatched queued entries after restart when their route still checks out, or at least offer "continue all".
5. Store provenance once per binding epoch from the transfer point, not one row per operation and account.
6. Measure the fast-path cost of hashing, syncing and renaming each image before the single transaction, and consider inlining small images.

### What must change before D4

1. Resolve D3-01, which also completes D2-08.
2. Resolve D3-03, which completes D2-10, and respond to D3-02 and D3-04 to D3-10.
3. Respond to each simplification above with accept or reject and a reason.
4. Keep a D2 to D3 change list so D4 can recheck every fix and look for regressions.

### Process notes

- Same commit conflict as D1: the files stay uncommitted.
- No builds, tests, agent launches or remote machine access happened in this round.

## D4

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-12 20:12:02 to 20:36:38 |
| Reviewed revision | Design Revision D3, `docs/conversation-takeover.md`, SHA256 `2764070273a29e226e8c7fa145a1bceb28754e51eac20a65b719c9a711b88cc7`, 550 lines. Rechecked by the coordinator before and after the review. Also reviewed: the author's [D2 to D3 change list](d3-response.md) (SHA256 `68a969e3b70cdd22580c9ff9aac4d1c27e052550083a79b9e08fc64124d3cbe9`) and the working-tree edits to `SECURITY.md`, `docs/API.md` and `docs/agents/claude-notes.md`. |
| Code baseline | `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. The worktree status was the same before and after the review. |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | A fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Instructed to read only. No context shared with earlier reviewers. |
| Verdict rule in the brief | APPROVED only if no blocking or major finding remains open, earlier or new, and every earlier blocking and major finding is resolved or has a justified trade-off. Minor findings alone do not prevent approval. "Major" is reserved for defects that cause wrong behavior (lost or duplicated messages, wrong routing, data or privilege leaks, wrong accounting, deadlocks, unbounded cost) or block implementation. This states explicitly the standard applied in D1 to D3. |
| Full report | [d4-reviewer-report.md](d4-reviewer-report.md), private identifiers removed from the reviewer's final message (24,271 characters) |
| Verdict | **REVISE**: no blocking finding. Every earlier blocking and major finding remains resolved, and D2-08 and D2-10 are now resolved. D3-01 is partly resolved and its remaining defect is the new major D4-01. Six minor findings (D4-02 to D4-07). This round is not a pass. |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 60 API requests in the reviewer's local transcript (20:12:03Z to 20:35:20Z) carry `"model":"claude-opus-5-5"`. All 183 model fields in that transcript, including those in API responses, are `claude-opus-5-5`. The final reply message `msg_011ChxUKvjDZfgDxXN6dABws` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 60 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |

The coordinating session still runs at effort xhigh and wrote no D4 findings. It only checked the reviewer's citations.

### Recheck of earlier findings

| Status | IDs |
| --- | --- |
| Resolved | D3-02 to D3-10; D3 simplifications S1, S2, S4, S5, S6; D2-08; D2-10 |
| Declined with a justified reason | S3 (a Core boot ID cannot prove store continuity after a restore from an older snapshot, so missing receipts stay unknown) |
| Partly resolved | D3-01 (mechanism defined, but the digest is not reproducible from native history, see D4-01; a new epoch discards still-valid coverage, see D4-04) |
| Regression check | No regression in D1-01 to D1-14 or D2-01 to D2-07 |

### New findings

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| D4-01 | major | The D3-01 turn digest covers content the native store does not reproduce. After a restart, an ACP two-block handoff or file mention, and a Claude turn with a file mention, digest differently from the live record. Each restart then starts a new epoch, reopens all spans and offers delivered content again, or leaves ranges permanently unverified. | Digest a per-adapter stored form (Claude: blocks after `prompt_blocks`; ACP family: merged text, canonical absolute file paths, images by MIME and hash only when replayed; Codex: the native echo). Store the handoff boundary as a byte offset in the stored form. Treat a mismatch as unverified unless the adapter's stored form is certified by conformance tests. Start a new epoch only on positive rewrite evidence. Add V6 restart cases. | Confirmed: ACP replay merges adjacent user text (`crates/arco-agent-acp/src/session.rs:1457-1466`) and merges ID-less consecutive user messages (`session.rs:1404-1410`); ACP sends and replays absolute file URIs (`crates/arco-agent-acp/src/mapping.rs:166-177, 220-228`); Claude filters `File` blocks from the prompt (`crates/arco-agent-claude/src/session.rs:1421-1427`) and ignores a repeated user ID (`crates/arco-agent-claude/src/events.rs:197-199`). |
| D4-02 | minor | Managed `setOption` on the active member now needs an idle thread, unlike 1.0, which blocks narrowing access during a turn. | Allow the change during a turn when nothing older is queued, always allow narrowing, and update API.md. | Confirmed: 1.0 `set_option` has no running-turn check (`crates/arco-core/src/sessions.rs:1614-1650`). |
| D4-03 | minor | A stop that arrives between turns is a no-op, so the next queued entry is still sent, contrary to the plain-stop rule and API.md. | When idle, send no interrupt but still convert the member's runnable entries to holds, or narrow the API.md claim. | Confirmed: 1.0 interrupt clears the queue whether or not a turn runs (`crates/arco-core/src/sessions.rs:1600-1612`). |
| D4-04 | minor | A new epoch discards coverage and provenance for the unchanged prefix, and a fork loses its parent's provenance. | Carry rows forward for the longest prefix whose anchors still verify. Copy provenance to a fork up to the fork point or mark it restricted. | Reviewer only |
| D4-05 | minor | User pins, confirmations and cross-destination exclusions have no durable storage; the only extract store is disposable. | Add a durable label table keyed by position with scope, revision and audit fields. | Confirmed by inspection: Appendix C has no such table. |
| D4-06 | minor | It is unclear whether a new conversation's first binding is hidden like a takeover candidate, which would hide new desktop conversations and their approvals from paired devices. | State that only takeover destinations are candidates. | Reviewer only |
| D4-07 | minor | Contract gaps: one `reason` column versus several hold reasons, undefined history fingerprint, coverage on late proof of a possible transfer, no bulk release for route-confirmation holds, meaning of `transferred_through`, two undefined terms, three more CPUI files. | Fix each item as listed in the report. | (b) confirmed: Core's rebuild marker is the in-memory `history_since` (`crates/arco-core/src/sessions.rs:139, 2598`). Others reviewer only. |

### Simplifications the reviewer recommends

1. Use digests only where stable native keys are missing (ACP, Devin, Antigravity). For Codex and Claude rely on keys and treat a missing key as a rewrite.
2. Keep the whole managed store in one directory so Reset becomes an atomic directory rename, replacing the staged external journal.
3. Derive `checkpoint.transferred_through` and `native_progress.verified_through` on read, or label them as caches updated in the same transaction.
4. Skip candidate handling for a new conversation's first binding, and return `setOption` to 1.0 behavior when nothing older is queued.

### What must change before D5

1. Resolve D4-01, which completes D3-01.
2. Respond to D4-02 to D4-07 and to each simplification above with accept or reject and a reason.
3. Keep a D3 to D4 change list so D5 can recheck every fix and look for regressions.

### Process notes for D4

- Same commit conflict as D1: the files stay uncommitted.
- No builds, tests, agent launches or remote machine access happened in this round.

## D5

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-12 20:43:41 to 21:05:24 |
| Reviewed revision | Design Revision D4, `docs/conversation-takeover.md`, SHA256 `95c15116c8ff9864769bf762388d860965034dc74dfeb2c3e7bf2c5a6e816532`, 615 lines. Rechecked by the coordinator before and after the review. Also reviewed: the author's [D3 to D4 change list](d4-response.md) (SHA256 `fbb1757bf0cc9b60ca9c59797e35c7ef78d5b12ec599241125ed419d56da5be5`) and the working-tree edits to `SECURITY.md`, `docs/API.md` and `docs/agents/claude-notes.md`. |
| Code baseline | `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. The worktree status was the same before and after the review. |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | A fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Instructed to read only. No context shared with earlier reviewers. |
| Verdict rule in the brief | Same as D4: approval requires no open blocking or major finding and every earlier blocking and major finding resolved or justified. Minor findings alone do not prevent approval. |
| Full report | [d5-reviewer-report.md](d5-reviewer-report.md), private identifiers removed from the reviewer's final message (22,027 characters) |
| Verdict | **APPROVED**: no blocking or major finding is open. D4-01 to D4-07 and D3-01 are resolved. Every earlier blocking and major finding remains resolved. Nine new minor findings (D5-01 to D5-09) carry into implementation. |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 63 API requests in the reviewer's local transcript (20:43:41Z to 21:04:14Z) carry `"model":"claude-opus-5-5"`. All 184 model fields in that transcript, including those in API responses, are `claude-opus-5-5`. The final reply message `msg_011ChxWXgK7FoemELGe1JFpK` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 63 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |

The coordinating session still runs at effort xhigh and wrote no D5 findings. It only checked the reviewer's citations.

### Recheck of earlier findings

| Status | IDs |
| --- | --- |
| Resolved | D4-01 (completes D3-01), D4-02 to D4-07, D4 simplification S3 and S4 |
| Partly accepted with a justified trade-off | S1 (keys preferred for Claude and Codex, stored forms kept for keyless readers and import ranges), S2 (one store directory, external reset journal kept) |
| Regression check | No regression in D1-01 to D1-14 or D2-01 to D2-07 |

### Minor findings carried into implementation

The reviewer asks that D5-01 to D5-04 go into the implementation specification before coding. D5-01 belongs to the same class as D4-01, but its effect is bounded: an epoch advances at most once per deduplicated rewrite and only if the reader rule is implemented literally. The reviewer classified it as minor, and the coordinator did not change the severity.

| ID | Finding | Implementation action | Coordinator check |
| --- | --- | --- | --- |
| D5-01 | Steers count as separate user turns in the Claude, ACP replay and Devin readers, while the design says folded steering does not start a turn. | Add a turn-start rule per reader profile, assign settled positions by that rule rather than by Core's live turn grouping, and add steer, mid-turn input and Kiro steering cases to certification and V6. | Confirmed: Claude history starts a turn per top-level user entry (`crates/arco-agent-claude/src/events.rs:198-209`) while a live steer folds into the front prompt (`crates/arco-agent-claude/src/session.rs:576-579`); ACP live steering increments `pending` in one turn (`crates/arco-agent-acp/src/session.rs:846-857`) while replay increments `replay_turn` per user message (`session.rs:1423-1426`); Devin starts a turn per `is_user_input` node (`crates/arco-agent-acp/src/devin_history.rs:157-169`). |
| D5-02 | The live ACP echo also merges blocks, so the claim that merging happens only during replay is wrong. | Treat the live echo as a stored form, render and extract live ACP user items through the handoff byte range, and add certification and V3 cases. | Confirmed: a live user chunk clears pending local content and the merged draft replaces the item (`crates/arco-agent-acp/src/session.rs:1381-1384, 1484`). |
| D5-03 | The first-bind fingerprint changes as items stream during a turn, so first bind can keep retrying and delay stop. | Fingerprint only rewrite-relevant state (generation, `history_since`, user-prompt count and last user-prompt key, option digest, mutation counter), and let an interrupt cancel and retry a first bind. | Reviewer only (items are appended per streamed item at `crates/arco-core/src/sessions.rs:1147-1161`). |
| D5-04 | Context-label keys follow occurrence indexes, so an excluded private item can lose its label after an extractor change or rebuild. | Key labels by stable native evidence keys where present, otherwise by kind, occurrence and evidence digest with the extractor version, and apply exclusions to the whole turn when evidence no longer matches. | Reviewer only |
| D5-05 | A model change during a turn bypasses the budget check for the new model. | Treat it as an admission event for the new model's budgets, or list it among the stated overruns. | Confirmed: Claude `set_model` has no idle check (`crates/arco-agent-claude/src/session.rs:627-629`). |
| D5-06 | Meter cursors restart at every epoch change, so the first Codex turn after a rollback is quarantined. | Key cursors by binding, stream and counter reset, or capture a trusted baseline at the epoch change. | Reviewer only |
| D5-07 | After a stop, a remote-only user can be blocked by another device's held entries, and no native notice reports the new holds. | Let a device that may stop also release or discard holds whose only reason is `stopped`, and publish the scoped notice. | Confirmed baseline: 1.0 interrupt clears the queue (`crates/arco-core/src/sessions.rs:1600-1612`). |
| D5-08 | How certification maps to installed runtime versions is undefined. | Accept a same-position digest match as verified without certification, require certification only to treat a mismatch as rewrite evidence, and accept key absence only from the same runtime and reader version. | Reviewer only |
| D5-09 | Contract clarifications: closed set of hold reasons, scope of the in-flight flag, stop racing a committed dispatch, a durable source revision, and the direction of the 32 MiB limit. | Fix each item as listed in the report. | (e) confirmed: `MAX_MESSAGE_BYTES` limits inbound frames (`crates/arco-core/src/server.rs:46, 187, 467`). |

### Simplifications the reviewer suggests for implementation

1. Accept digest matches without certification and keep certification only for interpreting mismatches.
2. Ship only global pins and exclusions in 1.1 instead of destination-scoped labels.
3. Optionally replace the external reset journal with a decision file written inside the store directory before the rename.
4. Optionally fold `provenance_grant` into `provenance_from` as an interned grant set.
5. Optionally acknowledge a stop after the in-memory barrier, since restart already turns queued work into holds.

### Design review outcome

Design review closes after five rounds with approval of Revision D4. The six-round limit was not reached. Implementation should start from Revision D4 and fold in D5-01 to D5-04 first, then the other minor findings. Code reviews C1 to C6 are counted separately and have not started.

### Process notes for D5

- Same commit conflict as D1: the files stay uncommitted.
- No builds, tests, agent launches or remote machine access happened in this round.
