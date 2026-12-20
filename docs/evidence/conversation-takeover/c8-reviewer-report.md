# C8 code review: Arco 1.1.0 conversation takeover (state machine, concurrency, failure recovery)

## 1. Identity evidence, fingerprints and worktree state

**Model ID in my system prompt**, quoted: "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."

```
$ claude --version
2.1.346 (Claude Code)
$ printenv CLAUDE_EFFORT
max
```

- **Concrete model = Claude Opus 5.5: confirmed as requested and as sent.** At my final check, this session's local transcript had 89 api-request entries. All 89 carry `"model":"claude-opus-5-5"`, and all 266 model fields in the transcript are `claude-opus-5-5`. I cannot observe which model actually served the requests.
- **Effort = max: confirmed as requested and as sent.** `CLAUDE_EFFORT=max`, and all 89 api-request entries carry effort `max`. Responses do not echo effort, so I cannot observe the effort the server applied.

**Fingerprints** were the same at the start and at the end, and all match the brief:

| Item | SHA-256 |
|---|---|
| HEAD | `d47a1dc2852aa2d6fee03e96546c2f3b40294087` |
| `git diff --binary \| sha256sum` (84 files, +7578/−1146) | `bab6f0e68ad593b54ba9180230a08aed42f865646b1ee1460bfd109d655cb8c7` |
| Core `conversation.rs` (6784 lines) | `b76b6ec240323fb911adfdc3f004c7eebcc5c5dfa42e6d6198db9472fb9795e2` |
| Proto `conversation.rs` (319 lines) | `8960d7d31278e3e9c7f6ccf1a6d813ee6f2f4e27d5df2432136528d0569db359` |
| `third_party/cpui/rustfmt.patch` | `72905ccea48a551e6131867eb1c935cddc2ea77398dbd30690a946f199580564` |
| `apps/windows-cpui/tests/rustfmt.toml` | `0ede1c6e4cdc242b6de97d202f3bf965aabdf079000d2e08b3c5fb72e0488ef5` |
| Design `docs/conversation-takeover.md` | `044bcfe2546c1c7021b17ca135b334ef5cb6f90d02feaf79f09778afe513427f` |

**`git status --short` was the same at the start and at the end (90 lines):**
- 84 modified tracked files, from `Cargo.lock` to `third_party/cpui/README.md`.
- 6 untracked entries:
  - `apps/windows-cpui/tests/rustfmt.toml`
  - `crates/arco-core/src/conversation.rs`
  - `crates/arco-proto/src/conversation.rs`
  - `docs/conversation-takeover.md`
  - `docs/evidence/conversation-takeover/`
  - `third_party/cpui/rustfmt.patch`
- `git diff --check` is clean.

**Read-only compliance:**
- I created no files.
- I wrote nothing inside or outside the worktree.
- I used inline commands only, plus reads of `.orchestra/c7` and my own transcript.

**Scope of the C7 response delta:**
- `.orchestra/c7/before.patch` hashes to the C7 fingerprint `77be9ed1…`, and `frozen.patch` hashes to the current `bab6f0e6…`.
- Comparing them, the tracked changes in the C7 response are limited to:
  - documentation (`API.md`, `SECURITY.md`, both READMEs);
  - the CPUI enrollment disclosure;
  - the `server.rs` log text;
  - the `sessions.rs` changes (busy texts, steer notice, `cancel_queued` fast path, rollback membership check);
  - tests and fixtures.
- The untracked Core file changed too: vacuum, open guard, `finish_ledger`, `invalidate_coverage`, `set_policy`, and the C6-11 reply path.

## 2. Verdict

**CHANGES REQUIRED**

- **Blocking:** none.
- **New major findings:** two, both about exactly-once delivery.
  - **C8-01:** an adapter branch without a write-start signal can turn an ambiguous outcome into a "rejected" one.
  - **C8-02:** a takeover can be silently queued at its destination while it is recorded as submitted.
  - Both need a race to trigger, and both have small fixes.
