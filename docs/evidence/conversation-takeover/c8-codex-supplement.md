# C8 supplemental code review

**Changes required.** Seven additional major findings and four minor findings. This is a second look at the C8 input after workflow re-entry. Keep the counter at **8/12**. The [original report](c8-reviewer-report.md) and [round ledger](code-review.md#c8) already record the first C8 review. C9 needs a new implementation handoff.

## Evidence and scope

The user changed reviewers on re-entry and asked Codex to review directly. Kettu reported Codex model `gpt-6.3-astra` and effort `xhigh` for this session. Server-side effort is unobservable. No new Claude session or other reviewer was launched. I saw the prior findings before tracing the code. This report makes no claim of a second blind review.

I verified the branch, base `d47a1dc2852aa2d6fee03e96546c2f3b40294087`, all 84 tracked paths (+7578/−1146) in the change inventory and the SHA-256 fingerprints against the [C7 handoff](c7-response.md) and C8 record. The implementation session reported work on a separate copy. No changes from that copy are assessed here.

| Input | SHA-256 |
| --- | --- |
| Tracked binary diff | `bab6f0e68ad593b54ba9180230a08aed42f865646b1ee1460bfd109d655cb8c7` |
| Core conversation module | `b76b6ec240323fb911adfdc3f004c7eebcc5c5dfa42e6d6198db9472fb9795e2` |
| Protocol conversation module | `8960d7d31278e3e9c7f6ccf1a6d813ee6f2f4e27d5df2432136528d0569db359` |
| SDK format patch | `72905ccea48a551e6131867eb1c935cddc2ea77398dbd30690a946f199580564` |
| CPUI test formatting | `0ede1c6e4cdc242b6de97d202f3bf965aabdf079000d2e08b3c5fb72e0488ef5` |
| [Design with amendments](../../conversation-takeover.md) | `044bcfe2546c1c7021b17ca135b334ef5cb6f90d02feaf79f09778afe513427f` |
| Original C8 report | `8cee9c1bf2166d2cedfee734703decdd2015b125046f5ae25741ade317eda2fb` |

Static review on Windows with PowerShell 7.7.1. The detailed traces cover the CPUI composer, persistence, recovery, desktop RPCs, Core routing and ledger, native adapters, context extraction and budget accounting. I also screened the remaining changes for compatibility, including startup and shutdown, history, storage, protocol and SDK glue. I found no additional issue with the desktop-only guards on the conversation methods or the defaults for old state files. I did not compile, run tests, invoke agents, contact a remote host or measure performance. The interleavings below describe possible schedules. Reproduction and frequency remain unverified.

## Additional findings

Paths are relative to the repository. The tests below are requested regressions.

### C8-S01 · Major · Restart breaks receipt lookup for text submissions

- **Trigger.** Save a pending takeover, let Core accept it, lose the reply and restart CPUI. Choose Check delivery.
- **Evidence.** `apps/windows-cpui/src/drafts.rs:937-962,1450-1496` defers the RPC until the draft is saved but strips every text block from both kinds of saved attempt. At `:1210-1224` it restores the draft text separately. `apps/windows-cpui/src/application.rs:3067-3113,3303-3338` sets recoverOnly without rebuilding content. `crates/arco-core/src/conversation.rs:2372-2397,2425-2458` rejects an empty array before lookup or a different content hash for mixed blocks. The bad-request path at `application.rs:2604-2608` drops the recovery key, increasing the risk of a manual duplicate.
- **Fix and gap.** Preserve the exact ordered request for takeover recovery, including replies and review text, or add a narrowly scoped receipt lookup that cannot send. Preserve unresolved keys on lookup errors. Round-trip a real saved file through a fresh client with text alone and mixed UTF-8, file and image blocks. Check the original receipt, newer draft and exactly one provider call.

### C8-S02 · Major · An unsent draft loses its chosen destination across restart

- **Trigger.** Select B using @ in an existing A thread. Save a nonempty draft and restart before submitting, including while previewing. Press Send on the restored draft.
- **Evidence.** `apps/windows-cpui/src/completions.rs:423-428,751-774` replaces the query with an empty string and keeps the target in the routes map. `apps/windows-cpui/src/drafts.rs:154-173,1197-1225,1410-1434` persists neither this selection nor a requirement to reselect. There is no pending send yet. Without a route, `apps/windows-cpui/src/application.rs:2960-3002` issues threads.send to A. Restart alone does not send anything.
- **Fix and gap.** Save the selection with the draft revision and require fresh availability checks and approval. If restoration fails, block sending until the user selects a destination or explicitly removes it. Test a restart with B available, removed and signed into a different account. Assert zero sends to A until explicitly chosen.

### C8-S03 · Major · A queued message can use a different model and budget

- **Trigger.** Queue a managed message under model A, Stop and let the turn end. Change the live Codex model through threads.setOption to B with one token of budget left, then resume the held queue.
- **Evidence.** `crates/arco-core/src/sessions.rs:2393-2435` checks before acquiring the operations lock. `crates/arco-core/src/conversation.rs:54-67,3642-3694` ignores queued and held entries and checks just one token when idle. The saved operation retains A (`:3770-3794`). Dispatch reprices its size but checks the stored model (`:3978-4019`). `sessions.rs:2052-2081,2314-2335` sends through the current session. `crates/arco-agent-codex/src/session.rs:826-828,860-918` updates native settings and starts the next turn without pinning A.
- **Fix and gap.** Serialize option admission with mutation, reject conflicting changes behind earlier work and compare the effective model with the stored one at dispatch. Explicit retargeting must move the reserve atomically. Race two clients, including a change during admission, and verify the receiving model and both budget totals.

### C8-S04 · Major · A late ACP unknown can be lost during another admission

- **Trigger.** An ACP request A is possible. While A runs, a managed follow-up B commits its dispatching row. A now gets an ambiguous reply, such as an unobserved cancellation. Let the reply writer run before B settles as queued.
- **Evidence.** `crates/arco-agent-acp/src/session.rs:114-123,288-327,634-664,702-720` sends the classification and publishes completion separately. `crates/arco-core/src/conversation.rs:3778-3794,4059-4085` first reserves dispatching even for B. The unique index at `:481-482` allows only one dispatching or unknown row per root. Updating A from possible to unknown at `:3088-3093` conflicts. The one-shot listener at `:3852-3896` logs the rollback and loses the reply. When B leaves dispatching, A remains possible and no unknown barrier protects it. The status listener schedules draining independently at `crates/arco-core/src/sessions.rs:1506-1509`.
- **Fix and gap.** Record receipt uncertainty independently of the single writer admission slot and block dependent dispatch until correlated disposition is durably applied. Use barriers around B admission and settlement, test both writer orders and restart, and verify that B cannot run through unresolved A. A retry racing another dispatch is insufficient.

### C8-S05 · Major · CPUI treats an unknown or rejected receipt as success

- **Trigger.** A correlated result changes the phase before the submit RPC reads the receipt, or that lookup fails after the native call succeeds.
- **Evidence.** `crates/arco-core/src/server/rpc.rs:586-594` fetches the receipt after takeover returns. `crates/arco-core/src/conversation.rs:2959-2991,4649-4684` starts reply tracking before returning and supplies an unknown phase on a lookup failure. `apps/windows-cpui/src/application.rs:1484-1495,1941-1982` validates only a nonempty thread ID, clears draft, attachments, recovery and selection, then opens the destination. It ignores the operation ID and phase in `crates/arco-proto/src/conversation.rs:101-114`.
- **Fix and gap.** Deserialize the complete receipt and validate its key. Handle unknown through recovery, rejection through an editable draft, and possible as provisional. Exercise every phase, a mismatched key and missing op with a valid thread. Preserve newer edits and prevent implicit resubmission.

### C8-S06 · Major · Codex start hides a conflicting model response

- **Trigger.** A fresh managed Codex destination returns an explicit model different from the approved model.
- **Evidence.** `crates/arco-agent-codex/src/catalog.rs:313-324` puts the model on thread/start. `crates/arco-agent-codex/src/session.rs:220-231` prefers the request when the reply names another model. `crates/arco-agent-codex/src/lib.rs:379-396` checks access and proceeds to turn/start, which has no model override for this request (`session.rs:271-283`). The existing fake server at `crates/arco-agent-codex/tests/fake_app_server.rs:161-174` illustrates a request for alternative and a response naming fixture. That fixture does not establish live provider behavior.
- **Fix and gap.** Check the effective model before sending content on managed starts. Accept only verified equivalent aliases or seek renewed approval. Add a managed mismatch fixture that observes zero turn/start calls and an unchanged source route, plus a matching case and a legacy start regression.

### C8-S07 · Major · Side-question timeouts erase provisional costs

- **Trigger.** A managed Claude side question is written, but the reply is lost or times out.
- **Evidence.** `crates/arco-agent-claude/src/session.rs:330-350,800-805` writes before waiting. `crates/arco-core/src/service.rs:1295-1313` can return DeliveryUnknown. `crates/arco-core/src/sessions.rs:2705-2713` passes only is_ok to settlement. `crates/arco-core/src/conversation.rs:3899-3908,494-501` marks all errors rejected and removes the entire estimate and reserve from both budgets even if the provider ran the request.
- **Fix and gap.** Pass the disposition through settlement. Remove charges only on proven rejection, otherwise retain a marked provisional cost with an explicit reconciliation path. Test before-write failure, post-write disconnect, timeout and success against both limits and reset.

### C8-S08 · Minor · Typed /btw bypasses the destination chip

- **Trigger.** In a side-question-capable source without a native btw command, select B and type or paste /btw followed by text.
- **Evidence.** `apps/windows-cpui/src/completions.rs:363-371` hides the built-in suggestion when a route exists. `apps/windows-cpui/src/application.rs:2887-2890,2960-2984` still invokes the source side command first. `apps/windows-cpui/src/side_questions.rs:19-36,53-55,68-95` sends to the selected source and clears the draft. The design excludes side commands from takeover, but this conflicting selection gets no warning.
- **Fix and gap.** Require an explicit choice to use the source side panel or cancel this command. Test typed and pasted input, a destination-native btw command, and normal source-only use.

### C8-S09 · Minor · Attachment capability checks follow the source

- **Trigger.** Select an image-capable destination from a text-only member, then paste or drop an image.
- **Evidence.** `apps/windows-cpui/src/chat.rs:3774-3825` resolves the source agent, turns a dropped image into a path hint or refuses a paste. `apps/windows-cpui/src/application.rs:2856-2867` also checks the source before preview. The Core target check at `crates/arco-core/src/conversation.rs:2566-2572` cannot restore the missing bytes.
- **Fix and gap.** Resolve attachment capability from the selected destination, revalidate on target changes and preserve existing blocks. Test paste, drop and delayed file reads in both capability directions.

### C8-S10 · Minor · Same-provider duplicate names are indistinguishable

- **Trigger.** Two model IDs share a display label, provider and account.
- **Evidence.** `crates/arco-core/src/conversation.rs:1547-1567` retains distinct IDs. `apps/windows-cpui/src/completions.rs:412-428,604-624,1221-1223` searches IDs but displays the identical label and provider/account detail, including in the tooltip and confirmation.
- **Fix and gap.** Show stable model IDs on collisions and include the option ID if needed. Test keyboard and mouse selection with duplicate labels, narrow width and two accounts.

### C8-S11 · Minor · Recovery can remove user text shaped like a handoff

- **Trigger.** A plain queued message quotes a valid handoff envelope followed by the user's own text in the same block. Recover it after restart.
- **Evidence.** `crates/arco-core/src/conversation.rs:4446-4476` returns blocks without provenance. `crates/arco-proto/src/conversation.rs:272-285` accepts a nonempty suffix, but `apps/windows-cpui/src/application.rs:3021-3046` moves the entire first block to reference context and drops it from the editable body. Even a plain message with no generated context can match.
- **Fix and gap.** Carry verified origin and byte range from custody. Remove only the authenticated generated prefix and preserve every user byte. Round-trip a literal envelope, a merged prefix with suffix, and separate generated and user blocks.

## Recheck and return

I found the C7 fixes in the reviewed snapshot. Core drains incremental vacuum, checks membership before the rollback lock and skips an unfinished open at shutdown (`conversation.rs:97-118,1571-1648`, `sessions.rs:2554-2563`). Native queue edits use the immediate path (`sessions.rs:2125-2134`). Both SDK guides describe rollback. Empty policy admission returns early, first enrollment is disclosed and steering gets a queue notice (`conversation.rs:4579-4585`, `completions.rs:1240-1243`, `sessions.rs:1952-1958`). The C6-11 fallback listens after pending repair (`conversation.rs:2918-2948`). S04 covers a different timing window.

All seven [original C8 findings](c8-reviewer-report.md) still apply on this input. The Kiro branch bypasses the normal write marker and a resumed takeover can still enqueue (`crates/arco-agent-acp/src/session.rs:283,896-946`, `conversation.rs:2994-3058`, `sessions.rs:1952-1970`). The failed settlement, inline drain conflict, reset gap, early reservation and detach cleanup paths remain at `sessions.rs:1918,1964-1970,2046-2062,2344-2347,2859` and `conversation.rs:1694-1730,2308-2314`.

Return to implementation for C8-01 through C8-07 and C8-S01 through C8-S11. Keep C1-02, C1-08 and C1-11 in 1.1.0 acceptance scope. This snapshot still pages a single segment, can skip cold non-Codex history and publishes a new destination before confirmation (`conversation.rs:4212-4248`, `sessions.rs:539-567,907-917`). Recheck the revised implementation in C9 with emphasis on context accuracy and permission isolation. Keep performance comparisons, native CLI and Windows interaction and installer checks separate from these static results.
