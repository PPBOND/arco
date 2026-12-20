# Arco 1.1.0 independent implementation reviews

Original hashes refer to the private pre-redaction copies. The working documents omit internal identifiers.

The [five design reviews](design-review.md) concluded with approval of D4. They do not count toward the implementation rounds. The [implementation amendments](../../conversation-takeover.md#implementation-amendments-after-d5) address the D5 specification comments.

The task originally specified six implementation review rounds. On 2026-12-13, after C5, the user added a task note asking for six more code review rounds (twelve in total, C7–C12 after C6). See [C6](#c6) for how the workflow handles the extension.

| Counter | Value |
| --- | --- |
| Implementation reviews completed | 8 of 12 (extended by the user from 6) |
| Latest verdict | C8: CHANGES REQUIRED (0 blocking, 2 new major, 5 minor; C1-02, C1-08 and C1-11 are now in 1.1.0 scope by the user's decision) |
| Next round | C9 (context accuracy and permission isolation), after the implementation step addresses C8 and implements C1-02, C1-08 and C1-11 |
| Findings raised so far | 104: C1 18, C2 18, C3 19, C4 13, C5 10, C6 12, C7 7, C8 7 (3 blocking, 44 major, 57 minor) |
| C8 supplemental findings | [Codex supplement](c8-codex-supplement.md) adds 7 major and 4 minor findings to the original review. Combined inventory 115 (3 blocking, 51 major, 61 minor). Count remains 8/12. |
| User scope decision (after C7) | Implement all three: C1-02, C1-08 and C1-11 are 1.1.0 implementation and acceptance scope, not known limitations. See [C8](#c8). |
| Focus plan for C7–C12 | The coordinator repeats the six original focus areas in order: C7 contracts and compatibility, C8 state machine and recovery, C9 context accuracy and permissions, C10 metering, C11 performance, C12 integration and residual risk |

| Round | Model and requested effort | Independent session evidence | Findings and response | Verification |
| --- | --- | --- | --- | --- |
| C1 | `claude-opus-5-5` in 126 of 126 requests, effort `max` sent in 126 of 126. Applied effort not observable. | Kettu `[private session]`, Claude Code `[private session]`, read-only, fresh context. [Review report](c1-reviewer-report.md). | CHANGES REQUIRED: C1-01 to C1-18. [Implementation response and unresolved items](c1-response.md). | Static review only. Nothing compiled or ran. |
| C2 | `claude-opus-5-5` in 75 of 75 requests, effort `max` sent in 75 of 75. Applied effort not observable. | Kettu `[private session]`, Claude Code `[private session]`, read-only, fresh context. [Review report](c2-reviewer-report.md). | CHANGES REQUIRED: C2-01 to C2-18. C1 recheck: 5 resolved, 2 mostly, 10 partly, 1 not resolved (documented). [C2 implementation response](c2-response.md). | Static review only. Nothing compiled or ran. |
| C3 | `claude-opus-5-5` in 104 of 104 requests, effort `max` sent in 104 of 104. Applied effort not observable. | Kettu `[private session]`, Claude Code `[private session]`, read-only, fresh context. [Review report](c3-reviewer-report.md). | CHANGES REQUIRED: C3-01 to C3-19. C2 recheck: 10 resolved, 6 mostly, 2 partly. [C3 changes and regression evidence](c3-response.md). | Static review of the tree with diff fingerprint `82d2c131…`. The implementation session changed four tracked files after the reviewer's last tree check; those edits are outside C3. |
| C4 | `claude-opus-5-5` in 111 of 111 requests, effort `max` sent in 111 of 111. Applied effort not observable. | Kettu `[private session]`, Claude Code `[private session]`, read-only, fresh context. [Review report](c4-reviewer-report.md). | CHANGES REQUIRED: C4-01 to C4-13. C3 recheck: 17 resolved, 1 mostly, 1 partly. [C4 response and validation](c4-response.md). | Static review of the frozen tree `780ddb34…`, unchanged from start to end. The implementer's vm2 build and test record was read, not rerun. |
| C5 | `claude-opus-5-5` in 115 of 115 requests, effort `max` sent in 115 of 115. Applied effort not observable. | Kettu `[private session]`, Claude Code `[private session]`, read-only, fresh context. [Review report](c5-reviewer-report.md). | CHANGES REQUIRED: C5-01 to C5-10. C4 recheck: 9 resolved, 4 mostly. [C5 implementation response and validation](c5-response.md). | Static review of the frozen tree `b88060f6…`, unchanged from start to end. The implementer's vm2 logs were read, not rerun. |
| C6 | `claude-opus-5-5` in 112 of 112 requests, effort `max` sent in 112 of 112. Applied effort not observable. | Kettu `[private session]`, Claude Code `[private session]`, read-only, fresh context. [Review report](c6-reviewer-report.md). | CHANGES REQUIRED: C6-01 to C6-12. C5 recheck: 5 resolved, 5 mostly. [Implementation response](c6-response.md) ready for independent recheck. | Static review of the frozen tree `6a6a5b1d…`, unchanged from start to end. The implementer's vm2 logs were read, not rerun. |
| C7 | `claude-opus-5-5` in 127 of 127 requests, effort `max` sent in 127 of 127. Applied effort not observable. | Kettu `[private session]`, Claude Code `[private session]`, fresh context, read-only for the worktree (one temporary helper file outside the worktree, deleted at once). [Review report](c7-reviewer-report.md). | CHANGES REQUIRED: C7-01 to C7-07 (minor), plus carried majors C1-02, C1-08, C1-11. C6 recheck: 10 resolved, 1 mostly, 1 partly. [Implementation response](c7-response.md) submitted for independent recheck. | Static review of the frozen tree `77be9ed1…`, unchanged from start to end. The implementer's vm2 logs were read, not rerun. |
| C8 | `claude-opus-5-5` in 91 of 91 requests, effort `max` sent in 91 of 91. Applied effort not observable. | Kettu `[private session]`, Claude Code `[private session]`, read-only, fresh context, no files created. [Review report](c8-reviewer-report.md). | CHANGES REQUIRED: C8-01, C8-02 (major), C8-03 to C8-07 (minor), plus C1-02, C1-08, C1-11 now in scope. C7 recheck: 7 resolved; C6-11 residue and C6-04 resolved. [Implementation response](c8-response.md) awaiting independent recheck. | Static review of the frozen tree `bab6f0e6…`, unchanged from start to end. The implementer's vm2 logs were read, not rerun. |

Record the concrete model observed in requests, requested effort and any server-side uncertainty separately for every round. Keep the original reviewer output and link the corresponding fix, regression result and unresolved disagreement. The implementation session does not issue an independent verdict.

## C1

Focus: contracts, requirements and backward compatibility, over the whole change.

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-12 21:35:17 (first request) to 22:15:56 (final reply) |
| Reviewed tree | Base `d47a1dc2852aa2d6fee03e96546c2f3b40294087` plus uncommitted changes: 23 tracked files (+870/−48) and the untracked `crates/arco-core/src/conversation.rs` (1,234 lines) and `crates/arco-proto/src/conversation.rs` (60 lines). |
| Tree fingerprint | `git diff --binary \| sha256sum` = `dae3558cd7052abae4d38753e18aa946cd47ae21d4196de018a1da5340dc9412` before and after the review. The SHA-256 of every untracked file was also identical before and after. The reviewer reported the same `git status --short` at start and end. |
| Design | `docs/conversation-takeover.md`, Revision D4 plus implementation amendments, SHA256 `574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3`, 629 lines. Verified by the reviewer and the coordinator. |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | Fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Instructed to read only: no edits, builds, agents, subagents, network or remote access. No context shared with the design reviewers or the implementer. |
| Brief | The user's requirements, the C1 focus, paths, the base commit and the fact that nothing had been compiled. It contained no coordinator conclusions about the code. |
| Full report | [c1-reviewer-report.md](c1-reviewer-report.md), private identifiers removed from the reviewer's final message (35,542 characters, SHA256 `e56e60037a11a487ca5dfd50b17726f27dd6876110991ac3b537d28e192e238b`) |
| Verdict | **CHANGES REQUIRED**: 1 blocking, 12 major, 5 minor |
| Prior-round recheck | None. C1 is the first implementation review. |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 126 API requests in the reviewer's local transcript (21:35:17Z to 22:13:57Z) carry `"model":"claude-opus-5-5"`. All 356 model fields in that transcript, including those in API responses, are `claude-opus-5-5`. The final reply message `msg_011Chxbr338TkD9eoxo1QuWi` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 126 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. Responses do not echo an effort, so the effort the server applied cannot be observed. |

The coordinating session (Kettu `[private session]`, Claude Code `[private session]`) runs `claude-opus-5-5` at effort **xhigh** (`CLAUDE_EFFORT=xhigh`, `"effort":"xhigh"` in its requests). It wrote no C1 findings. It only rechecked the citations listed below.

### Findings

Severity and wording follow the reviewer; the [Review report](c1-reviewer-report.md) has the trigger, evidence, fix and verification gap for each. "Coordinator check" marks citations re-read in this worktree. "Reviewer only" findings were not independently re-verified.

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| C1-01 | blocking | arco-core cannot compile. rusqlite 0.43.0 implements `ToSql`/`FromSql` for `u64` and `usize` only with feature `fallible_uint`, which no workspace manifest enables. The new ledger binds and reads `u64`/`usize` throughout. | Convert explicitly with `i64::try_from`/`u64::try_from` as existing code does, or enable `fallible_uint` for arco-core. Then compile arco-core, the desktop and CPUI. | Confirmed: `rusqlite-0.43.0/src/types/to_sql.rs:275-279` and `from_sql.rs:140-146` gate the impls; the four rusqlite users (`arco-core`, `arco-agent-acp`, `arco-store-sqlite`, `arco-store-antigravity` manifests) never enable it; `conversation.rs:186, 802, 954, 1001` read `usize`/`u64`. |
| C1-02 | major | The wire contract differs from Appendix A/B: 7 ad hoc methods, phase values `accepted` and `acknowledged` outside the closed enum, untyped `usage`/`page` results, budget pauses and cancellation returned as `bad_request`. | Implement Appendix A/B (typed DTOs, closed `Phase` with a CHECK, `Op` and receipt returns, documented error mapping), or get a revised contract approved first. | Confirmed: `rpc.rs:398-444` registers seven `conversations.*` methods; `conversation_page` and `conversation_usage` return `serde_json::Value` (`conversation.rs:947-992`); `check_model` returns `bad_request` (`:143`). |
| C1-03 | major | No store versioning, health check or recovery. Once `conversations.sqlite3` exists, every native send of every thread opens SQLite and runs the schema batch before learning the thread is unbound, and any store error fails the send. | Appendix C initialization, health and reset; one owner connection; resolve membership in memory so unbound sends never touch SQLite. | Confirmed: `service.rs:167-172` sets `has_routes` from file existence; `sessions.rs:1459-1470` calls `admit_native` for every thread; `conversation.rs:334-346` opens a connection and runs `schema` per call; the membership check comes after the IMMEDIATE transaction starts (`:884-886`). |
| C1-04 | major | Exactly-once and outcome classification are missing: the auth retry can call `start`/`send` twice, a local write is recorded as accepted, definite pre-send failures are recorded as `unknown` and freeze the route, a failed bookkeeping write turns a delivered send into an error, and an uncertain steer stays queued. | Managed single-submit path without retries, per-adapter outcome classes, definite failures as rejected, return the native result when bookkeeping fails, hold uncertain steers. | Confirmed: `service.rs:1292-1311` calls `call()` again after `recover_auth`; `settle_native` maps every `Ok` to `accepted` (`conversation.rs:905-910`); the final ledger write marks any non-cancelled error `unknown` (`:705`). (e) reviewer only. |
| C1-05 | major | Reservation, stop and queue order do not work in practice: approval is compared before the wait, CPUI gives `conversations.submit` a 30 s deadline, a held queue blocks the wait forever, stop cancels the takeover, and the reservation is an in-memory lock. | Final review after the barrier; durable queued reservation or long deadline plus status; CPUI cancel calls `conversations.cancel`; park held entries per Appendix B rule 4. | Confirmed: approval check at `conversation.rs:516` precedes the wait at `:525-533`; `backend.rs:911` uses 30 s for every unlisted method; `has_work` includes a non-empty queue (`sessions.rs:2584-2589`); `interrupt` calls `cancel_takeover` first (`sessions.rs:1693`). |
| C1-06 | major | Token accounting is wrong. `observe` treats `usage.total` as a lifetime counter, but ACP overwrites it with the latest turn, decreases are ignored, the whole delta goes to the last `TurnEnd`, only the newest accepted operation is corrected, and `exposure` mixes estimates with measurements and never resets. | Per-adapter observations, cursors keyed by binding, stream and reset (amendment 6), per-operation settlement, separate estimate and measured columns, measured totals per conversation and model. | Confirmed: `acp/session.rs:1548` sets `total` to the turn's usage; `conversation.rs:816-821` keeps the high-water mark; `:830-836` corrects only the newest `accepted` row. Claude semantics are reviewer only. |
| C1-07 | major | A model budget blocks model changes on unbound threads, changing 1.0 `threads.setOption`. | Return early when the thread is not a member. | Confirmed: `set_option` calls `admit_model_change` whenever `has_routes` is set (`sessions.rs:1730-1733`); `route()` falls back to a default route for non-members, so `check_model(…, 1)` applies (`conversation.rs:850-871`). |
| C1-08 | major | Coverage advances over content never delivered: `through` is the last source ordinal even when items were omitted, edited handoffs record no coverage, ordinals are reused after rollback, and a third agent never receives the first agent's context. | Verified anchors with span coverage and holes, coverage for edited text, epochs on rollback, multi-hop provenance. | Confirmed: `conversation.rs:586-590` takes the last ordinal and requires `text == preview.text`; `:698-700` writes it. Rollback and multi-hop effects are reviewer inference. |
| C1-09 | major | The handoff is a recent excerpt, not the required structured summary: 96 items only, multi-block user messages dropped, tool evidence reduced to kind and status, a `sk-` substring filter that drops ordinary words, no goals, constraints, decisions or next step. | Ranked structural extraction per design, a real credential filter and an omission list in the preview. | Confirmed: `conversation.rs:352` reads 96 items; `:249-256`, `:230-242`, `:263-266` as described. |
| C1-10 | major | Takeover can widen permissions: a fresh destination starts with only the model option, resume checks only the model, and the preview carries no permissions. | Compare effective mode, sandbox and approval options; carry narrow settings; pause on wider or unknown access. | Confirmed: `conversation.rs:663-670` passes only `{option_id: model}`; `resume_target` checks only the model choice (`:715-725`). |
| C1-11 | major | No logical row. A fresh destination is published to all clients at once, so paired devices see it and its handoff and can answer its approvals; SECURITY.md says otherwise. | Candidate hiding and a logical row, or correct the documentation and record the gap. | Confirmed: `Core::start` calls `thread_changed`, `publish_projects` and `request_index` (`sessions.rs:593-595`). |
| C1-12 | major | Switching back is impossible forever if the bound member is deleted, cannot resume or is busy. | Offer a fresh binding with a visible gap and allow replacing a tombstoned member. | Confirmed: `UNIQUE(root,agent)` (`conversation.rs:41-43`) and `route()` always selects that member (`:97-103`). |
| C1-13 | major | Budget warnings and configuration are incomplete: warnings only in the preview, limits saved only on a successful takeover, smart tier fixed at 6k, no view, clear or reset of model exposure. | Policy surface, warn once per threshold, period reset, adjustable smart tier. | Confirmed: `completions.rs:685-689` fixes `Smart · 6k`; warning computed only in `prepare_route` (`conversation.rs:448-451`). |
| C1-14 | minor | Managed queue controls differ from the design: the desktop cannot manage paired entries, stopped holds can only be discarded, every send is refused until held entries are gone, busy text is generic. | Desktop manages all entries, resume for stopped holds, specific messages. | Reviewer only |
| C1-15 | minor | `docs/API.md` and `SECURITY.md` describe behavior that does not exist and omit result schemas. | Label as not implemented or implement. | Reviewer only |
| C1-16 | minor | CPUI gaps: stale preview after busy, failed catalogue blocks every `@` send, models listed before files, no undo, approval flag consumed early, account shown is a plan label. | Fix each as listed in the report. | Reviewer only |
| C1-17 | minor | A handoff before a `/command` body changes its meaning; a File block whose path is not typed in the text is rejected. | Disable transfer for slash commands per design; revisit the File rule. | Confirmed: the File check at `conversation.rs:606-619`. |
| C1-18 | minor | Hygiene: the two new `mod` lines end with CRLF despite `eol=lf`, a likely clippy `needless_range_loop` at `conversation.rs:818`, unformatted long statements. | Normalize line endings, move the declarations, run rustfmt and clippy. | Confirmed: one CR in each of `crates/arco-core/src/lib.rs` and `crates/arco-proto/src/lib.rs`, none in the base. Clippy is reviewer inference. |

The reviewer found no issues in: version metadata (1.1.0 across manifests, Tauri, web package and both lockfiles), `PROTOCOL_VERSION`, browser bindings, rewriting of 1.0 data, read-only foreign stores, and desktop-only enforcement of every `conversations.*` method in Core.

### Requirement coverage summary

The reviewer's table in section 3 of the report maps every requirement. It marks six gaps as leaving a requirement unmet rather than merely incomplete:

1. 1.14 reservation while a turn runs (C1-05)
2. 1.6 and 2.9 coverage after omissions or rollback (C1-08)
3. 2.4 structured handoff content (C1-09)
4. 3.1 and 3.3 per-turn and per-model attribution (C1-06)
5. 3.6 warnings (C1-13)
6. 2.10 privilege escalation (C1-10)

### Corrections to the implementation record

The reviewer lists claims in [implementation.md](implementation.md) that are wrong or overstated: dispatch exclusion is per route, not per thread; the ledger records local writes or queue custody, not native acceptance; the new tests cannot compile; the counter note understates the ACP and Claude errors; and the record does not say that Appendix A/B/C, store recovery, candidate hiding, permission comparison and the single-submit contract were replaced or left out, nor mention the 30 s CPUI deadline.

### What must change before C2

C1 alone does not end the review. The implementation step must:

1. Make arco-core, the desktop and CPUI compile (C1-01), then run the focused tests on the NAS per the remote-vm skill. Report compile and test evidence separately.
2. Fix or explicitly rebut each major finding C1-02 to C1-13 with code locations. Where the approved contract is narrowed (C1-02, C1-03, C1-11), state it as a deviation for the reviewer to judge instead of describing it as implemented.
3. Restore 1.0 behavior for unbound threads first (C1-03, C1-07). It is a compatibility regression.
4. Address the minor findings C1-14 to C1-18 or record why not.
5. Correct `implementation.md`, `docs/API.md` and `SECURITY.md` so they match the code.
6. Add regression cases for every fixed finding, per each finding's verification gap.

C2 will recheck every C1 finding and go deepest on the takeover state machine, concurrency and failure recovery.

### Process notes for C1

- The reviewer ran no builds, tests, clippy or rustfmt, as instructed. No build host was reachable in the implementation step either.
- The reviewer read its own transcript to confirm the model and effort fields. That was a read-only check beyond the brief.
- The coordinator extracted the report verbatim from the reviewer's transcript (`end_turn` message) and checked the tree fingerprint after the review.

## C2

Focus: the takeover state machine, concurrency and failure recovery, plus a recheck of every C1 finding over the whole change.

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-12 22:41:15 (first request) to 23:15:07 (final reply) |
| Reviewed tree | Base `d47a1dc2852aa2d6fee03e96546c2f3b40294087` plus uncommitted changes: 27 tracked files (+1500/−69), the untracked `crates/arco-core/src/conversation.rs` (2,338 lines, SHA256 `f063b3d8…df5c`) and `crates/arco-proto/src/conversation.rs` (223 lines, SHA256 `652d3d40…ce84`). The implementer's [C1 response](c1-response.md) (SHA256 `65077c39…702f`) was part of the input. |
| Tree fingerprint | `git diff --binary \| sha256sum` = `fcb744c51e22c976631153d14e80a52361b27fdeb3d10f9340954bfe20742701` before and after the review. The SHA-256 of every untracked file was identical before and after. The reviewer reported the same `git status --short` at start and end. |
| Design | `docs/conversation-takeover.md`, SHA256 `574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3`, 629 lines, unchanged since C1 |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | Fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Read-only, no subagents, network or remote access. No context shared with C1, the design reviewers or the implementer. |
| Brief | The user's requirements, the C2 focus, paths, the C1 report and response to recheck, and the fact that nothing had been compiled. No coordinator conclusions about the code. |
| Full report | [c2-reviewer-report.md](c2-reviewer-report.md), private identifiers removed from the reviewer's final message (43,908 characters, SHA256 `8e8c1c5dc2a2f2a44af9c4770118041ac6ce44e80d666aa18554b8aecec15fa5`) |
| Verdict | **CHANGES REQUIRED**: 1 blocking, 11 major, 6 minor |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 75 API requests in the reviewer's local transcript (22:41:15Z to 23:12:36Z) carry `"model":"claude-opus-5-5"`. All 229 model fields in that transcript are `claude-opus-5-5`. The final reply message `msg_011ChxgKTUmTjAGtB5HNaY5E` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 75 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |

The coordinating session is unchanged (`claude-opus-5-5` at effort xhigh). It wrote no C2 findings and only rechecked citations.

### Recheck of C1 findings

| Status | IDs |
| --- | --- |
| Resolved | C1-01 (library; the test target has a new error, C2-01), C1-07, C1-16 (account label caveat declared), C1-17, C1-18 |
| Mostly resolved | C1-10 (fresh destination permissions are not read back before the prompt), C1-15 (`API.md:57` and `:61` still describe 1.0 held-queue and stop behavior) |
| Partly resolved | C1-02, C1-03, C1-04, C1-05, C1-06, C1-08, C1-09, C1-12, C1-13, C1-14 |
| Not resolved, documented as a deviation | C1-11. The reviewer accepts that approvals stay with the owning native session, but requirement 1.1 (one stable timeline) remains only partly met. |

Deviation judgements by the reviewer: the subset wire API is acceptable as a shape, except where missing release decisions, receipt lookup and durable hold reasons break requirements 1.18 and 1.19. The different schema is acceptable. An ACP correlated error after the write that never reaches the ledger is **not acceptable** for requirement 1.18 (C1-04).

### Findings

Severity and wording follow the reviewer; the [Review report](c2-reviewer-report.md) has the trigger, evidence, fix and verification gap for each.

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| C2-01 | blocking | The arco-core test target does not compile: the test passes `ThreadSetOptionParams` by value to `admit_model_change`, which takes `&ThreadSetOptionParams`. This blocks every arco-core unit test, including the claimed C1 regression evidence. | Pass a reference. | Confirmed: signature at `conversation.rs:1475-1479`; value passed at `sessions.rs:4618-4626`. |
| C2-02 | major | A cross-tool reservation that waits for a running source turn fails the post-barrier digest check in the common case, because the digest covers the re-extracted handoff text; the CPUI then clears the approval and the gate is released. Requirement 1.14 is unmet for cross-tool switches. | Durable queued reservation with a deferred review state when the barrier releases, or approval bound to stable inputs plus a reviewed delta; queue later sends behind the switch. | Confirmed: digest includes `&text`, `available` and omissions (`conversation.rs:847-860`); `prepare_route` and the approval comparison run after the wait (`:950-984`). |
| C2-03 | major | Reservations are never released for side questions, turns without counters, acknowledged unknowns or orphaned queued rows; period reset keeps them, so limits pause permanently. | Settle or convert every terminal operation to measured or labelled provisional cost; reset baseline from total exposure; reconcile orphans at startup. | Confirmed: side questions are inserted `possible` without an `awaiting` row (`conversation.rs:1531-1540`); the test at `:2144` asserts the leftover reservation. |
| C2-04 | major | FIFO matching of the oldest `awaiting` row shifts per-turn and per-model attribution after a turn without usage or confirmation, or after a managed steer, and the shift persists. | Consume the row on any TurnEnd for its turn, bind to native turn IDs, treat steers as increments of the owning attempt. | Confirmed: oldest `awaiting` row with `first <= ordinal` (`conversation.rs:1418-1427`). Reachability of steer is reviewer evidence. |
| C2-05 | major | The takeover writes B to the state file before the SQLite member row. A crash or failed final write leaves B busy, the route frozen, and on restart the whole store is marked damaged until a destructive reset. | SQLite first, state file after commit; awaited post-write transaction; reconcile state-only members at startup instead of declaring damage. | Confirmed: `remember_member` at `conversation.rs:1152-1156` precedes the final ledger transaction; `Ledger::open` sets `damaged` when the state set is not a subset of SQLite members (`:54-82`). |
| C2-06 | major | An unknown outcome has no late-proof path, and "unlock without resending" sets `superseded` while leaving the route on A, so later plain sends go to the old model even if B ran the turn. | Record pending destination and evidence before dispatch; late proof moves unknown to confirmed; acknowledge requires an explicit route choice and a separate send-again with duplicate warning. | Confirmed: `acknowledge_unknown` only sets `superseded` and bumps the revision (`conversation.rs:1608-1624`). |
| C2-07 | major | Held managed queues that were not stopped (session closed, failed drain, send error, unknown or rejected steer) cannot be resumed, and every new send is refused, regressing the 1.0 rule that the next send releases a hold. | Hold reasons as a set; resume for failed and recovery holds after re-admission; align the Σ button and `API.md:57`. | Confirmed: `resume_stopped` rejects anything but a stop hold or a paused takeover (`sessions.rs:1840-1857`). |
| C2-08 | major | Deleting the active member, or losing it, locks every other member: sends, model changes, side questions and takeovers are refused, and reset is offered only for a damaged store. | Allow explicit retarget from any remaining member when the active one is tombstoned, or unbind with confirmation. | Confirmed: only the active member may take over (`conversation.rs:790-792`). |
| C2-09 | major | After an ambiguous send to a resumed destination, `resume_target` restores the old model while the prompt may be running; a restore error replaces the original `delivery_unknown` and can record the takeover as rejected, inviting a duplicate send. | Never restore on `delivery_unknown`; restore only on proven non-delivery; never let a restore error replace the outcome. | Confirmed: `if let Err(e) = sent { if changed { apply_option(old).await? } return Err(e) }` (`conversation.rs:1277-1284`). |
| C2-10 | major | Every ledger call uses a non-blocking `try_acquire_owned` on 16 permits, so post-write settlement, confirmation and drain transitions are dropped under contention and nothing reconciles them. | Await permits for post-write work, reserve settlement capacity, persist pending settlements for background reconciliation. | Confirmed: `try_acquire_owned().map_err(\|_\| busy())` (`conversation.rs:719-724`). Probability is unmeasured. |
| C2-11 | major | No startup reconciliation: `dispatching` stays frozen, `queued` rows keep reservations while their content is lost, and a waiting takeover disappears. Requirement 1.19 is unmet. | Startup pass before managed writes; persist queued payload or draft link; persist the reservation as a queued operation. | Confirmed: `Ledger::open` only loads membership (`conversation.rs:54-82`); queue state is in memory (`sessions.rs:124-134`, reviewer citation). |
| C2-12 | major | "Resume paused takeover" also releases A's stopped queue and drains it to A before the switch, contradicting design rule 4. | Separate takeover resume from held-message resume; park A's entries as returned holds behind B. | Confirmed: the reservation CAS and `queue_stopped` release are in one function followed by `send_queued()` (`sessions.rs:1840-1857`). |
| C2-13 | minor | The in-memory `managed` flag survives a ledger reset, so formerly managed threads keep managed behavior until evicted. | Derive it at use or clear it in `recover_ledger`. | Reviewer only |
| C2-14 | minor | Phase and receipt meanings differ from the closed enum; retries of rejected or cancelled takeovers return `delivery_unknown`; idle status reported as `unknown`. | Return stored disposition, a distinct conflict error and an idle status; persist holds with reasons. | Reviewer only |
| C2-15 | minor | `acknowledgeUnknown` can supersede an in-flight drain or steer because it does not take `operations`. | Take `operations`; only `unknown` is unlockable. | Reviewer only |
| C2-16 | minor | After the CPUI deadline the Core takeover keeps waiting with no cancel control. | Core-side deadline; cancel available whenever a reservation exists. | Reviewer only |
| C2-17 | minor | Heavy prefix hashing inside the global ledger lock; `operation` never compacted; whole-conversation scans per send. | Index anchors, compact terminal rows, add `(root, phase)` index. | Reviewer only |
| C2-18 | minor | `API.md:57` and `:61` wrong for managed threads; dead `allocation` table; 98 lines over 100 characters; WAL, marker and store ID absent. | Fix docs and hygiene. | Reviewer only |

Areas the reviewer examined with no findings: lock order (no cycle; all `route_gate` acquisitions are `try_*`), concurrent takeovers, pending approvals (stay with the owning native session), receipt uniqueness and `recoverOnly`, ACP single-submission scoping, CPUI preview and submit TOCTOU, first-bind and `setBudget` write order, version metadata and `PROTOCOL_VERSION`. The report also contains the reconstructed phase diagram with its missing and unsafe transitions (section 5).

### Corrections to the C1 response

The reviewer lists overstated claims in [c1-response.md](c1-response.md): the cited corrupt-file and single-auth test cannot compile (C2-01); settlement failures are logged but never reconciled, and the restore after `delivery_unknown` and the missing late-proof path are not mentioned (C2-06, C2-09, C2-10, C2-11); the post-barrier comparison fails for cross-tool takeovers (C2-02) and resume releases A's queue (C2-12); side reservations are excluded from matching but never settled, and the `allocation` table is never read (C2-03); only stop holds can be resumed (C2-07); the state-file fallback is written before SQLite (C2-05); and replacing a deleted binding leaves the inverse case stranded (C2-08).

### What must change before C3

1. Fix C2-01 and compile arco-core including its test target, the desktop and CPUI on the NAS per the remote-vm skill. Run the focused tests and report compile and test evidence separately.
2. Fix the stuck and duplicate-risk paths first: C2-09 (no restore on unknown), C2-06 (late proof and explicit route choice), C2-05 (SQLite before the state file, no global damage on mismatch), C2-11 (startup reconciliation), C2-07 and C2-08 (exits for held queues and lost active members), C2-10 (no dropped post-write bookkeeping).
3. Fix C2-02 and C2-12 so a reservation across a running turn completes once and A's stopped entries never go to A without a separate decision.
4. Fix accounting leaks and drift: C2-03 and C2-04.
5. Close the remaining parts of the partly resolved C1 findings, in particular the ACP post-write error path under C1-04, or record a justified deviation.
6. Address C2-13 to C2-18 or record why not, and correct the response and documentation claims listed above. Add regression cases per each finding's verification gap.

C3 will recheck every open C1 and C2 finding and go deepest on context accuracy and permission isolation.

### Process notes for C2

- The reviewer ran no builds, tests, clippy or rustfmt, as instructed. It read the local cargo registry and its own transcript, both read-only.
- The implementation step again could not reach any NAS host, so the C1 fixes are uncompiled. C2 therefore still includes static compile checks.
- The coordinator extracted the report verbatim from the reviewer's transcript and checked the tree fingerprint after the review.

## C3

Focus: context accuracy and permission isolation, plus a recheck of every C2 finding and every open C1 finding over the whole change.

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-12 23:38:22 (first request) to 2026-12-13 00:18:07 (final reply) |
| Reviewed tree | Base `d47a1dc2852aa2d6fee03e96546c2f3b40294087` plus uncommitted changes: 27 tracked files (+1839/−76), the untracked `crates/arco-core/src/conversation.rs` (3,831 lines, SHA256 `d66956e2…2e20`) and `crates/arco-proto/src/conversation.rs` (234 lines, SHA256 `67522259…19e2`). Inputs also included the [C2 response](c2-response.md) and the C1 corrections. |
| Tree fingerprint | `git diff --binary \| sha256sum` = `82d2c131f6cae08d9681425ebf72a03295114007b5e4e0945afb10c2c843ded6` at the coordinator's check (23:37Z) and at the reviewer's start (23:39Z) and end (00:12Z) checks. |
| Concurrent change | The implementation session (Kettu `[private session]`, Codex) was still running after its step reported. It modified four tracked files between 00:12:18 and 00:16:15 UTC, after the reviewer's final tree check: `apps/windows-cpui/src/application.rs`, `apps/windows-cpui/src/completions.rs`, `crates/arco-agent-api/src/process/descendants.rs` (newly modified: forced termination order) and `crates/arco-agent-claude/src/session.rs` (broken-pipe error mapping, `prompt_blocks` visibility). The tracked diff became 28 files (+1964/−81), fingerprint `0fc0df6a5345188fcf97e938c5c7b77fb06720107d2cfedf911fa41364971ffc`. The reviewer used only read commands (its 94 Bash commands were checked), so these edits did not come from the review. They are not covered by C3 and must be reviewed in C4. Untracked files were unchanged. |
| Design | `docs/conversation-takeover.md`, SHA256 `574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3`, 629 lines, unchanged |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | Fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Read-only, no subagents, network or remote access. No context shared with C1, C2, the design reviewers or the implementer. |
| Brief | The user's requirements, the C3 focus, paths, the earlier reports and responses to recheck, and the fact that nothing had been compiled. No coordinator conclusions about the code. |
| Full report | [c3-reviewer-report.md](c3-reviewer-report.md), private identifiers removed from the reviewer's final message (43,324 characters, SHA256 `f1fa804a9ef7d0ea5b6e9610aec6b80c2b6145940b2cb7637e38d2d02667d9af`) |
| Verdict | **CHANGES REQUIRED**: 1 blocking, 6 major, 12 minor |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 104 API requests in the reviewer's local transcript (23:38:22Z to 00:15:52Z) carry `"model":"claude-opus-5-5"`. All 304 model fields in that transcript are `claude-opus-5-5`. The final reply message `msg_011Chxm9GfCPEMnRQELasLYi` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 104 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |

The coordinating session is unchanged (`claude-opus-5-5` at effort xhigh). It wrote no C3 findings and only rechecked citations.

### Recheck of earlier findings

| Status | C2 IDs | Open C1 IDs |
| --- | --- | --- |
| Resolved | C2-01 (static), C2-05, C2-07 (desktop), C2-08 (static), C2-09, C2-10, C2-12, C2-13, C2-15, C2-16 | — |
| Mostly resolved | C2-03, C2-04, C2-06, C2-11, C2-17, C2-18 | C1-03, C1-05, C1-12, C1-14, C1-15 |
| Partly resolved | C2-02 (CPUI part regressed into C3-01), C2-14 | C1-02, C1-04 (part c: launch and sign-in failures before the prompt still become `unknown`), C1-06, C1-08 (multi-hop A→B→C still loses A's context), C1-09, C1-10 (fresh destination defaults never shown or checked), C1-13 |
| Not resolved, documented | — | C1-11 |

C1-01, C1-07, C1-16, C1-17 and C1-18 did not regress. Of the eight declared deviations in [c2-response.md](c2-response.md), the reviewer accepts items 5 and 7 and item 8 as minor, accepts item 2 for safety but not without disclosure (C3-14), accepts item 3 only with an explicit hold on later rejection, which is missing (C3-09), and finds items 1, 4 and 6 partly unacceptable (C3-08, C3-09, C3-18).

### Findings

Severity and wording follow the reviewer; the [Review report](c3-reviewer-report.md) has the trigger, evidence, fix and verification gap for each. Core files were unchanged after the review, so their citations were rechecked in the current tree.

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| C3-01 | blocking | The Windows CPUI crate did not compile in the reviewed tree: the C2-02 "fresh review" code sat in the `Pending::EditQueue` arm using unbound `method` and `params`, and would never run for submits, which are `Pending::Sent`. `arco-desktop` depends on the crate. | Move it into the `Pending::Sent` arm or remove it; build the CPUI. | Reviewer only for the reviewed snapshot, which was overwritten before the check. In the current tree the code sits in the `Pending::Sent` arm (`application.rs:2386-2410`) after the concurrent edit. That change is unreviewed and uncompiled. |
| C3-02 | major | The handoff drops command text, exit codes, error notices and approval outcomes: tool lines use only kind, status, `tool.name`, file names and `output.exitCode`, which Codex, Claude and ACP do not populate that way. | Render the command and terminal exit code, success only on exit 0, bounded filtered failure excerpts and approval outcomes. | Confirmed: `conversation.rs:624-659` builds the line from those fields only. Adapter field placement is reviewer evidence. |
| C3-03 | major | Extraction limits are applied oldest-first, so a dense window refuses the newest user messages and failures before ranking. | Walk newest-first or rank lightweight references before applying limits; keep only the latest plan. | Confirmed: items iterate in order and `push` refuses once 256 KiB or 256 candidates are reached (`conversation.rs:564-576`). |
| C3-04 | major | Ranking puts ordinary user messages (rank 3) below tool lines and plans, and labels "decisions" by keywords, which the design forbids. | All user quotations first, newest first; label decisions only from explicit pins or confirmations. | Confirmed: keyword list and `if first \|\| decision { 0 } else { 3 }` (`conversation.rs:593-606`). |
| C3-05 | major | Untrusted text is rendered as `[kind]\ntext` with no quoting or source header, so assistant or repository text can forge a `[User constraints and decisions]` section for a destination that may have wider permissions. | Quote non-user text, random delimiters or JSON, escape header-like lines, add a source header, keep the structure through edits. | Confirmed: `render_section` is `format!("[{}]\n{}\n\n", …)` (`conversation.rs:710-712`). |
| C3-06 | major | Coverage keys hash `item.id`, and ACP item IDs include a per-process instance counter, so delivered content is offered again after a restart or reload. | Key coverage on reader-stable evidence (amendment 4). | Confirmed: `anchor` digests `item.id` and `turn_id` (`conversation.rs:543-551`); ACP IDs are `acp:{instance}:{kind}:{counter}` (`acp/session.rs:1350`). |
| C3-07 | minor | Coverage is recorded only when the destination's turn ends normally. | Record on proof of acceptance. | Reviewer only |
| C3-08 | minor | Imported handoff blocks from `unknown`/`superseded` operations or forks are re-exported labelled as user text. | Strip any prefix matching any handoff sent to the thread; carry parent prefixes to forks. | Reviewer only |
| C3-09 | major | A late ACP rejection marks the operation rejected but leaves the route on the destination and discards the approved handoff; nothing notifies the desktop. | On proven rejection, hold with an explicit A-or-B choice, keep the handoff with the body, notify. | Confirmed: `apply_reply(Rejected)` updates phase, `awaiting`, `custody` and `pending_anchor` only (`conversation.rs:1703-1720`). |
| C3-10 | minor | A new destination is titled with the handoff's first line. | Title from the body. | Reviewer only |
| C3-11 | minor (major if Codex totals ever decrease) | After a counter decrease, measurement never resumes because the reset branch returns before rebasing. | Rebase when the same pass attributed the turn end. | Reviewer only |
| C3-12 | minor | Startup overwrites every hold reason with `recovery`, promotes `possible` to `confirmed` without proof, and keeps unreachable stored bodies forever. | Reason sets, release only the reserve, compact or expose bodies. | Reviewer only |
| C3-13 | minor | The sensitive-text filter misses common secret forms, drops whole sections on words like "bearer", and does not refilter the edited handoff. | Redact in place, broaden patterns, refilter edits. | Reviewer only |
| C3-14 | minor | The review panel does not disclose that paired devices and logs see the handoff, and timelines render it as a user row (D5-02 rendering half missing). | Add disclosures; label the handoff block. | Reviewer only (CPUI file changed after the review) |
| C3-15 | minor | A dropped preview leaves its `waiting` row and blocks later takeovers until restart; an empty receipt is written into a UNIQUE column. | Drop guard or spawned preview; require or generate the key. | Confirmed: the `waiting` insert maps conflicts to "Recover the earlier reservation first" (`conversation.rs:1098-1109`). |
| C3-16 | minor | Evidence documents contain internal host names, ports, a private skill hash and local session UUIDs. | Redact before any commit (AGENTS.md forbids committing private evidence). | Confirmed by inspection. This record also contains session IDs as identity evidence; it stays uncommitted per the task. |
| C3-17 | minor | A race can re-insert a consumed turn-match row so a later `observe` violates the `attribution` primary key on every ledger write for that thread. | Skip re-insert when attributed; `INSERT OR IGNORE`. | Reviewer only |
| C3-18 | minor | A late successful ACP reply can downgrade `settled` to `unknown`, and `Received` confirms `unknown` without route reconciliation. | Never downgrade `settled`; reconcile the route on `Received`. | Reviewer only |
| C3-19 | minor | Recovering a held message joins text blocks with `\n` and moves attachments to the end. | Restore the original blocks in order. | Reviewer only |

Areas the reviewer examined with no findings: desktop-only enforcement on all 16 `conversations.*` methods, paired-device queue ownership, unbound-thread 1.0 behavior, read-only foreign stores, workspace and worktree boundaries, handoff transport as a separate first block with the body unchanged, slash-command guard, approval digest recomputed after the wait, no prompt or handoff content in new logs, 1.0 state-file compatibility, UTF-8 boundaries, and accidental `@` triggers. The report also describes the implemented handoff pipeline and where it diverges (section 5).

### Corrections to the implementation responses

The reviewer lists overstated claims (section 6 of the report): the CPUI fresh-review path did not compile (C3-01); matching is by position, not native turn key, and confirmation still matches oldest-first (C2-04); startup also rewrites hold reasons and promotes `possible` (C2-11, C3-12); stored bodies are not cleaned up (C2-17); a 3×-context estimate kept as the charge is not a release (C2-03); the ACP paragraph omits C3-09 and C3-18; the static inspection missed C3-01; and C1-10, C1-09 and C1-08 claims are narrower than stated.

### What must change before C4

1. Stop editing the tree once the implementation step reports, so the next review covers a fixed tree. Record its diff fingerprint in the response.
2. Fix C3-01 for real and compile the CPUI, desktop and arco-core including tests on the NAS per the remote-vm skill. If the session compiled anything on Windows during C3, report where and what, since the task requires NAS builds. Report compile and test evidence separately.
3. Fix the handoff accuracy findings C3-02 to C3-05 and the multi-hop gap of C1-08, so goals, constraints, failures and test status survive in every tier and untrusted text cannot pose as user requirements.
4. Fix C3-06 and C3-09 (stable coverage keys; explicit hold and handoff retention on late rejection), and C1-10 (show and check fresh destination permissions before writing the prompt).
5. Address C3-07, C3-08 and C3-10 to C3-19, the mostly or partly resolved C1 and C2 items, or record why not. Correct the overstated response claims. Add regression cases per each finding's verification gap.
6. Explain the out-of-scope adapter changes made during C3 (forced termination order in `descendants.rs`, Claude broken-pipe mapping) against the 1.0 behavior they change. C4 will review them.

C4 will recheck every open finding and go deepest on token reservation, caching and metering consistency.

### Process notes for C3

- The concurrent edit by the implementation session is a workflow ordering problem, not a reviewer defect. C3 still counts as a complete independent review of the tree handed to this step.
- C3-16 concerns these evidence files. The task forbids commits, so nothing is published. Any later commit must redact host names, ports and private identifiers first.
- The coordinator extracted the report verbatim from the reviewer's transcript and checked the tree fingerprint and the reviewer's commands after the review.

## C4

Focus: token reservation, caching and metering consistency, plus a recheck of every C3 finding and every open C1 and C2 finding over the whole frozen tree, including the files changed after the C3 snapshot.

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-13 00:58:45 (first request) to 01:37:14 (final reply) |
| Reviewed tree | Base `d47a1dc2852aa2d6fee03e96546c2f3b40294087` plus uncommitted changes: 31 tracked files (+2277/−91), the untracked `crates/arco-core/src/conversation.rs` (4,395 lines, SHA256 `a70cb8a3…c27d`) and `crates/arco-proto/src/conversation.rs` (258 lines, SHA256 `f1fba26c…d86f`). Inputs also included the [C3 response](c3-response.md) and [vm2 verification record](vm2-verification.md). |
| Tree fingerprint | `git diff --binary \| sha256sum` = `780ddb3417018f38270ed943115914b00bd619416f3ba040e581e6cf053a7a39`, as frozen by the implementation step. Identical at the coordinator's checks before the launch, every ten minutes during the review and after it, and at the reviewer's start and end checks. Untracked file hashes were also unchanged. The implementation session was idle for the whole review. |
| Design | `docs/conversation-takeover.md`, SHA256 `574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3`, 629 lines, unchanged |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | Fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Read-only, no builds, tests, subagents, network or remote access. No context shared with C1–C3, the design reviewers or the implementer. Asked not to put transcript paths or session IDs in its report. |
| Brief | The user's requirements, the C4 focus, paths, the frozen fingerprints, the earlier reports and responses to recheck, the post-C3 file list, and the fact that the vm2 test results are the implementer's record. No coordinator conclusions about the code. |
| Full report | [c4-reviewer-report.md](c4-reviewer-report.md), the reviewer's final message unchanged (35,473 characters, SHA256 `d1e275294e1fcdd586f885a6f6809e3d0a42c198ea1444c2dff20740fc0a61fb`). It contains no private identifiers, so no redaction was needed. |
| Verdict | **CHANGES REQUIRED**: 0 blocking, 5 major, 8 minor |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 111 API requests in the reviewer's local transcript (00:58:45Z to 01:35:21Z) carry `"model":"claude-opus-5-5"`. All 315 model fields in that transcript are `claude-opus-5-5`. The final reply message `msg_011ChxsCqZPvvsGh3qPifgJ4` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 111 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |

The coordinating session is unchanged (`claude-opus-5-5` at effort xhigh). It wrote no C4 findings and only rechecked citations.

### Evidence handling after C3-16

The implementation step redacted local transcript paths and session IDs from the C1–C3 reports and from this record in response to C3-16. The coordinator regenerated the original C1–C3 reports from the local transcripts; their SHA-256 values match the originals recorded above (`e56e6003…`, `8e8c1c5d…`, `f1fa804a…`). The originals and a private session index are kept outside version control in the git-ignored [.orchestra/review-evidence](../../../.orchestra/review-evidence/) directory, so the identity evidence remains checkable on this machine. In each published report only the identifier line differs.

### Recheck of earlier findings

| Status | C3 IDs | Open C2 IDs | Open C1 IDs |
| --- | --- | --- | --- |
| Resolved | C3-01 (static), C3-02, C3-03, C3-04, C3-05, C3-07 (side effect C4-01), C3-08, C3-10, C3-11, C3-12, C3-13 (heuristic), C3-14, C3-15, C3-16, C3-17, C3-18, C3-19 | C2-11, C2-18 | — |
| Mostly resolved | C3-09 | C2-02, C2-06 (no "send again" decision), C2-17 | C1-03, C1-05, C1-09, C1-10 (plan or read-only source not carried over), C1-12, C1-14, C1-15 |
| Partly resolved | C3-06 (keys still include the native ordinal) | C2-03 (regressed for Codex, see C4-01), C2-04 (matching still by item position), C2-14 | C1-02, C1-04 (part c unchanged), C1-06, C1-08 (bounded, partial multi-hop), C1-13 (no model-budget view, reset or warning) |
| Not resolved, documented | — | — | C1-11 |

The reviewer accepts remaining differences 1, 2, 4, 5 and 6 from [c3-response.md](c3-response.md), accepts 3 only with a visible warning, and rejects 7 (matching by dispatch ordinal, see C4-04 and C2-04) and 9 (unmeasured costs kept permanently with K = 3, see C4-01). On difference 8 it notes that Claude cache creation is already included in input, missing strict enforcement needs a UI statement (C4-07), and the undeclared gap is Claude subagent usage (C4-02). It found no 1.0 regression in the Unix kill order change or the Claude broken-pipe change, but a separate 1.0 behavior change in Claude confirmations for unbound threads (C4-09).

### Findings

Severity and wording follow the reviewer; the [report](c4-reviewer-report.md) has the trigger, evidence, fix and verification gap for each. The tree did not change, so all citations were rechecked in place.

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| C4-01 | major | Reserves are not released for finished turns that a provider reply confirmed first (ACP occupancy-only turns, Codex zero-token or quarantined turns), and a budget-period reset cannot clear them. Example from the report: ten ACP turns at 50k occupancy leave about 1.5M provisional and still pause a 1M limit after reset. | Release `reserved` whenever a turn end is attributed in `possible` or `confirmed`; settle an unchanged Codex total as measured zero; compute the reset baseline from terminal or attributed state; add an explicit way to close a provisional charge. | Confirmed: `Received` moves `possible` to `confirmed` and keeps `reserved` unless the phase was `unknown` (`conversation.rs:1968-1975`); `native_confirmation` releases only `WHERE phase='possible'` (`:3044-3048`); the reset baseline requires `reserved=0` (`:3220-3229`). The ACP and Codex event order is reviewer evidence. |
| C4-02 | major | Claude turns are settled from `result.usage`, which covers only the main loop, and recorded as fully measured; subagent and auxiliary usage in `modelUsage` never reaches conversation or model budgets. | Derive per-turn, per-model amounts from `modelUsage` deltas within one process, or mark the turn partial when `modelUsage` grows by more than `result.usage`. | Confirmed: turn usage is `row["usage"]` and `modelUsage` feeds only the session total (`claude/session.rs:1223-1226`); `docs/agents/claude-notes.md:50` states the scope difference. |
| C4-03 | major | Live Claude reservations use the previous turn's summed input as context size (`context_used` absent), so a multi-request turn inflates the next reservation about 20-fold and causes spurious pauses; inflated estimates can become permanent charges. | Track the last main-loop request's usage as `context_used` in the live adapter, as the history reader does. | Confirmed: `occupancy` falls back to `last_turn.input` and `reserve` multiplies by 3 (`conversation.rs:419-433`). The live adapter's missing `context_used` is reviewer evidence. |
| C4-04 | major | ACP attribution keys repeat across Arco restarts because the live instance counter restarts at 1 per process; a new operation can be matched to an old attribution, leaking its reservation and overwriting the old meter row. | Scope keys by runtime generation or a per-session nonce; treat a collision with a terminal operation as such when a newer pending operation exists. | Confirmed: `NEXT_LIVE_INSTANCE` starts at 1 and each live session takes the next value (`acp/session.rs:32`, `:211-215`). Collision frequency depends on the agent's resume behavior and is unverified. |
| C4-05 | major | Side questions are reserved with K = 3 and, having no usage, keep that estimate permanently (about 450k at 150k occupancy); the design's V7 case requires K = 1. | Use K = 1 for side questions, label the estimate, optionally reconcile from `modelUsage`. | Confirmed: `admit_native` (with `side: bool`) uses the same `reserve()` (`conversation.rs:2429-2439`); `settle_side` keeps the estimate on success (`:2615-2624`). |
| C4-06 | minor | Budget periods: open rows charge later cost to the new period, the baseline can hide new usage when an old estimate drops, and Σ mixes period and lifetime figures. | Record the period on each operation and keep per-period totals. | Reviewer only |
| C4-07 | minor | The UI and docs never say the limit is not a hard cap; model exposure, limits and warnings are invisible; meter sources and partial turns are not shown. | State "pause limit, not a hard cap"; add model-scope view and source counts. | Reviewer only |
| C4-08 | minor | Usage that matches no operation is dropped, and Codex usage made outside Arco is charged to the next managed turn. | Unallocated per-conversation bucket and visible gap. | Reviewer only |
| C4-09 | minor | The broader Claude `TurnConfirmed` changes 1.0 behavior for unbound threads (completion notifications after error results with output); only the broken-pipe change was disclosed. | Limit to managed sessions or document. | Reviewer only |
| C4-10 | minor | Model budgets are keyed by agent and option value, so aliases and concrete IDs are separate buckets and a limit can be bypassed through an alias. | Key by concrete model ID; hold when unresolved. | Reviewer only |
| C4-11 | minor | Estimates under-reserve: no 25% margin, unknown occupancy treated as 0 without a flag, queued messages not re-estimated, handoff not limited by remaining budget ÷ K. | Follow design lines 172–197. | Reviewer only |
| C4-12 | minor | The preview does not show the accounts of earlier members it includes. | List every source account; confirm cross-account transfer per source. | Reviewer only |
| C4-13 | minor | Evidence inconsistencies: `vm2-verification.md` reports an earlier tree (517/653, different desktop hash) without being marked superseded; the CPUI consent test sends a handoff text Core would reject. | Mark the earlier record superseded; use a valid envelope in the test. | Reviewer only |

Areas the reviewer examined with no findings: exposure totals always equal the sum of operation contributions (triggers and rollups), racing admissions (single IMMEDIATE transaction), Codex cumulative handling (duplicates, stale samples, quarantine, synthetic fill, `last` never charged), absent versus zero, repeated proofs, arithmetic, the Unix kill order, the Claude broken-pipe change, Codex `Received` scope, the handoff envelope and desktop-only enforcement. Section 5 of the report describes the implemented metering and budget model and where it diverges.

### Corrections to the implementation responses

The reviewer lists overstated claims (section 6 of the report): "retain an estimate and release reserve" is false for reply-confirmed turns (C4-01); the Codex `Received` change behind C3-07 broke reserve release for zero-token turns; the ordinal-matching caveat is understated because ACP turn identities repeat (C4-04); the real Claude gap is subagent scope, not cache creation (C4-02); the C3-06 test keeps the ordinal fixed; two tests encode the permanent provisional charge; the model-admission concurrency test bypasses the production path; no test covers "Received, then turn-end confirmation"; and `API.md:139` and `:149` need correction.

### What must change before C5

1. Fix C4-01 to C4-05 so every finished turn releases its reserve, Claude and side-question costs are counted and estimated correctly, and ACP attribution keys are unique across restarts. Add Core cases for "Received, then confirmation" with occupancy-only ACP and unchanged Codex totals, reset after settlement, a Claude `modelUsage` delta with a subagent model, a summed live Claude `last_turn`, an ACP key collision, and side questions with K = 1.
2. Close the remaining parts of C2-03 and C2-04 (no permanent unmeasured charge without a visible close action; matching by native identity where available), C1-04 part c, C1-08 and C1-13 (model-budget view, reset and warning), or record justified deviations.
3. Address C4-06 to C4-13, including the "not a hard cap" statement, model-budget visibility, unallocated usage, the unbound Claude confirmation change and the evidence inconsistencies.
4. Keep the tree frozen after reporting and record its fingerprint. Rebuild and rerun the focused tests. The NAS requirement is unchanged: vm2 results are supplementary, and NAS performance comparisons are still outstanding.

C5 will recheck every open finding and go deepest on performance, memory, long histories and interaction latency.

### Process notes for C4

- The implementation step froze the tree before C4, and the fingerprint stayed constant throughout, which fixes the C3 ordering problem.
- The reviewer read the implementer's vm2 build and test record but could not rerun it. Compilation and test results therefore remain the implementer's evidence. The C4 findings are static.
- The coordinator extracted the report verbatim from the reviewer's transcript, confirmed it contains no private identifiers, and checked the tree fingerprint and untracked hashes after the review.

## C5

Focus: performance, memory, long histories and interaction latency, plus a recheck of every C4 finding and every open earlier finding over the whole frozen tree, including the model menu, `@` and `/` pickers and usage panel the user requested after C4.

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-13 02:33:44 (first request) to 03:11:10 (final reply) |
| Reviewed tree | Base `d47a1dc2852aa2d6fee03e96546c2f3b40294087` plus uncommitted changes: 34 tracked files (+4152/−239), the untracked `crates/arco-core/src/conversation.rs` (4,949 lines, SHA256 `e35f853e…9052`) and `crates/arco-proto/src/conversation.rs` (280 lines, SHA256 `633a0119…815b`). Inputs also included the [C4 response](c4-response.md), [vm2 verification record](vm2-verification.md) and the implementer's git-ignored vm2 logs. |
| Tree fingerprint | `git diff --binary \| sha256sum` = `b88060f6e2a4e750cb8f9869838d25f4a60a4bf754990e90e1b8bf461851bae8`, as frozen in the C4 response. Identical at the coordinator's checks before the launch, every ten minutes during the review and after it, and at the reviewer's start and end checks. Untracked file hashes were also unchanged. The implementation session was idle during the review. |
| Changes outside the C4 findings | After C4 the user asked the implementation session for a Kettu-like model switch in existing conversations. That round also added grouped `@` models, files and skills, `/` provider command and skill lookup, a redesigned usage panel and an unsigned NSIS installer built on vm2. The reviewer was told to review these explicitly. |
| User questions | The user also asked whether (a) the model can be switched at any point without losing context and (b) different models can answer the same question for comparison. The reviewer answered both from the code (summarized below). It was told not to count (b) as a defect unless it follows from the original requirements. |
| Design | `docs/conversation-takeover.md`, SHA256 `574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3`, 629 lines, unchanged |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | Fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Read-only, no builds, tests, binaries, subagents, network or remote access. No context shared with C1–C4, the design reviewers or the implementer. Asked not to put transcript paths or session IDs in its report. |
| Brief | The user's requirements and later questions, the C5 focus, paths, the frozen fingerprints, the earlier reports and responses to recheck, the post-C4 feature list, and the fact that vm2 results and timings are the implementer's record. No coordinator conclusions about the code. |
| Full report | [c5-reviewer-report.md](c5-reviewer-report.md), the reviewer's final message unchanged (39,098 characters, SHA256 `68ed25052e5843136a7f6731148ad28fd67df2646e1fc28092da2588f9054ec3`). It contains no private identifiers. |
| Verdict | **CHANGES REQUIRED**: 0 blocking, 5 major, 5 minor |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 115 API requests in the reviewer's local transcript (02:33:44Z to 03:09:06Z) carry `"model":"claude-opus-5-5"`. All 333 model fields in that transcript are `claude-opus-5-5`. The final reply message `msg_011ChxzMTm3UN8o1vuKt17gA` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 115 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |

The coordinating session is unchanged (`claude-opus-5-5` at effort xhigh). It wrote no C5 findings and only rechecked citations. The private session index and original report are in the git-ignored [.orchestra/review-evidence](../../../.orchestra/review-evidence/) directory.

### Recheck of earlier findings

| Status | C4 IDs | Other open IDs |
| --- | --- | --- |
| Resolved | C4-03, C4-04 (probabilistic), C4-05, C4-06, C4-07, C4-09, C4-11, C4-12, C4-13 | C3-09, C1-13 |
| Mostly resolved | C4-01 (no close action for unmeasured charges), C4-02 (new defect C5-04), C4-08 (pre-enrollment turns become unallocated), C4-10 (other aliases remain separate buckets) | C2-02, C2-03, C2-06 (no "send again"), C2-14, C2-17, C1-03, C1-05, C1-06, C1-09, C1-10, C1-12, C1-14, C1-15 |
| Partly resolved | — | C3-06 (anchors still hash the ordinal), C2-04 (matching by position), C1-02 (declared subset), C1-04 part c (declared; rated minor because an exit exists), C1-08 (declared) |
| Not resolved, documented | — | C1-11 |

On the "Scope retained for review" items in [c4-response.md](c4-response.md), the reviewer accepts failing closed only for genuinely ambiguous attempts, not for failures that provably precede any prompt write (minor). It accepts the dispatch-ordinal heuristic only as a documented approximation and the permanent ×3 estimate only as a labelled strict default, and still recommends a close action. It accepts C1-08, C1-11 and C1-02 as declared deviations, confirms C1-13 resolved and confirms the protocol version and browser logic unchanged.

### Findings

Severity and wording follow the reviewer; the [report](c5-reviewer-report.md) has the trigger, evidence, cost estimate, fix and verification gap for each. The tree did not change, so all citations were rechecked in place.

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| C5-01 | major | Preview and approve-and-send open the destination and up to four earlier members through the full thread loader: for non-Codex members this reads the whole transcript, and for ACP members without a store reader it launches the runtime and replays the session. Submit repeats the whole extraction, and a digest mismatch triggers a third pass. Runtimes can start before consent, with no warning. | Read bounded tails without materializing threads, never replay ACP for a preview, avoid opening the destination history, bind approval to stable inputs and cache the preview, warn when a probe is needed. | Confirmed: `open_with_output` uses the paged path only for Codex (`sessions.rs:295-356`) and otherwise `Core::thread` materializes history (`:462-466`); preview opens the destination with `Some(1)` and earlier members with `Some(32)` (`conversation.rs:1185-1186`, `:1274-1276`); ACP `read` falls back to `read_replay` (`acp/lib.rs:796-801`). Timing estimates are reviewer inference. |
| C5-02 | major | Typing `/` can launch a provider: the 1.0 picker excluded the slash trigger from target fetching, but now `/` requests `agents.options` (Claude probe on a cache miss, Kiro runtime) or `agents.mentions` (Codex app-server). This contradicts design line 22 and V2. | Serve `/` from memory and caches only; offer an explicit "Load commands (may start the agent)" entry on a miss. | Confirmed: the base had `&& !trigger.command` in `can_target` (base `completions.rs:209-215`); the current code requests `agents.options` with `prepare:false` for the slash trigger (`completions.rs:283-312`). Launch behavior per adapter is reviewer evidence. |
| C5-03 | major | Startup runs `PRAGMA quick_check` over the whole ledger and about eleven unindexed scans of `operation` synchronously inside `Core::new`, and no ledger table is ever compacted, so time to the session catalog grows with lifetime use once any preview or usage view has created the file. | Background or on-demand integrity check, partial index for open phases, asynchronous open with the state-file backup, compaction and `journal_size_limit`. | Confirmed: `Ledger::open` is called in `Core::new` (`service.rs:167`); the open path runs `PRAGMA quick_check(1)` (`conversation.rs:110-112`). Growth figures are reviewer inference. |
| C5-04 | major (conditional) | Claude: each process's first `modelUsage` sample is differenced from zero, so if the CLI restores cumulative usage on resume, the whole earlier session is charged to one turn and both budgets. | Treat a process's first sample as a baseline unless the process was started fresh for this prompt; otherwise fall back to `partialMainLoop`. | Confirmed: `prior = previous.unwrap_or_default()` with empty counters per process (`claude/session.rs:1233-1238`). Whether the CLI restores the counters on resume is unverified. |
| C5-05 | major | Extraction reads deferred pages, so the output of finished tools over 8 KiB is blank and failure excerpts disappear for typical test and build failures, with no omission note. | Fetch the deferred tail for selected failed commands, or report "failure output truncated". | Confirmed: `INLINE_OUTPUT_BYTES` is 8 KiB (`sessions.rs:20`) and preview opens sources with `defer = true` (`conversation.rs:1075`, `:1275`). |
| C5-06 | minor | Ledger writes are awaited under the per-thread `operations` lock and inside the event loop (`TurnBreakdown`), coupling stop and queued sends to the global ledger queue. | Single writer thread with an ordered mailbox; release `operations` before post-write awaits. | Reviewer only |
| C5-07 | minor | Whole-conversation scans and missing indexes on usage, preview and confirmation paths; the usage read runs an IMMEDIATE transaction and writes latches. | Trigger-maintained counters, two indexes, root-scoped `reconcile_received`, read-only usage transaction. | Reviewer only |
| C5-08 | minor | CPU-heavy extraction, redaction and repeated content hashing run on the four async workers; the Unicode `\b` redaction pattern forces slow regex engines on non-ASCII text; `state.json` is rewritten synchronously. | `spawn_blocking`, `(?-u:\b)`, hash once, move state writes off workers. | Reviewer only |
| C5-09 | minor | Custody stores full content, including base64 images, in SQLite before every managed dispatch with no byte caps (design: staged files, 64 MiB per conversation, 256 MiB global). | Stage blobs off-thread, store references, enforce caps. | Reviewer only |
| C5-10 | minor | The CPUI renders the full handoff as an always-expanded note, lays out up to 256 inputs per preview frame and formats up to 128 usage rows per frame; unmeasured. | Compact expandable marker, virtualized sections, cached strings. | Reviewer only |

Areas the reviewer examined with no findings: unbound sends (in-memory membership check, no SQLite, no ledger file), no ledger work per streamed item, indexed admission and settlement with trigger rollups, no lock cycles, the closed usage panel (no RPC, no popover, cached icon), the model menu and `@` model list (cache only, no launch on open, stale replies rejected), no I/O or RPC waits on the CPUI UI thread, Codex cumulative logic, period cutoffs, side-question K = 1, protocol version, browser bindings and desktop-only methods. Section 5 of the report gives a cost model per path.

### Answers to the user's questions

From section 6 of the report:

- **(a) Switching at any point without losing context: not fully.** A same-agent model change keeps the native session's full context but is refused in some managed states (a limited model during a running turn, an inactive member, an open route hold). A cross-agent switch can be requested at any time but executes only at a turn boundary, and is blocked by unknown deliveries, rejection holds, held messages, slash commands, non-resumable members, unsupported images and agents without takeover support. Switching back resumes the member's own full native history plus a bounded handoff of what happened elsewhere; a fresh destination receives only the handoff, which is capped by the tier and drawn from the last 192 source items and 32 items of up to four earlier members, without attachments, the earliest goals or tails of large failing outputs (C5-05).
- **(b) Different models answering the same question for comparison: not available as a feature.** A logical conversation has one active member and a takeover moves the route. Workarounds are separate conversations, a same-agent fork with a different model, or sequential A→B→A switches, where the second model sees the first answer. A real comparison mode would need one immutable message sent to N targets without moving the route, an identical isolated context snapshot per candidate, side-by-side display, N× admission and per-candidate cost, cancellation and "continue with this answer". The reviewer did not count this as a defect; whether to add it is the user's decision, since it is outside the three parts of this release.

### Corrections to the implementation responses

The reviewer lists overstated claims (section 7 of the report): "Arco avoids starting every installed provider to populate a menu" omits that `/` can start the current or selected provider (C5-02); the render medians measure only the first offscreen frame with a tiny pre-fetched payload, hit the settle-loop ceiling, have no 1.0 baseline and did not run on the NAS; `bounded_handoff_profile` validates allowance bounds but uses the test helper only, ran unoptimized and overlapped a build, and its roughly 204 ms per extraction goes unmentioned; the 64.7 MB startup peak was measured without a ledger (C5-03); the Claude `modelUsage` claim misses the first-sample case (C5-04); "sampled again before reuse" turns pre-enrollment turns into unallocated usage; the C3-02 output-tail claim fails above 8 KiB (C5-05); and `API.md` omits that `prepare:false` can still launch a process and that the route panel polls every 2 s while a takeover waits.

### What must change before C6

C6 is the final review round. After C6 the workflow moves to the final correction and verification step without a seventh review, so every fix that should be independently reviewed has to land before C6.

1. Fix C5-01 to C5-05: bounded tail reads with no runtime launch or session creation before consent and no repeated full extraction; a `/` picker that never launches a provider while typing; startup that does not scale with ledger size, plus compaction; a baseline for the first Claude `modelUsage` sample; and failure output tails above 8 KiB.
2. Close or justify the remaining open items, in particular C2-03 (close action for unmeasured charges), C2-04 (native turn identity where available), C3-06 (ordinal in anchors), C2-06 (send again with duplicate warning) and C1-04 part c (provable pre-write failures as rejected).
3. Address C5-06 to C5-10 or record why not.
4. Keep the tree frozen after reporting and record its fingerprint. Rebuild and rerun the focused tests. The NAS same-core A/B comparison (switch latency, first-message overhead, peak memory and token increments against 1.0) is still outstanding; vm2 results remain supplementary.
5. The comparison feature in question (b) is outside the three parts of this release. Do not start it without the user's decision.

C6 will recheck every open finding and go deepest on complete integration, regressions and residual risk.

### Process notes for C5

- The implementation session kept the tree frozen from its report until after this review.
- The user interacted with the implementation session between C4 and C5. Its new features were included in this review. Its answer to the user's two questions matches the reviewer's code-based answers in substance.
- The coordinator extracted the report verbatim from the reviewer's transcript, confirmed it contains no private identifiers, and checked the tree fingerprint and untracked hashes after the review.

## C6

Focus: complete integration, regressions across all earlier focus areas and residual risk, plus a recheck of every C5 finding and every open earlier finding over the whole frozen tree.

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-13 04:41:37 (first request) to 05:17:15 (final reply) |
| Reviewed tree | Base `d47a1dc2852aa2d6fee03e96546c2f3b40294087` plus uncommitted changes: 42 tracked files (+6327/−505), the untracked `crates/arco-core/src/conversation.rs` (5,994 lines, SHA256 `01b400ac…cb4a`) and `crates/arco-proto/src/conversation.rs` (287 lines, SHA256 `15cc50b5…c3f9`). Inputs also included the [C5 response](c5-response.md) and the implementer's git-ignored `.orchestra/c5` logs. |
| Tree fingerprint | `git diff --binary \| sha256sum` = `6a6a5b1d867eb4f9050ea68c437497ec94ea32e6afe96ad5b80ff70953a45a76`, as frozen in the C5 response. Identical at the coordinator's checks before the launch, every ten minutes during the review and after it, and at the reviewer's start and end checks. Untracked file hashes were also unchanged. The implementation session was idle during the review. |
| Design | `docs/conversation-takeover.md` changed after C5 to SHA256 `199c0ebb3ec8aa7198f829cc146da2017a5ed95d17b3def1467d1e5f9928c937`. The implementation step added "Implementation amendments after C5", which records user decisions made between C5 and C6: automatic handoff sizing instead of the manual light, smart and full presets, about 32,000 estimated tokens for a short task and at most 196,000 for a complex task as ceilings, no token controls in the composer, explicit older-history expansion and early goal seeding. The design review counter stays closed at D5. C6 reviewed the code against the amended design and treated the user's numbers as given. |
| Other changes since C5 | At the user's request: CPUI polish (composer without numeric controls, consent dialog, compact quota and model menus, Markdown layout, context menus, automatic model discovery on choosing an agent), Rust minimum raised to 1.91 with two root lockfile downgrades, staged recovery bodies, a fair ledger admission queue, background ledger open and schema 5 indexes. All were in scope for C6. |
| Round count | After C5 the user added a task note asking for six more code review rounds (twelve in total). The reviewer was told this round may not be the last but to review as if a release decision depended on it. |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | Fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Read-only, no builds, tests, binaries, subagents, network or remote access. No context shared with C1–C5, the design reviewers or the implementer. |
| Brief | The user's requirements and later decisions, the user's question about handoff completeness, the C6 focus, paths, the frozen fingerprints, the earlier reports and responses to recheck, the post-C5 change list, and the fact that vm2 results and timings are the implementer's record. No coordinator conclusions about the code. |
| Full report | [c6-reviewer-report.md](c6-reviewer-report.md), the reviewer's final message unchanged (36,746 characters, SHA256 `7f7414ba238f854988bf7afe3730ccbb1e4f429833677e3e9a7821c957f4b45c`). It contains no private identifiers. |
| Verdict | **CHANGES REQUIRED**: 0 blocking, 3 major, 9 minor |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 112 API requests in the reviewer's local transcript (04:41:37Z to 05:15:14Z) carry `"model":"claude-opus-5-5"`. All 338 model fields in that transcript are `claude-opus-5-5`. The final reply message `msg_011Chy9yNg18vdXXLgUo2uC5` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 112 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |

The coordinating session is unchanged (`claude-opus-5-5` at effort xhigh). It wrote no C6 findings and only rechecked citations. The private session index and original report are in the git-ignored [.orchestra/review-evidence](../../../.orchestra/review-evidence/) directory.

### Recheck of earlier findings

| Status | C5 IDs | Other open IDs |
| --- | --- | --- |
| Resolved | C5-01, C5-02, C5-04, C5-05 (resident and Codex-paged sources), C5-10 (unmeasured) | C4-01, C4-02, C2-03, C1-04 part c (three instrumented adapters), C1-13 (see C6-03) |
| Mostly resolved | C5-03 (residual C6-04), C5-06, C5-07, C5-08, C5-09 | C4-08, C4-10, C3-06, C2-02, C2-04, C2-06, C2-14, C2-17, C1-03, C1-05, C1-06, C1-09 (new defect C6-01), C1-10, C1-12, C1-14, C1-15 |
| Partly resolved, declared | — | C1-02, C1-08 |
| Not resolved, documented | — | C1-11 |

The reviewer accepts most declared limits in the C5 response and amendment. It rejects or calls understated: the claim that the integrity check delays only managed mutations (it delays every send, option change and side question, C6-04), the missing same-core 1.0 comparison (acceptable for a review round, not for a release), C1-11 unless stated as a release-note limitation, and the amendment's capacity wording, which silently replaces D4's rules on uncertainty and reply reserve (C6-02).

### Findings

Severity and wording follow the reviewer; the [report](c6-reviewer-report.md) has the trigger, evidence, fix and verification gap for each. The tree did not change, so all citations were rechecked in place.

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| C6-01 | major | The handoff is rendered in priority order (the three newest user messages newest first, then early goals, evidence and the rest) with no chronology or position markers, so a destination reading top-down can follow a superseded instruction (example: "Use PostgreSQL" → "Actually switch to SQLite" → "Add tests" renders the oldest instruction last). Tests check presence, not order. | Keep the selection priority but render selected sections chronologically, or prefix each row with its position; state the order in the header; add an order test. | Confirmed: `select_history` chains `recent`, `goals`, `evidence` and `rest` (`conversation.rs:994-1101`, chain at about `:1056-1061`), and the envelope joins rows in that order without re-sorting (`:1906-1914`). |
| C6-02 | major | The handoff is not fitted to destination capacity: a fresh destination gets no window check, and a resumed one is clamped only to `window − used − body − 1024`, with no reply or working reserve. The complex 196k ceiling applies whenever the source has more history, eight tool or plan items, twelve user messages or 96 KiB of user text. | Fresh destination: short ceiling or a fraction of a known window unless the user asks for more; resumed destination: a working reserve; show size and headroom in the consent dialog. | Confirmed: `available` starts from `automatic_allowance` capped by `COMPLEX_CONTEXT` (`conversation.rs:1698-1701`); the window clamp exists only inside `if let Some(destination)` when both `context_window` and `context_used` are known, subtracting `blocks + 1024` (`:1711-1751`); the complex trigger is at `:977`. Real overflow or compaction behavior is unverified. |
| C6-03 | major | Model budgets are labelled "Across conversations", but only enrolled conversations are counted and new conversations are never enrolled, so the limit and the spent figure miss the most common flow. D4 line 191 and V7 require automatic enrollment of new CPUI starts when a model policy is enabled. | Enroll new CPUI starts when a model policy is active, or relabel as managed conversations only and show the managed fraction. | Confirmed: the labels at `completions.rs:1862` and `:1979`; `admit_native` returns early for non-members (`conversation.rs:3349-3351`); no enrollment code for ordinary starts was found. |
| C6-04 | minor | Every send, option change and side question on every thread waits for the background ledger open, including an O(size) `quick_check`; nothing is compacted. | Check membership against the state backup before readiness; run `quick_check` only after an unclean shutdown. | Reviewer only |
| C6-05 | minor | The consent dialog shows no handoff size, headroom or warning, and a warning crossed by a takeover is not surfaced. | Read-only size and headroom line; emit the warning after dispatch. | Reviewer only |
| C6-06 | minor | Managed refusals use generic busy text; inactive members look usable; exits exist only in the usage panel. | Mark inactive members, offer "Go to active member", specific refusal text. | Reviewer only |
| C6-07 | minor | Shortened long sections are re-sent on later switches to the same destination. | Anchor the full source section when any representation was delivered. | Reviewer only |
| C6-08 | minor | A failure tail can expose the body of a multi-line secret, and the "redact before taking the tail" comment is false. | Redact the whole bounded output before cutting; fix the comment. | Reviewer only |
| C6-09 | minor | A failed overlay write now fails a fork after the native fork exists, without detaching it (1.0 logged and continued). | Restore 1.0 behavior or detach first. | Reviewer only |
| C6-10 | minor | A new switch while an interrupted reservation remains hits an internal UNIQUE error instead of the intended busy message. | Check before staging or map the conflict. | Reviewer only |
| C6-11 | minor | A ledger write failure after a successful native takeover returns success but leaves the destination unenrolled and the source blocked until restart. | Retry the idempotent record or record a reconcile state. | Reviewer only |
| C6-12 | minor | CI-equivalent checks (`cargo fmt --check`, clippy with `-D warnings --all-targets --workspace`, workspace tests, CPUI fmt) were not run on this tree; some statements look unformatted. | Run the CI set before release. | Reviewer only |

Areas the reviewer examined with no findings: contracts (protocol version, no TS export, desktop-only `conversations.*`, legacy queue RPCs), `state.json` compatibility in both directions, read-only foreign stores, lock order, exactly-once safeguards (receipts, `recoverOnly`, `one_dispatch`, single submission, ACP retry disabled), metering (Codex cumulative differences, Claude baseline, provider split, side K = 1, compare-and-set close), permission approval and pre-write checks, bounded memory, no quadratic hot paths, no CPUI UI-thread waits, and the toolchain and lockfile changes (the 1.91 floor and root downgrades are consistent; the CPUI lockfile downgrades and the cssparser-macros change are unrelated to the floor).

### Integration and requirement coverage

The reviewer traced thirteen end-to-end flows (section 5 of the report). Ten work. Three work only partly: preview and consent (C6-01, C6-05), A→B→A (C6-01, C6-07), and the usage panel and budget pause (C6-03, C6-05). Requirement coverage (section 6): `@model` selection, verbatim body and attachments, reservation, stop and queue order, exactly-once and restart recovery, manual switching, cross-account authorization and no double counting are met. The unified timeline, cross-tool filling of missing content, the structured handoff, automatic sizing, history on demand and privacy, warnings and pause are partly met. Per-conversation and per-model attribution is met for managed conversations only (C6-03).

### Handoff completeness (the user's question)

From section 7 of the report. A fresh destination receives one quoted block before the unchanged body: every user message in the latest 192 items (each capped at 64 KiB with head and tail kept), only the newest assistant message (labelled unverified, at most 8 KiB), failed commands with exit codes and about 1.5 KiB of output, changes with up to four workspace-relative paths, other commands with exit codes, the newest plan, error notices, permission outcomes, stop reasons and counts of historical attachments. A long conversation additionally gets up to four earliest user messages and, on explicit request, up to 768 items; earlier members contribute their last 32 items only when resident or Codex. The implementer's synthetic 700 and 10,000-item runs selected about 40.9k estimated tokens. Still lost: the middle of long histories unless expanded, every assistant explanation but the newest, earlier plans, diff contents, successful command output, read and search results, image and file contents, reasoning, child sessions, chronology (C6-01), and cold non-Codex earlier members. A resumed member keeps its own complete native history.

### Residual risk and minimal final verification plan

The reviewer's ordered list (section 8 of the report):

1. Live provider behavior of the managed path on Windows with real CLIs (opt-in, cheapest model, one prompt each): effective access check, acceptance signals per adapter, ACP error classes, Claude `modelUsage` on resume, a near-window handoff. Pass: no spurious permission change, one native prompt per attempt, correct phase, no whole-session charge.
2. Retest after fixing C6-01 to C6-03 (order, capacity with a synthetic 150k handoff to a 200k model, automatic enrollment under a model limit).
3. NAS same-core A/B against 1.0 with release builds: time to first send with 0, 10k and 100k ledger operations, preview and submit p50/p95 with 1k and 30k-item members, first-message overhead, peak process-tree memory, extra provider tokens. Pass: unbound paths within baseline noise, zero launches before consent.
4. Real Windows interaction beyond fixtures: `@` with IME and paste, keyboard-only consent, stop and cancel during the wait, restart with a pending reservation, quit and update protection, inactive-member experience.
5. Installer on real Windows: upgrade over 1.0, downgrade and upgrade again, uninstall.
6. CI parity on this tree: root fmt and clippy with `-D warnings`, workspace tests, CPUI fmt, web `check:i18n`, `typecheck` and `build`.
7. Paired browser with 1.0 and 1.1 bundles: managed sends, queue controls, interrupt semantics, visibility of destinations and handoffs (C1-11).

### Corrections to the implementation responses

The reviewer lists overstated claims (section 9 of the report): only managed mutations wait for readiness (all do, C6-04); `API.md` "an ordinary unbound send skips the ledger" holds only after readiness; the C5 amendment's headroom wording omits the missing check for fresh destinations and the 1,024-token reserve (C6-02); the "Across conversations" label contradicts `API.md` (C6-03); the "redact before taking the tail" comment (C6-08); staged bodies are synced inside, not before, the transaction (C5-09); the lockfile rationale covers only the root lockfile; and the round counters were outdated after the user's extension. It verified as accurate the 538 Linux and 668 Windows pass counts in the logs, the 20 desktop-authorized methods and the superseded vm2 record.

### Six-round summary

| Round | Focus | Blocking | Major | Minor | Total | Recheck of the previous round |
| --- | --- | --- | --- | --- | --- | --- |
| C1 | Contracts, requirements, compatibility | 1 | 12 | 5 | 18 | — |
| C2 | State machine, concurrency, recovery | 1 | 11 | 6 | 18 | C1: 5 resolved, 2 mostly, 10 partly, 1 not resolved |
| C3 | Context accuracy, permission isolation | 1 | 6 | 12 | 19 | C2: 10 resolved, 6 mostly, 2 partly |
| C4 | Reservation, caching, metering | 0 | 5 | 8 | 13 | C3: 17 resolved, 1 mostly, 1 partly |
| C5 | Performance, memory, long histories, latency | 0 | 5 | 5 | 10 | C4: 9 resolved, 4 mostly |
| C6 | Integration, regressions, residual risk | 0 | 3 | 9 | 12 | C5: 5 resolved, 5 mostly |
| Total | | 3 | 42 | 45 | 90 | |

All three blocking findings were compile failures and are resolved; the implementer's vm2 logs show the frozen tree compiling and 538 Linux and 668 Windows tests passing. Open after C6: the three C6 majors, the C6 minors, sixteen earlier items rated mostly resolved, the declared subsets C1-02 and C1-08, and the documented gap C1-11. Never done so far: the NAS same-core comparison against 1.0, live provider runs, real Windows interaction beyond fixtures, and CI-parity checks on this tree.

### Workflow handling of the twelve-round extension

The workflow step defines C6 as the last review before final correction and verification. The user's later task note asks for twelve rounds in total. The coordinator therefore returns the work to the implementation step for C7 instead of moving to final verification. The workflow allows at most five returns on this arrow, and C1–C5 used all five, so Kettu may refuse a sixth. In that case the work proceeds to the final correction and verification step, C7–C12 cannot run inside this workflow, and the user needs to extend the workflow's return limit or run the extra rounds as a follow-up.

Result (2026-12-13 UTC): Kettu accepted the C6 report with the return outcome but reported the task as stuck. The previous return was recorded as 5 of 5 on this arrow, so this sixth return exceeds the arrow's limit. The task does not move on by itself. The user decides whether to raise the return limit so the implementation step can fix C6 for C7, or to send the task to final correction and verification without further rounds.

### What must change before the next round

1. Fix C6-01 to C6-03: chronological or position-marked handoff rows, capacity fitting with a working reserve for fresh and resumed destinations (including size and headroom in the consent dialog), and automatic enrollment of new starts under an active model policy or an honest "managed conversations only" label.
2. Address C6-04 to C6-12 or record why not, in particular the pre-readiness wait on unbound sends (C6-04), the multi-line secret tail (C6-08) and the fork regression (C6-09).
3. Run the CI set (C6-12) on the frozen tree in addition to the focused suites, keep the tree frozen after reporting and record its fingerprint.
4. Plan the residual-risk verification above. The NAS comparison, live provider checks and real Windows interaction remain required before release; vm2 results are supplementary.

### Process notes for C6

- The implementation session kept the tree frozen from its report until after this review.
- The design file changed after C5 to record the user's decisions. Design review is not reopened; C6 reviewed the code against the amended design and noted where the amendment silently departs from D4 (C6-02).
- The coordinator extracted the report verbatim from the reviewer's transcript, confirmed it contains no private identifiers, and checked the tree fingerprint and untracked hashes after the review.

### Implementation response after C6

The [response](c6-response.md) maps all twelve findings to changes and tests. The amendment adopts managed-only budget coverage and a target-dependent ceiling. The tracked diff for C7 starts with 77be9ed1. The root workspace passed both strict linting and testing. The Windows executable and setup were rebuilt on vm2. The preliminary review counts above remain historical. C7 through C12 are outstanding.

## C7

Focus: contracts, requirements and backward compatibility (the C1 focus, deeper), including every change the formatting and lint pass made to pre-existing 1.0 files, plus a recheck of every C6 finding and every open earlier finding over the whole frozen tree.

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-13 06:47:16 (first request) to 07:23:28 (final reply) |
| Reviewed tree | Base `d47a1dc2852aa2d6fee03e96546c2f3b40294087` plus uncommitted changes: 81 tracked files (+7406/−1136) and the untracked `crates/arco-core/src/conversation.rs` (6,633 lines, SHA256 `7687451a…08d3`), `crates/arco-proto/src/conversation.rs` (317 lines, SHA256 `de982b58…a8cf`), `third_party/cpui/rustfmt.patch` (SHA256 `72905ccea48a551e6131867eb1c935cddc2ea77398dbd30690a946f199580564`) and `apps/windows-cpui/tests/rustfmt.toml` (SHA256 `0ede1c6e…8ef5`). Inputs also included the [C6 response](c6-response.md) and the implementer's git-ignored `.orchestra/c6` logs. |
| Tree fingerprint | `git diff --binary \| sha256sum` = `77be9ed17c413a4297ddec33518ab59606e0492164bf1697e5b30586a68a5338`, as frozen in the C6 response. Identical at the coordinator's checks before the launch, every ten minutes during the review and after it, and at the reviewer's start and end checks. Untracked file hashes were also unchanged. The implementation session was idle during the review. |
| Design | `docs/conversation-takeover.md`, SHA256 `9139cd084ca884f99288ff46e7d14bcd0d8c2c525be77576fac090ba74999336`, now with "Implementation amendments after C6" (chronological grouping, capacity rules for fresh and resumed destinations, managed-only model policies replacing D4 automatic enrollment, early membership readiness and local-only retry). |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | Fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. No builds, tests, binaries, subagents, network or remote access. No context shared with C1–C6, the design reviewers or the implementer. |
| Brief | The user's requirements and later decisions, the C7 focus, paths, the frozen fingerprints, the earlier reports and responses to recheck, the list of pre-existing files touched by the formatting and lint pass, the SDK patch, and the fact that vm2 results are the implementer's record. No coordinator conclusions about the code. |
| Full report | [c7-reviewer-report.md](c7-reviewer-report.md), the reviewer's final message unchanged (31,568 characters, SHA256 `b6d1082f88bf61776e9f4adda836c6992a971fb3a16b468684fe19920e70b79d`). It contains no private identifiers. |
| Verdict | **CHANGES REQUIRED**: 0 blocking, 0 new major, 7 minor. The verdict stays at CHANGES REQUIRED only because three earlier majors (C1-02, C1-08, C1-11) are declared limitations that no user decision has accepted. |

### Reviewer identity evidence and process deviation

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 127 API requests in the reviewer's local transcript (06:47:16Z to 07:21:31Z) carry `"model":"claude-opus-5-5"`. All 370 model fields in that transcript are `claude-opus-5-5`. The final reply message `msg_011ChyKbuSEVueTw4H6pKB42` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 127 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |
| Read-only | The reviewer reported that it briefly wrote a helper awk script to a temporary directory outside the worktree, deleted it immediately and continued with inline commands. The worktree fingerprint and untracked hashes were unchanged before and after the review. | Deviation from the brief's "create no files" rule, recorded as reported. The reviewed code was not modified. |

The coordinating session is unchanged (`claude-opus-5-5` at effort xhigh). It wrote no C7 findings and only rechecked citations. Coordinator error: the brief abbreviated the `rustfmt.patch` hash as `72905cce…0580`; the correct value ends in `…0564`, as the reviewer noted and the full value above shows. The ledger hash difference noted at the top of [c6-response.md](c6-response.md) (87ca7775… in the return note, 7f2dea00… on disk) came from the coordinator's edit after the C6 report, which recorded the stuck workflow outcome; no review content changed.

### Recheck of earlier findings

| Status | C6 IDs | Other open IDs |
| --- | --- | --- |
| Resolved | C6-01, C6-02 (as amended), C6-03 (per the user's managed-only decision), C6-05, C6-06 (desktop), C6-07, C6-08 (best effort), C6-09, C6-10, C6-12 (per the implementer's records) | C5-08 |
| Mostly resolved | C6-11 (late ACP reply lost on the failure path) | C5-05, C5-06, C5-07, C5-09, C4-08, C4-10, C3-06, C2-02, C2-04, C2-06, C2-14, C2-17, C1-03, C1-05, C1-06, C1-09, C1-10, C1-12, C1-14, C1-15 |
| Partly resolved | C6-04 (rollback and shutdown still wait for the full open; see C7-02, C7-03) | C1-02 and C1-08 (open majors, declared) |
| Not resolved, documented | — | C1-11 (open major) |

The reviewer judges the C6 amendment consistent with the code for points 1 to 3. For point 4 it finds "a cold operation may wait for that set" untrue for rollback (C7-02) and the incremental reclamation ineffective (C7-01). It classifies the formatting and lint changes to pre-existing files as cosmetic or behavior-preserving, except the intended Unix kill-order change (reviewed in C4), the user-requested UI changes in context menus, Markdown layout and settings, and the unbound-path changes listed as C7-02 to C7-04. It found the SDK patch formatting-only and applied only to the exact pinned tree.

### Findings

Severity and wording follow the reviewer; the [report](c7-reviewer-report.md) has the trigger, evidence, fix and verification gap for each.

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| C7-01 | minor | The incremental vacuum at open and clean shutdown runs through `execute_batch`, which steps each statement once, so at most one page is freed per call; older stores get no reclamation. | Drain the pragma's rows or loop; test `freelist_count`. | Confirmed: `PRAGMA incremental_vacuum(128)` in `execute_batch` (`conversation.rs:232`, `:1605`); rusqlite 0.43.0 `execute_batch` steps each statement once (`rusqlite-0.43.0/src/lib.rs:559-580`). The SQLite opcode behavior is reviewer evidence. |
| C7-02 | minor | Rollback on any thread, unbound included, waits for the full ledger open (integrity check, migrations, reconciliation) while holding the thread's `operations` lock. | Check membership readiness first and return early for unbound threads, before taking `operations`. | Confirmed: `invalidate_coverage` awaits `ledger_ready()` before the membership check (`conversation.rs:4350-4354`). |
| C7-03 | minor | Shutdown waits for the background ledger open inside the 5 s window, so quitting soon after a slow open can take up to 5 s longer and logs a misleading agent message; the open thread has no unwind guard. | Skip the clean finish when not ready; guard `indexed`/`ready` on unwind. | Confirmed: `finish_ledger` begins with `ledger_ready().await` (`conversation.rs:1600-1608`). |
| C7-04 | minor | `threads.cancelQueued` and `editQueued` now wait for `operations` on unbound threads, so the 1.0 "busy while steering" reply is unreachable and callers wait instead; `API.md` still promises busy. | Keep the 1.0 synchronous path for unbound entries; update `API.md`. | Confirmed: `cancel_queued` takes `self.operations.lock().await` first (`sessions.rs:2114-2121`). |
| C7-05 | minor | The SDK formatting patch and new pinned tree are undocumented in `apps/windows-cpui/README.md` and `third_party/cpui/README.md`, and an existing checkout cannot return to 1.0 without deleting the prepared SDK. | Update both READMEs and note the downgrade step. | Reviewer only |
| C7-06 | minor | Enrollment (also from an empty conversation policy) silently and permanently changes a thread's behavior (steer becomes queue without notice, stop holds the queue, paired sends need `clientMessageId`), with no undo. | Do not enroll on empty policies, disclose managed behavior, notify on steer conversion, consider unenroll. | Reviewer only |
| C7-07 | minor | Busy texts point paired browsers to the desktop-only Usage panel; `API.md:61` and `SECURITY.md:60` misdescribe interrupt and held-entry rules. | Client-neutral texts; correct both documents. | Reviewer only |

Areas the reviewer examined with no findings: protocol version, `rpc.rs` and web bindings unchanged; all 21 `conversations.*` arms desktop-only; camelCase DTOs and a closed Phase enum; unbound send, steer, interrupt without a reservation, option changes, side questions and fork keep 1.0 semantics once the member index is ready; `state.json` compatible in both directions; foreign stores read-only; the single-owner Core lock; exact submission (separate handoff block, exact `@model` span removal, image refusal); version metadata, the Rust 1.91 minimum and lockfile changes.

### Decision needed from the user

The three carried majors are design-scope gaps that the implementation declares as limitations:

- **C1-02:** the unified logical conversation exists only as a segment view in the usage panel; the sidebar keeps one native row per member.
- **C1-08:** earlier members that are neither resident in memory nor Codex are not filled into the handoff (only an omission note).
- **C1-11:** provisional destination threads and their approvals are visible to authorized paired devices before delivery is confirmed.

The reviewer states that if the user explicitly accepts these as 1.1 limitations (recorded like the C5 and C6 decisions), the current tree has no open blocking or major finding. Until then they count as open majors. The coordinator has not made this decision.

### What must change before C8

1. Fix C7-01 to C7-04 (vacuum, rollback and shutdown waits, unbound queue edit contract) and address C7-05 to C7-07 or record why not.
2. For C1-02, C1-08 and C1-11, either implement them or obtain and record the user's acceptance as 1.1 limitations. Do not start a large redesign without the user's decision; a short option list with effort estimates is enough.
3. Close the residue of C6-11 (keep tracking late ACP replies on the persistence-failure path) if feasible.
4. Keep the tree frozen after reporting, record its fingerprint, and rerun the CI set and focused suites.

C8 will recheck every open finding and go deepest on the takeover state machine, concurrency and failure recovery.

### Process notes for C7

- The implementation session kept the tree frozen from its report until after this review.
- The reviewer's temporary helper file outside the worktree is recorded above; the review is otherwise read-only and the reviewed tree did not change.
- The coordinator extracted the report verbatim from the reviewer's transcript, confirmed it contains no private identifiers, and checked the tree fingerprint and untracked hashes after the review.

Workflow result for C7 (2026-12-13 UTC): Kettu accepted the C7 report with the return outcome but again reported the task as stuck, because the return arrow's limit was reached again. Seven returns have been used (C1–C7). Completing twelve rounds needs four more returns (after C8, C9, C10 and C11); C12 then moves to final correction and verification. The user decides whether to raise the limit again.

### Implementation response after C7

The seventh return reached implementation. The [C7 response](c7-response.md) covers C7-01 through C7-07 and the remaining C6-11 reply path. The [implementation amendments](../../conversation-takeover.md#implementation-amendments-after-c7) record the enrollment and recovery rules. The next review input has tracked diff bab6f0e6…b8c7. C1-02, C1-08 and C1-11 remain open pending the user's scope decision. C8–C12 remain outstanding.

## C8

Focus: the takeover state machine, concurrency and failure recovery (the C2 focus, deeper), plus a recheck of every C7 finding, the C6-11 residue and every open earlier finding over the whole frozen tree.

### Round facts

| Field | Value |
| --- | --- |
| Time (UTC) | 2026-12-13 08:09:32 (first request) to 08:44:05 (final reply) |
| Reviewed tree | Base `d47a1dc2852aa2d6fee03e96546c2f3b40294087` plus uncommitted changes: 84 tracked files (+7578/−1146) and the untracked `crates/arco-core/src/conversation.rs` (6,784 lines, SHA256 `b76b6ec2…95e2`), `crates/arco-proto/src/conversation.rs` (319 lines, SHA256 `8960d7d3…b359`), `third_party/cpui/rustfmt.patch` (SHA256 `72905cce…0564`) and `apps/windows-cpui/tests/rustfmt.toml` (SHA256 `0ede1c6e…8ef5`). Inputs also included the [C7 response](c7-response.md) and the implementer's git-ignored `.orchestra/c7` logs. |
| Tree fingerprint | `git diff --binary \| sha256sum` = `bab6f0e68ad593b54ba9180230a08aed42f865646b1ee1460bfd109d655cb8c7`, as frozen in the C7 response. Identical at the coordinator's checks before the launch, every ten minutes during the review and after it, and at the reviewer's start and end checks. Untracked file hashes were also unchanged. The implementation session was idle during the review. |
| Design | `docs/conversation-takeover.md`, SHA256 `044bcfe2546c1c7021b17ca135b334ef5cb6f90d02feaf79f09778afe513427f`, with "Implementation amendments after C7" (enrollment only through takeover or a positive threshold, immediate native queue edits, rollback membership check before the lock, bounded page reclamation, reply listening after a failed receipt write). |
| Requested reviewer | Claude Code running Claude Opus 5.5 at effort max |
| Launched reviewer | Fresh Kettu session `[private session]` (Claude Code session `[private session]`). Claude Code 2.1.346, model alias `opus`, effort `max`. Read-only, told not to create any file inside or outside the worktree. No context shared with C1–C7, the design reviewers or the implementer. |
| Brief | The user's requirements and earlier decisions, the C8 focus, paths, the frozen fingerprints, the earlier reports and responses to recheck, the open scope items (to be rechecked but not re-litigated), and the fact that vm2 results are the implementer's record. No coordinator conclusions about the code. |
| Full report | [c8-reviewer-report.md](c8-reviewer-report.md), the reviewer's final message unchanged (31,776 characters, SHA256 `8cee9c1bf2166d2cedfee734703decdd2015b125046f5ae25741ade317eda2fb`). It contains no private identifiers. |
| Verdict | **CHANGES REQUIRED**: 0 blocking, 2 new major (both exactly-once races), 5 minor. The three scope items were also open majors at review time. |

### Reviewer identity evidence

| Claim | Evidence | Status |
| --- | --- | --- |
| Concrete model is Claude Opus 5.5 | All 91 API requests in the reviewer's local transcript (08:09:32Z to 08:42:10Z) carry `"model":"claude-opus-5-5"`. All 270 model fields in that transcript are `claude-opus-5-5`. The final reply message `msg_011ChyRkZCGQSi3SmtyXc4ve` reports `claude-opus-5-5`. The reviewer quoted the same ID from its system prompt. | Confirmed |
| Effort is max | Kettu session metadata reports effort `max`. The reviewer reported `CLAUDE_EFFORT=max`. All 91 API requests carry `"output_config":{"effort":"max"}`. | Requested and sent as max in every request. The effort the server applied cannot be observed. |
| Read-only | The reviewer reported creating no files. The coordinator checked all 51 of its shell commands: read-only git, hash, grep, sed and wc commands only (its only other non-read tool calls were three progress-plan updates). The worktree fingerprint and untracked hashes were unchanged. | Confirmed |

The coordinating session is unchanged (`claude-opus-5-5` at effort xhigh). It wrote no C8 findings and only rechecked citations.

### User scope decision after C7

After the C7 report was accepted and while C8 was running, the user decided to implement all three remaining design-scope items. The user replied "可以，那全部都做了" (yes, do all of them) after the C7 explanation, and the decision was forwarded to this coordinating session for the next return note and this record. The C8 review and its frozen snapshot were left unchanged.

| Item | Required in 1.1.0 |
| --- | --- |
| C1-02 | A stable single conversation row and a continuously readable logical timeline, preserving the native members and their provenance. |
| C1-08 | On-demand reading of the history of readable earlier members that are not resident, preserving authorization boundaries, with bounded incremental reads, deduplication and a notice when a member cannot be read. |
| C1-11 | Isolation of unconfirmed new destinations and their approvals; they become visible to authorized paired devices only after confirmation. |

All three are 1.1.0 implementation and acceptance scope. The user did not accept them as known limitations. The implementation options in [c7-response.md](c7-response.md) estimate 4–7, 3–5 and 2–4 engineering days respectively.

### Recheck of earlier findings

| Status | IDs |
| --- | --- |
| Resolved | C7-01, C7-02, C7-03, C7-04, C7-05, C7-06 (as amended), C7-07, the C6-11 residue, C6-04 |
| Mostly resolved | C5-05, C5-06, C5-07, C5-09, C4-08, C4-10, C3-06, C2-02, C2-04, C2-06, C2-14, C2-17, C1-03, C1-05, C1-06, C1-09, C1-10, C1-12, C1-14, C1-15 |
| Open majors, now in scope by the user's decision | C1-02, C1-08, C1-11 |

The reviewer found all four points of the C7 amendment consistent with the code, and noted that the C6 amendment's "retry the local transaction once" still applies only to the takeover record (C8-03). It reconstructed the durable state machine and the lock and wait order (sections 5 and 6 of the report) and found no lock cycle; the states without an in-process exit are a `dispatching` row after a failed settle, a `waiting` row after a failed delete, and `queued` rows orphaned by detach.

### Findings

Severity and wording follow the reviewer; the [report](c8-reviewer-report.md) has the trigger, evidence, fix and verification gap for each.

| ID | Severity | Finding | Required change | Coordinator check |
| --- | --- | --- | --- | --- |
| C8-01 | major | ACP's Kiro steering branch writes `_session/steer` without calling `writing_prompt`, so if the adapter has an autonomous turn Core has not yet seen, a timeout or lost reply after the write is classified before-write and mapped to a proven rejection; the CPUI keeps the draft and the user can send the same instruction twice. Codex `turn/steer` and generic ACP steering silently fold a managed prompt into an existing turn. | Under single submission refuse every adapter-side steer branch with `Busy` before writing, or at least mark the write start before the steer and treat a reply without an id as unknown. | Confirmed: `send()` calls `preparing_prompt()` (`acp/session.rs:869`) and the Kiro branch starts at `:896`, while `writing_prompt` is called only in `submit_prompt` (`:283`); `before_write()` is `prepared && !writing` (`arco-agent-api/src/lib.rs:52-56`); `submit_once` maps errors to `AgentUnavailable` when the trace says before-write (`service.rs:1295-1302`). Frequency is unmeasured. |
| C8-02 | major | A takeover to a resumed destination checks idleness once, may resume the runtime through `apply_option`, then sends with queue mode; if the destination turned active meanwhile, the prompt is only enqueued in memory but the takeover is recorded as submitted, its custody is dropped, a later unrelated turn can "confirm" it and record coverage, and a quit or restart loses the message. | Dispatch now or fail: return `Busy` before enqueueing on the managed takeover path when the thread is active or its queue is non-empty; add a test for activity between the idle check and the send. | Confirmed: `ensure_idle` once (`conversation.rs:2997`), `send_inner(…, Queue, …, true)` (`:3030-3037`); `dispatch_content` enqueues and returns `Ok(true)` for an active session (`sessions.rs:1952-1959`). The custody and confirmation chain is reviewer evidence. |
| C8-03 | minor | A failed post-send settle leaves `dispatching` with no in-process exit (every managed send and takeover refused until restart, with "wait for its receipt" text); related leftovers in `queued_transition(None)`, `waiting` row deletion and unrepairable pending bindings. | `retry_record` for settle, side and hold writes; pending repair to `unknown`; show stale rows in Usage; guard deletes by row count. | Reviewer only |
| C8-04 | minor | A managed send during the idle-before-drain gap holds the older queued entry with a false "admission" reason and stalls the queue until desktop resume. | Skip the inline drain for managed threads or admit as `queued`. | Reviewer only |
| C8-05 | minor | A ledger reset does not quiesce in-flight takeovers; a late takeover leaves a pending binding and an in-memory member with no SQLite row. | Refuse reset while a reservation or route gate is held; scope pending bindings by store ID. | Reviewer only |
| C8-06 | minor | The reservation can fire during an in-flight managed drain (between `pop_front` and Running), so the takeover fails instead of waiting. | Check `operations.try_lock()` at the compare-and-swap or count the drain in `has_work`. | Reviewer only |
| C8-07 | minor | Detach clears journaled managed queue entries without a ledger transition, leaving invisible, uncancellable `queued` rows that keep their estimate until restart. | Refuse detach while managed entries are queued, or hold them as `returned` first. | Reviewer only |

Areas the reviewer examined with no findings: deadlocks (try-only route gates; no path holds one thread's `operations` while awaiting another's), lost wake-ups, receipt and fingerprint idempotency, Codex and Claude write-start classification, ACP correlated classification without retry, late proof never overriding a newer route choice, idempotent startup reconciliation, `state.json` and SQLite membership precedence, Stop priority and pause, resume and cancel exits, approvals staying with their thread, and a regression scan of the C7 delta across the other focus areas.

### What must change before C9

1. Implement C1-02, C1-08 and C1-11 as specified by the user above, with tests, and update the design amendments, `API.md` and `SECURITY.md` accordingly. Declared limitations for these three are no longer acceptable.
2. Fix C8-01 and C8-02 (no adapter-side steering for managed prompts, or write-start marked before any steer; takeover dispatch never silently queues) with race tests.
3. Address C8-03 to C8-07 or record why not, in particular the `dispatching` state without exit after a failed settle (C8-03) and detach orphaning managed entries (C8-07).
4. Keep the tree frozen after reporting, record its fingerprint, and rerun the CI set and focused suites. NAS comparisons, live CLI checks, real Windows interaction and installer upgrade and downgrade remain required before release.

C9 will recheck every open finding, including the three newly scoped items, and go deepest on context accuracy and permission isolation.

### Process notes for C8

- The implementation session kept the tree frozen from its report until after this review.
- The user's scope decision arrived during the review; the coordinator did not pass it to the reviewer, so C8 remains an independent review of the frozen snapshot.
- The coordinator extracted the report verbatim from the reviewer's transcript, confirmed it contains no private identifiers, checked the reviewer's commands and checked the tree fingerprint and untracked hashes after the review.

Workflow result for C8 (2026-12-13 UTC): Kettu accepted the C8 report with the return outcome and the user's scope decision in the return note, but again reported the task as stuck at the return arrow's limit. Eight returns have been used (C1–C8). Completing twelve rounds needs three more returns (after C9, C10 and C11).

### Post-C8 implementation

The [supplement](c8-codex-supplement.md) reports gpt-6.3-astra and xhigh through Kettu. It reviewed the same input with the original findings available. It is separate from the original independent Claude review and does not increment the counter. Its SHA-256 is 9ea9ec927ad0634e56a28e5fd52fbfef1019ebe9a092c878213d313324fa56eb.

The user requested early implementation of all three scope items and later specified incremental tests only. The [implementation response](c8-response.md) describes the candidate and evidence for C9. The C8 reports remain unchanged. The original review input stayed frozen until review ended. The candidate tracked diff starts with 9041d2d0. C9–C12 remain outstanding.