- **New minor findings:** C8-03 to C8-07.
- **Carried majors still open:** C1-02, C1-08 and C1-11, pending the user's scope decision.
- **Are the three scope items the only open majors? No.** C8-01 and C8-02 are also open.

## 3. Recheck

### C7 findings and the C6-11 residue

| ID | Status | Evidence | Still missing, or new defect |
|---|---|---|---|
| C7-01 (vacuum) | Resolved | `reclaim_pages` steps a prepared `PRAGMA incremental_vacuum(128)` until it finishes (`conversation.rs:110-119`). Used on open (`:258-259`) and at clean finish (`:1640`). Legacy stores are skipped by design. The test builds more than 128 free pages and checks that exactly 128 are freed (`:5731-5751`). | — |
| C7-02 (rollback waits) | Resolved | Rollback checks membership under the route gate before taking `operations` (`sessions.rs:2554-2562`). It invalidates coverage only for managed threads (`:2596-2598`). `invalidate_coverage` also returns early for non-members (`conversation.rs:4396-4399`). | The test covers `membership_ready` and `invalidate_coverage` (`:5778-5814`), not `rollback` itself. |
| C7-03 (shutdown wait, unwind) | Resolved | `finish_ledger` returns if the ledger is not ready or is damaged, and uses `try_lock` on the connection (`:1628-1649`). `LedgerOpening` publishes both gates and marks the store damaged on unwind (`:95-108`); it is held for the whole open thread (`:1580`). If the thread cannot be spawned, `damaged` keeps its `needs_open` value from `deferred`. The shutdown log text is corrected (`server.rs:369`). | The test unwinds the guard type directly (`:5754-5775`). It covers neither `start_ledger`'s thread nor the damaged and `try_lock` branches of `finish_ledger`. Large-ledger timing is still unmeasured. |
| C7-04 (queue edit contract) | Resolved | Unbound threads take a synchronous path: entries without a ledger operation are tested and removed under one state lock (`sessions.rs:2125-2132`). Busy is returned while steering (`:2170-2175`). Unit test at `:5187-5217`. The WebSocket fixture keeps a real steer suspended while a second socket gets busy from both methods (`tests/websocket.rs:1718-1735`, `fixtures/mod.rs:469-475`). | Managed entries still wait for `operations` (by design). |
| C7-05 (SDK documentation) | Resolved | Both READMEs list the formatting patch, both trees and the rollback procedure (`apps/windows-cpui/README.md:30-32`, `third_party/cpui/README.md:3-12`). | — |
| C7-06 (silent enrollment) | Resolved as amended | Blank or zero policies do not enroll (`conversation.rs:4580-4585`). The preview reports `enrolls` (`:2231`). The CPUI shows enrollment notes. Managed steer queues with a notice (`sessions.rs:1954-1958`). Test at `:5220-5259`. | There is still no unenroll (amendment: no per-member undo). |
| C7-07 (texts and documentation) | Resolved | Desktop-directed texts (`conversation.rs:30-35`, `:47-49`, `:61-64`; `sessions.rs:1858-1862`, `:2268-2270`). `API.md` interrupt row and `SECURITY.md` stopped-flag sentence. | `notify_rejection` still says "choose a member" for plain sends (cosmetic). |
| C6-11 residue (late reply lost) | Resolved | The failure path inserts the member and pending binding, runs `repair_pending`, then starts `track_submission`, so buffered replies are applied after repair (`conversation.rs:2918-2948`). The test covers Received and Rejected after repair (`:5862-5905`). | The test has no `evidence` row, so it never exercises the route move by `reconcile_received` on a late Received (`:3127-3140`). If repair cannot run, the operation stays `dispatching` with no in-process exit (C8-03). |
| C6-04 (ledger readiness) | Resolved (residues C7-01 to C7-03 closed) | See above. | Large dirty-ledger startup and quit timings are unmeasured. |

### Earlier items still open after C7

