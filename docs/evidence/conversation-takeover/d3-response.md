# D2 to D3 change list for independent recheck

The third independent design review requested revision. It found no blockers and considered earlier major and blocking findings resolved. One new major and nine minor issues remain subject to D4 recheck. This response records design decisions, without claiming a review pass.

| Evidence | Revision |
| --- | --- |
| Code | 1.0.0 at `d47a1dc2852aa2d6fee03e96546c2f3b40294087` |
| Input | D2, 482 lines, SHA256 `e41a158cd6f1fc6271f3fc77a5e182a7e766fb0a77ad8195829af842077ca6f0` |
| Output | [Design D3](../../conversation-takeover.md), 550 lines, SHA256 `2764070273a29e226e8c7fa145a1bceb28754e51eac20a65b719c9a711b88cc7` |
| Earlier work | [D1 response](d1-response.md) and [D2 response](d2-response.md) |
| Independent evidence | [Round record](design-review.md) and [D3 verbatim report](d3-reviewer-report.md) |

The record identifies Claude Code 2.1.346 and claude-opus-5-5 across 199 model fields. All 68 requests sent max effort. The server-applied effort remains unobservable. The xhigh coordinator checked references. Counts remain three design reviews and zero implementation reviews.

## Findings

| ID | Decision and basis | D4 recheck |
| --- | --- | --- |
| D3-01 | Accepted. ACP session.rs uses a live instance counter and zero for replay. Devin and Antigravity mark store_ids. Core ordinals are list indexes. The durable position now combines binding, epoch and one-based native user turn, with a versioned message digest and optional stable key. It drives checkpoints, coverage, sections, extract keys and segment fallback. | Completes the proposed fix for D2-08. See Durable native positions, Appendices A and C, V1 and V6. Restart between ACP returns, rebuild both stores, repeat identical prompts and verify a changed digest invalidates the old epoch without replay. |
| D3-02 | Accepted. The current adapter reports stop reasons, which cannot distinguish delivery. The ACP error table separates clean refusal, cancellation with observed updates and ambiguous errors. Uncorrelated parse errors remain unknown. | V3 and V5. Exercise all listed codes before and after updates, correlation loss and disabled auth retry. |
| D3-03 | Accepted. Runtime generation spans successive turns. Capture a separate running turn identity at ingress, check before interrupt and fence successor dispatch. Reject unsafe untargeted stops. | Completes the proposed fix for D2-10. V4 delayed stop after T1, autonomous successor and same-turn steer. |
| D3-04 | Accepted with narrower control rights. Keep shared visibility of ordinary messages. Only the submitting device or desktop can mutate them. Another paired device cannot discard the user's work. Hide handoff entries even after approval. Explain held order and head-only steering in the [API](../../API.md). | V4 two devices, opaque blocked head, own held discard, unauthorized edit and no handoff content in paired queues. |
| D3-05 | Accepted. sessions.rs publishes summaries and completion separately from index requests. Guard all three, discovery, reads, lookup and search through confirmation. Updated the [security policy](../../../SECURITY.md) for desktop-only candidate approvals. | V1 and V3 delayed summary batch, completion before ACP proof, guessed IDs, candidate rejection and exactly one post-confirmation notification. |
| D3-06 | Accepted. editable_history checks native work only. First bind gates rollback, rewindFiles and setOption, and rechecks history and option fingerprints. | V4 race all three against migration. Check no binding commits over a stale history. |
| D3-07 | Accepted. A folded steer reserves only incremental input, overhead and extra output. Group it with the owner once. A side question uses its own context with one request. | V7 150k context with a 300-token increment, refused steer, queue fallback and owner settling first. |
| D3-08 | Accepted all seven. Intern provenance sets by change point, specify an external atomic reset journal, index complete request counts, tag provisional costs by attempt, wire canSteer to threads.steerQueued, ignore 1.0 outboxes for managed recovery and list CPUI integration files. | Appendices A–C and V1, V4, V5, V7. Check request sampling, provisional merge and a clean upgrade with native recovery records. |
| D3-09 | Accepted. Explicit sendAgain closes unknown as possible and links one new operation. Block dependents with routeConfirmationRequired. Active setOption returns busy until earlier work clears, so it cannot invalidate that work or run unexpectedly later. | V4 and V5 duplicate sendAgain RPC, dependent held entries, late proof and option change behind a queue. |
| D3-10 | Accepted as a documentation fix. The 1.0 guard clears the steering flag and removal occurs only on success. The method catalogue warns that uncertain steer delivery can drain again. Managed uncertain steers enter unknown. | Compare native sessions.rs steer_queued and drain_queue. Changing legacy runtime behavior remains outside this revision. |

## Simplifications

| ID | Decision and reason |
| --- | --- |
| S01 | Accept. Keep a verified backup for schema migration and explicitly confirmed Reset. Drop scheduled backups and general Restore. Native histories survive reset, but logical receipts, policies and costs can be lost. State this risk before confirmation. |
| S02 | Accept. Close stale connections and preserve credentials in state.json. New pairing would not recover old delivery evidence. |
| S03 | Decline the boot-ID optimization for 1.1. A reliable negative result also needs proof of uninterrupted store continuity, including recovery from an older filesystem snapshot. A boot change alone cannot prove that condition. Keep missing receipts unknown and prohibit replay. |
| S04 | Accept explicit Continue all for eligible recovery holds only. Decline automatic continuation because user intent may have changed during downtime. Recheck each head and stop at the first exception. |
| S05 | Accept. Deduplicate source tuples into immutable sets and reference them only from transfer change points in a binding epoch. Preserve each grant's audit snapshot independently. |
| S06 | Accept separate V8 image measurements. Defer an inline threshold until matched samples justify a second storage path. The design counts file preparation separately from the single pre-write transaction. |

## Residual risks

A partial or lossy native history can prevent digest verification. Keep gaps visible and require review. An untargeted runtime with autonomous turns can make a delayed stop unsafe. A reset cannot recreate lost logical accounting or delivery proofs. No measured latency claim follows from the transaction design.

This revision checked repository evidence and documents only. No build, test, agent launch, remote access or benchmark was performed. Preserve the [review and verification procedure](d1-response.md) for later stages.
