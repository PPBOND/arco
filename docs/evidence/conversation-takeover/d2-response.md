# D1 to D2 change list for independent recheck

The second independent review requested revision. No blocking finding remained. D1-10 was partial, alongside seven new major and twelve new minor findings. This is the author's response for D3, with no new verdict.

| Evidence | Revision |
| --- | --- |
| Code | 1.0.0 at `d47a1dc2852aa2d6fee03e96546c2f3b40294087` |
| Input | Design D1, 376 lines, SHA256 `7298c57bc2d19ad1e2dfea0be929ea8ea8c6aed76065fae439240615f034c44e` |
| Output | [Design D2](../../conversation-takeover.md), 482 lines, SHA256 `e41a158cd6f1fc6271f3fc77a5e182a7e766fb0a77ad8195829af842077ca6f0` |
| Previous changes | [D1 response](d1-response.md) |
| Review | [D1 and D2 record](design-review.md) and [D2 verbatim report](d2-reviewer-report.md) |

The record identifies the independent D2 reviewer as Claude Code 2.1.346, claude-opus-5-5. All 77 requests sent max effort. The server-applied effort is unobservable. The xhigh coordinator verified references. Counts remain two design reviews and zero implementation reviews. The six partial D1 findings carry forward into the rechecks below. Preserve earlier review files and use a fresh digest for each subsequent review.

## Changes and regression checks

| ID | Decision and evidence | D3 recheck |
| --- | --- | --- |
| D2-01 | Accepted. ACP session.rs submit_prompt retries -32000 and complete_prompt processes the final result. The managed path disables resubmission, opens a provisional segment, and tracks session updates as evidence against non-execution. A successful cancelled result still settles. A lost reply defaults to explicit continuation without resending. | D1-24, adapter contract and V3/V5. Check permission before result, error after edits, cancellation and mid-turn crash. |
| D2-02 | Accepted. Concurrent local clients share an identity. Store random message IDs with operations and no device ordering or receipt eviction. Store ID only invalidates work across recovery. | D1-18, Appendix B and V5. Commit Y before X and replay both after restart. |
| D2-03 | Accepted. Native cancel_queued currently takes the state lock directly. Every mutation needs a membership permit. Recompare ordered IDs, digests and mutation state under operations and hold exclusive admission through commit. | D1-01, Appendix B and V4. Race both sides of snapshot and commit with edit, cancel, drain and steer. |
| D2-04 | Accepted with visibility boundaries. Native queue snapshots and broadcasts share identical stable entries and holds per authorized thread. Desktop queued returns role-tagged content. Legacy sends with known holds fail busy before custody. Later holds remain visible. | D1-01, D1-10 and D1-12. V4 with two subscribers, queue sequence, returned receipt and private handoff. |
| D2-05 | Accepted. An initializing marker can safely retry empty creation. A committed mismatch enters local recovery. Add verified rotating backups and explicit journaled restore or reset, invalidating old submissions and preserving native data. | D1-19, storage and V5. Crash at each publication boundary and recover without a backup. |
| D2-06 | Accepted. One phase enum and guarded table now cover mismatch, compensation, predecessor and policy holds, supersession, late evidence, return, compaction and restart of every phase. Persist before-images for any option mutation. | D1-10, Appendix B and V5. Check failed restore, possible followed by late proof, restart during transient preparation and draft acknowledgement loss. |
| D2-07 | Accepted. Add configuration, audit, grant and source records, revocation, policy listing, membership and queue RPCs, typed markers, amounts and opaque paging. Core stamps native evidence. Extracts use a disposable database. | D1-10, appendices A–C. Verify a closed conversation receives membership only, opening mid-stream reports native baselines and revocation beats a pending dispatch. |
| D2-08 | Accepted. sessions.rs derives ordinals from current indexes. Persist native key bounds and resolve each snapshot afresh. | V1 re-materialization and missing anchors. |
| D2-09 | Accepted. A new ineligible explicit steer queues with notice in the absence of a conflicting switch. Existing steerQueued remains busy if ineligible. | D1-01 and D1-12. V4 ensure fallback keeps order. |
| D2-10 | Accepted. Legacy interrupt supplies a thread ID only. Capture generation at RPC entry and compare again before interrupt. | V4 delayed stop cannot affect successor. |
| D2-11 | Accepted. Separate local membership and conversation events from exported ServerEvent, each with independent counters. | V1 closed conversations, independent gaps and unchanged browser bindings. |
| D2-12 | Accepted. catalogue.rs reads per-device unreadCompleted. No unread field or read acknowledgement in Core overlays. | V1 two devices read independently. |
| D2-13 | Accepted. Hide unused newly created candidates before native publication. Preserve access to real provisional work through the marker. | V1 and V3 paired list, search and aborted preflight. |
| D2-14 | Accepted. Include draft and attachment sizes, labeled source coverage and uncertainty. Preserve roles on draft return. Require revision on explicit route changes only for submit. | V2 plain submit after confirmation, stale explicit target, attachments and restored body. |
| D2-15 | Accepted. Sync content-addressed files before custody. Reference them by hash, with staging and backup pins. | V5 and V6 crash between sync and commit, damaged blob and garbage collection. |
| D2-16 | Accepted. A private timestamp and digest supply catalog age without modifying AgentOptionsResult. | V2 unknown age on cache mismatch. |
| D2-17 | Accepted. The membership gate is distinct from agent Registry. Enter the latter outside operations. Attach and release honor in-flight writes. | V4 slow submit, simultaneous attach, idle release and stop. |
| D2-18 | Accepted. A dedicated panel, badge and privacy-safe notification let the user review a deferred switch without losing newer input. | V2 background review and duplicate notification suppression. |
| D2-19 | Accepted. [API catalogue](../../API.md) now documents steerQueued and cancelQueued against server/rpc.rs and sessions.rs. [Security boundaries](../../../SECURITY.md) clarify native queue visibility and recovery. | Compare absent entry, busy and successful outcomes separately. |

## Simplifications

| ID | Decision and reason |
| --- | --- |
| S01 | Accept history-lifetime receipts. Indexed storage grows with history, avoiding the device race and arbitrary renewal cliff. |
| S02 | Accept transient waiting and preparation plus one pre-write transaction for the eligible idle path. Preserve the durable dispatch fence and before-images. Measure commit count, flush cost and visible latency separately. |
| S03 | Accept 1.0 visibility for each native queue. Never expose private review drafts, multi-role returns or another member's pending content. |
| S04 | Accept removal of the fixed source-account limit. Deduplicate and page origin records. Missing provenance still blocks export. |
| S05 | Accept conversation revision for layout and binding epoch for continuity. Counter resets remain independent because usage can reset without rewriting history. |
| S06 | Accept a health-only capability probe with store identity and backup status. Keep the shared hello version unchanged. |
| S07 | Accept automatic enrollment of new CPUI starts during model policies. Show the covered share of visible root conversations and measurement completeness. A token percentage for unmeasured threads would be misleading. |

## Remaining verification

The [original review procedure and host constraints](d1-response.md) remain applicable. This revision only checked documents, baseline code references and consistency. No build, test, agent launch, NAS access or runtime measurement was performed. The next review should check legacy visibility against privacy, failure after a partial ACP turn, receipt growth, snapshot stability, recovery of missing files and the one-transaction preconditions. Installed multi-block behavior, prompt identifiers, quota signals, counter resets, native UI behavior and performance still require evidence during implementation.