| ID | Now | Evidence and what is still missing |
|---|---|---|
| C5-05 | Mostly (unchanged) | Only resident histories and Codex paged histories are sampled, with at most 4 expanded failed rows (`sessions.rs:513-621`). |
| C5-06 | Mostly (unchanged) | `send_inner` holds `operations` across `admit_native`'s ledger wait and its file sync (`sessions.rs:1839-1870`), so a Stop on that thread waits. The comment "Stop can pass during fsync" (`conversation.rs:1801-1802`) holds only for `settle_native`. |
| C5-07 | Mostly (unchanged) | `source=?1 OR target=?1` in `invalidate_coverage` (`conversation.rs:4404-4414`). |
| C5-09 | Mostly (declared) | Blob write and sync inside the IMMEDIATE transaction (`:342-390`, called at `:2711` and `:3826`). |
| C4-08, C4-10 | Mostly (unchanged) | `gaps` bucket (`:3496-3503`); alias guard (`:730-750`). |
| C3-06 | Mostly | ACP live instance IDs are random and non-zero (`arco-agent-acp/src/session.rs:32-50`). |
| C2-02 | Mostly | Durable `waiting` reservation, and the approval digest is revalidated after the wait (`conversation.rs:2260-2347`, `:2466-2474`). A wait can end during an in-flight drain (C8-06). |
| C2-04 | Mostly | Turn binding and alias are preferred, with fallback `a.first<=ordinal` (`:3287-3295`). C8-02 shows that the fallback can confirm an operation against an unrelated turn. |
| C2-06 | Mostly | Late proof (`:3159-3212`), late Received (`:3095-3113`), explicit choice (`:4128-4210`). `prepareResend` only restores a draft. |
| C2-14 | Mostly | `possible` means locally submitted, and `conversations.status` maps in-memory reservation states to phase names (`rpc.rs`). New detail: `hold_reason` rows are never cleared on release. After a later successful dispatch, a receipt still reports old reasons (`:4652`). At startup, a stale `pending` reason can also be copied into `hold_reason` (`:282-284`). |
| C2-17 | Mostly (unchanged) | No compaction of terminal operations. |
| C1-02 | Open major; awaiting the user's scope decision | Unchanged: a segment view in Usage only. |
| C1-03 | Mostly | Reset via `recover_ledger` (`:1676-1739`). There is no journal, and in-flight takeovers are not quiesced (C8-05). |
| C1-05 | Mostly | Polls every 200 ms for up to 23 h (`:2304-2331`). |
| C1-06, C1-09 | Mostly resolved | No regression from the C7 delta. |
| C1-08 | Open major; awaiting the user's scope decision | Unchanged. |
| C1-10 | Mostly | Reviewed access is verified before the write (`arco-agent-api/src/lib.rs:102-117`). Narrower source settings are not carried over. |
| C1-11 | Not resolved; documented; awaiting the user's scope decision | `SECURITY.md:60`. |
| C1-12, C1-14 | Mostly | `chooseRoute` and gap replacement exist. Texts are improved. Exits remain desktop-only. |
| C1-15 | Mostly | See section 7. |

### The C7 design amendment

All four points match the code:
1. Enrollment requires a positive threshold or a takeover, and there is no undo.
2. Native queue edits are immediate, and a pending reservation holds the queue on Stop (`sessions.rs:2350-2384`).
3. Membership is checked before the rollback lock, the clean exit does not wait for the open, and up to 128 pages are drained.
4. The reply receiver is kept after a failed receipt write.

The amendment is correct as far as it goes. The C6 amendment's general rule, "If a post-send write fails, retry the local transaction once", is still implemented only for the takeover record (C8-03).

## 4. New findings

### C8-01 · Major · ACP's Kiro steering branch skips the write-start signal, so `submit_once` can report a post-write failure as a proven rejection

**Where:**
- `crates/arco-agent-acp/src/session.rs:868-955`. `send()` calls `preparing_prompt()` at `:869`.
- If the adapter has a turn and `kiro_steering` is on, the branch at `:896-910` calls `session.steer(...)` at `:945-947`. `steer` (`:723-761`) writes `_session/steer` through `call_ordered`, which has a 30 s timeout (`wire.rs:214-239`).
- `writing_prompt` is called only in `submit_prompt` (`:283`).
- Classification happens in `crates/arco-core/src/service.rs:1282-1314`.

**Trigger:** a managed thread (or a takeover destination) on Kiro gets a single-text-block send. At that moment the adapter has an autonomous turn (`start_autonomous_turn`, `session.rs:1210-1229`) whose `Status(Running)` event Core has not yet processed. Core decides "idle" from its own copy of the status (`sessions.rs:1941-1972`). Then one of these happens:
- the steer times out;
- the connection closes after the write;
- the reply lacks a steering id;
- the reply is an unmapped remote error.

**Evidence (confirmed code facts):**
- `before_write()` is `prepared && !writing` (`arco-agent-api/src/lib.rs:52-56`). On the steer branch it is true even after the write.
- `submit_once` then maps every error except BadRequest, Busy and NotResumable to `AgentUnavailable` (`service.rs:1295-1302`).
- Core treats that as a proven rejection:
  - takeover: `proven_rejection` (`conversation.rs:3232-3240`), phase `rejected`, and custody deleted (`:2875-2893`);
  - plain send: `settle_native` maps any error except `DeliveryUnknown` to `rejected` (`:4060-4065`);
  - drain: `hold_queue(...,"failed")`, then re-queued at the front (`sessions.rs:2083-2090`, `:2108-2111`).

**Evidence (inference):** how often Kiro starts autonomous turns, and how long Core's status lags behind. Both are unmeasured.

**Related, minor:** Codex `send()` uses `turn/steer` whenever the adapter's `state.active` is set (`arco-agent-codex/src/session.rs:791-825`). Generic ACP steering adds the prompt to the running turn (`acp session.rs:920-923`). In both cases a managed prompt is silently folded into an existing turn. Classification stays correct there (`writing_prompt` comes first), but turn identity and accounting do not.

**Consequence:** the requirement is "never sends twice". The CPUI keeps the draft after a "rejected" result, so the user resends with a new key, and the agent may receive the same instruction twice. The design (Native contracts) says "Rejection requires proof of non-execution… ambiguous write, lost reply… maps to Unknown".

**Fix:**
- Under `SINGLE_SUBMISSION`, refuse every adapter-side steer branch with `Busy` before any write. This covers ACP Kiro, ACP generic steering and Codex `turn/steer`. Managed prompts must open their own turn.
- Or, at least, call `writing_prompt` before `_session/steer`, and treat a reply without an id as unknown.

**Verification gap:** adapter tests for a managed send during an adapter-side autonomous turn: no steer is sent, and a timed-out steer yields `DeliveryUnknown`.

### C8-02 · Major · A takeover to a destination that becomes active is queued in memory but recorded as submitted; custody is dropped and a later unrelated turn "confirms" it

**Where:**
- `resume_target` checks `ensure_idle` once (`conversation.rs:2997`), then may run `apply_option`, which can attach and resume the runtime (`:3014-3029`), then calls `send_inner(..., Queue, ..., true)` (`:3030-3037`).
- In `dispatch_content`, a managed, active thread enqueues and returns `Ok(true)` (`sessions.rs:1952-1959`). With `managed=true` there is no receipt, so no ledger operation is linked to the queued entry (`:1852-1875`).

**Trigger:** after the idle check, the destination starts work before the send. Examples: an autonomous update or an approval request emitted when `apply_option` resumes the session.

**Evidence (confirmed code facts), in order:**
1. The takeover records `possible` and moves `route.active` to the destination (`conversation.rs:2868-2873`, `:2894-2912`).
2. No adapter cloned the reply sender, so `track_submission` immediately receives `None`. `apply_reply(None)` then deletes the `pending` custody of a `possible` operation (`:3114-3122`).
3. The only copy of the prompt is now the destination's in-memory native queue. It is cleared on quit by `release(force)` (`sessions.rs:2859`), and startup deletes `pending` custody for `possible` operations (`conversation.rs:294-295`).
4. When the unrelated turn ends, `native_confirmation` matches the takeover's `awaiting` row by `a.first<=ordinal`; there is no turn binding because no adapter wrote (`:4343-4364`).
5. It then sets `confirmed`, records the approved anchors as `delivered` (`:4380-4387`), and attributes that turn's usage to the takeover.

**Evidence (inference):** how often a resumed destination becomes active within that window.

**Consequences:**
- After a restart, or a confirmed quit, the takeover message is lost even though its receipt reported submission.
- Coverage claims context was delivered before it was sent. If the queued entry is later cancelled, future handoffs omit that context.
- The handoff-bearing entry is shown in the native queue projection.

These contradict exactly-once delivery, restart recovery and the design's "Never write an intermediate phase…" and "Do not advance coverage on … scheduling".

**Fix:**
- Make takeover dispatch dispatch-now-or-fail: in the managed path, if the thread is active or the queue is non-empty under the state lock at dispatch time, return `Busy` before enqueueing. `resume_target` already restores the model on a proven rejection.
- Add a test where the destination turns active between `ensure_idle` and the send.

### C8-03 · Minor · A failed post-send settle leaves `dispatching` with no in-process exit; related ledger-failure leftovers

**Where:**
- `settle_native` has no `retry_record` and no repair (`conversation.rs:4052-4096`). Callers only log (`sessions.rs:1918`, `:2096`).
- Usage lists only `unknown` and route holds (`conversation.rs:4838-4846`).
- `check_pending_delivery` says "A managed delivery is in progress. Wait for its receipt." (`:57-60`).

**Trigger:** one ledger write failure (disk full, I/O error) after a plain managed send or drain.

**Consequence:** every managed send and every takeover in that conversation is refused until Core restarts, which turns the operation into `unknown`. The desktop has no action, and the text says to wait. Related leftovers:
- `queued_transition(None)` deletes custody and `awaiting` without checking that the phase update succeeded (`:4035-4046`).
- If the `waiting` reservation delete fails (`:2337-2345`), takeovers stay blocked with "Recover the earlier reservation in Usage". `recover_entry` and Usage accept only `recovery` rows (`:4438-4444`, `:4904-4911`).
- On the C6-11 path, a pending binding that cannot be repaired also stays `dispatching` and invisible.

**Fix:**
- Wrap `settle_native` (and the side and hold writes) in `retry_record`.
- On persistent failure, record a pending repair that converts the operation to `unknown` on the next ledger access, and show stale `dispatching` and `waiting` rows in Usage.
- Guard the deletes in `queued_transition(None)` by the updated row count.

### C8-04 · Minor · A managed send during the idle-before-drain gap holds the older queued entry with a false "admission" reason and stalls the queue

**Where:** `admit_native` inserts the new send M as `dispatching` before dispatch (`conversation.rs:3778-3800`). The `resume_queue` branch then drains inline (`sessions.rs:1961-1971`). The drain's `queued_transition(F)` hits the `one_dispatch` unique index (`:481-482`, `:4015-4021`). `hold_queue(F,"admission")` sets `queue_held` (`sessions.rs:2059-2071`).

**Trigger:** a managed thread has a queued entry F. A turn ends, and M takes `operations` before the spawned drain.

**Consequence:**
- F is held and M is queued behind it.
- Further sends get "Discard your held messages or continue on the desktop" (`:1858-1863`).
- Only the desktop's `conversations.resume` releases it.
- No loss or duplicate.

**Fix:** for managed threads, skip the inline drain (let `send_queued` run after `settle_native` makes M `queued`), or admit queued sends as `queued`.

### C8-05 · Minor · A ledger reset does not quiesce in-flight takeovers; a late takeover leaves a pending binding and an in-memory member with no SQLite row

**Where:**
- `recover_ledger` checks only `has_active_work` (`conversation.rs:1694`; `sessions.rs:443-448`). It ignores reservations and held route gates.
- A takeover between its insert and its record (for example during `apply_option`) then fails its record against the new store. The failure path adds the destination to `members` and `pending_bindings` (`conversation.rs:2918-2944`).
- `repair_dispatch` can never find the receipt (`:4690-4698`).
- `admit_native` refuses non-rows with generic busy (`:3737-3746`).
- `conversation_health` offers no reset because the store is not damaged (`:1657-1674`).

**Trigger:** reset while a takeover's dispatch is in progress (requires a store damaged mid-flight). Rare.

**Consequence:** plain sends to that destination return busy until a takeover or a positive policy re-enrolls it.

**Fix:** refuse reset while any reservation is non-zero or any route gate is held, and scope pending bindings by store ID.

### C8-06 · Minor · The reservation can fire during an in-flight managed drain, so the takeover fails instead of waiting

**Where:** `route_ready` uses `has_work` (`sessions.rs:2344-2347`, `:3282-3287`). Between `pop_front` (`:2046`) and `send_now` setting Running (`:1984-1991`), `has_work` is false while `queued_transition` waits for the ledger. `wait_for_turn` then succeeds its compare-and-swap (`conversation.rs:2308-2315`), and `prepare_route` returns "A managed delivery is in progress" (`:1901`).

**Consequence:** "reservation while a turn runs" breaks intermittently. The user must resubmit. No loss.

**Fix:** require `operations.try_lock()` at the compare-and-swap, or count an in-flight drain in `has_work`.

### C8-07 · Minor · Detach clears journaled managed queue entries without a ledger transition

**Where:** `threads.detach` calls `release(false, None)`, which calls `clear_queue` (`sessions.rs:2529-2547`, `:2859`). The ledger operations stay `queued`. They are invisible to Usage (`conversation.rs:4904-4911`) and cannot be cancelled (`sessions.rs:2119-2148` needs an in-memory entry). Their estimate stays in exposure until restart turns them into recovery holds.

**Fix:** refuse detach while managed entries are queued, or `hold_queue(..., "returned")` them first.

### Areas examined with no findings

- **Deadlocks:** every route-gate acquisition is `try_*`, so no cycle can include a route gate. No path holds one thread's `operations` while awaiting another's (`acknowledge_unknown` uses `try_lock` on the second). Ledger closures never touch `operations` or async locks.
- **Lost wake-ups:** readiness uses watch `wait_for`; reservations poll.
- **Receipt and fingerprint idempotency:** receipt lookup before the gate, the `UNIQUE` receipt, `recoverOnly`, legacy fingerprint.
- **Codex and Claude classification:** `writing_prompt` precedes every write. ACP `submit_prompt` has a correlated classification with retry disabled under `SINGLE_SUBMISSION`.
- **Late proof cannot override a newer route choice** (`evidence.checked`).
- **Startup reconciliation is idempotent** (the test runs it twice).
- **Membership:** the `state.json` and SQLite precedence after a 1.0 rewrite; the takeover-to-route-gate exclusion against plain send, setOption, rollback and side questions.
- **Stop:** priority over a waiting reservation, and pause/resume/cancel exits.
- **Approvals stay with the owning thread.**
- **Regression scan of the C7 delta (contracts, handoff, metering, performance, integration):** nothing new beyond the items above.

## 5. Reconstructed state machine

Operation kinds:
- **T** = takeover;
- **P** = plain managed send;
- **S** = side question.

Other durable state:
- route holds (`route_hold`);
- hold reasons (`hold_reason`: `admission`, `failed`, `returned`, `recovery`; `pending` copied at startup);
- custody reasons (`pending`, `admission`, `failed`, `returned`, `recovery`, `unknown`, `rejected`);
- reservation rows (`waiting`, `recovery`).

In-memory state:
- the reservation counter: 0 idle, 1 waiting, 2 paused, 3 reserved;
- the queue flags `queue_held` and `queue_stopped`.

```mermaid
stateDiagram-v2
    [*] --> dispatching: T submit (desktop) / P send (any client)
    [*] --> possible: S side question
    dispatching --> possible: record or settle Ok
    dispatching --> queued: P settle (enqueued)
    dispatching --> unknown: DeliveryUnknown / startup / repair_dispatch
    dispatching --> rejected: proven rejection / T remember_member failure
    dispatching --> cancelled: T stop before send
    dispatching --> held: drain send failed (non-unknown)
    queued --> dispatching: drain or steer (queued_transition)
    queued --> held: admission or returned / startup (custody)
    held --> dispatching: resume then drain
    queued --> cancelled: cancel or edit / startup (no custody)
    held --> cancelled: cancel / recoverEntry discard
    possible --> confirmed: ACP Received / native TurnConfirmed
    possible --> unknown: ACP Unknown
    possible --> rejected: ACP Rejected (+route_hold for T)
    unknown --> confirmed: ACP Received / late native proof
    unknown --> superseded: acknowledgeUnknown / prepareResend (desktop)
    rejected --> superseded: acknowledge of route_hold, then back to rejected
    superseded --> confirmed: late native proof (route unchanged)
    confirmed --> settled: measured counters
    S_possible: possible (S)
    possible --> settled: measured counters
```

The S rows reuse `possible`. `settle_side` moves them to `confirmed` or `rejected`.

| Transition | Trigger | Guard | Durable write | Note |
|---|---|---|---|---|
| ∅ → T `dispatching` | desktop submit | both route gates (try), reservation compare-and-swap 1→3, approval digest, idle checks, `one_dispatch`, revision and active, budgets, no route hold or reservation | operation, billing, custody `pending`, evidence, `awaiting` (if resumed), anchors, source route and member | |
| T `dispatching` → `possible`, `cancelled`, `rejected`, `unknown` | record (retried once) | phase still `dispatching` | members, segments, route active and revision; custody deleted on cancel or reject | **Unsafe (C8-02):** `possible` even when only queued |
| T `dispatching` → `unknown` | `repair_pending` | target null or equal | member, target, custody `unknown` | Can fail forever after a reset (C8-05) |
| P `dispatching` → `queued`, `possible`, `unknown`, `rejected` | `settle_native` | phase `dispatching` | turn binding | **Missing exit on failure (C8-03).** `rejected` can be wrong (C8-01) |
| `queued` or `held` → `dispatching` | drain, steer (unbound) | route active, budgets, no route hold, `one_dispatch` | `first` refreshed | **C8-04** conflict with the caller's own `dispatching` operation |
| `possible`, `unknown` → `confirmed` | ACP Received | — | delivered anchors, custody deleted | **Unsafe (pathological):** `unknown` with null target becomes `confirmed`, which frees the freeze without a route decision |
| any attributed phase → `settled` | `observe_counts` | none on phase (`:3597-3600`) | estimate = cost | Unguarded; practically reached only from `possible` or `confirmed` |
| `unknown` or route hold → `superseded` (→ `rejected`) | desktop acknowledge or resend | gates, `operations`, chosen idle and in {source, target} | route active = chosen; custody deleted or `returned`; evidence `checked` | Only exit for `unknown` and route holds |
| startup | open | — | `dispatching`→`unknown`; `queued`→`held`(+`recovery`) or `cancelled`; reserve released for `possible`/`confirmed`; reservations → `recovery` | `possible` after restart has no `awaiting` row and cannot be confirmed (by design) |

Reservation counter transitions:
- 0→1: preview or takeover starts, under the gate.
- 1→3: route ready.
- 1→2: interrupt.
- 2→1: `resume_takeover` parks journaled entries; it refuses unjournaled ones.
- any→0: guard drop on cancel, deadline (23 h), shutdown, error or completion.

Exits for user-visible states:
- recovery holds: copy or discard;
- route holds and `unknown`: acknowledge or resend draft;
- in-memory holds: resume or cancel;
- `waiting`/`recovery` reservation rows: discard (`recovery` only).

States with no in-process exit:
- `dispatching` after a failed settle (C8-03);
- a `waiting` row after a failed delete (C8-03);
- orphaned `queued` after detach (C8-07).

## 6. Lock and wait order

```mermaid
graph TD
  G[route_gate try_read or try_write: never awaited] --> R[readiness watch: indexed or ready]
  R --> O[Thread operations: awaited]
  O --> L[ledger slots: fair single permit, awaited]
  L --> C[connection std Mutex: blocking worker]
  O --> A[adapter I/O under registry guard]
  O --> H[history_edits RwLock: rollback and reload]
  C -.-> S[home state lock: repair_pending]
```

| Waiter | Holds while waiting | Bounded by |
|---|---|---|
| `send_inner`, side question, rollback | route gate (read) → readiness → `operations` → ledger permit | ledger queue length; open completes or the guard publishes |
| `acknowledge_unknown`, `choose_route` | both route gates (write) → `operations` (await; second one `try_lock`) | holders do adapter or ledger work only |
| takeover | owner and destination gates → polling up to 23 h → destination `operations` | cancel or pause, deadline, shutdown |
| `settle_native` | passes `operations` as the ordering guard, dropped after the permit | — |
| confirmation task | locks `operations` and drops it at once, then the ledger | — |
| `finish_ledger`; C6-11 repair | connection mutex without a permit (`try_lock` or blocking lock) | safe for integrity; bypasses fairness |
| `recover_ledger` | permit by `try_acquire` | refuses when busy |

**No cycles found.** Long waits:
- the takeover poll (cancellable);
- `track_submission` waiting for an ACP reply until the turn ends or the connection closes;
- Stop behind `operations` while `admit_native` waits for the ledger and syncs its file (C5-06).

## 7. Wrong or overstated claims

- **`API.md`, submit row:** "A possible receipt indicates local submission." Under C8-02 it can mean "queued at the destination".
- **`SECURITY.md`:** "Open Usage to reconcile before retrying" after a failed receipt write. Usage shows nothing while the repair has not run (C8-03).
- **C6 amendment point 4:** "If a post-send write fails, retry the local transaction once." This holds only for the takeover record (C8-03).
- **Comment at `conversation.rs:1801-1802`:** "Stop can pass during fsync." This holds only for `settle_native`, not for admission, transition or hold writes.
- **C7 response, C6-11 test:** "checks both resulting phases" is accurate, but there is no evidence row, so the route reconciliation on Received is not exercised.
- **C7 response, C7-03 test:** it tests the guard type via `catch_unwind`, not `start_ledger`, and not the damaged or `try_lock` branches. The response does call it a gate test.
- **Missing tests** for the races in C8-01, C8-02, C8-04, C8-06, for settle failure, for reset during dispatch and for detach. The C7 tests do not claim to cover these.

## 8. What the change gets right

- Layered exactly-once protection:
  - durable unique receipts;
  - `one_dispatch`;
  - `submit_once` with write-start tracing;
  - correlated ACP classification with no retry;
  - a local-only retry and repair for the takeover record.
- Uncertainty fails closed: an `unknown` operation freezes the whole conversation until an explicit desktop choice, and late proofs never override that choice.
- Lock design avoids deadlocks: try-only route gates, a fair single-permit writer, and guards dropped after the permit is acquired.
- The ledger open is unwind-safe, and the clean-exit flag lets startup skip `quick_check`.
- The C7 fixes are small, targeted and documented honestly, including stated residual gaps.

## 9. What I could not check

- **Builds, tests, clippy, rustfmt and binaries:** forbidden here. Pass counts are the implementer's records.
- **Runtime behaviour:** Kiro autonomous-turn behaviour, the delay before Core processes adapter status events, and whether real destinations become active during `apply_option`. These decide how often C8-01 and C8-02 occur.
- **Coverage gaps in my reading:**
  - the C7 version of the untracked Core file is not in the worktree, so I reviewed the relevant current sections in full;
  - handoff extraction (`conversation.rs:889-1520`) and most CPUI rendering were outside this round's focus and not re-read.
- **Environment:** large-ledger timings, read-only WAL access for the early index, real Windows interaction, paired-browser behaviour, and the effort the server actually applied.