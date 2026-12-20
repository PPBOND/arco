# D3 to D4 change list for independent recheck

The fourth independent review requested revision. It reported no blockers, one remaining major issue from D3-01 and six minor findings. This response describes the proposed corrections for D5. It does not award a pass or count another review.

| Evidence | Revision |
| --- | --- |
| Code baseline | 1.0.0 at `d47a1dc2852aa2d6fee03e96546c2f3b40294087` |
| Reviewed design | D3, 550 lines, SHA256 `2764070273a29e226e8c7fa145a1bceb28754e51eac20a65b719c9a711b88cc7` |
| Revised design | [D4](../../conversation-takeover.md), 615 lines, SHA256 `95c15116c8ff9864769bf762388d860965034dc74dfeb2c3e7bf2c5a6e816532` |
| Earlier response | [D3 response](d3-response.md) |
| Independent evidence | [D1–D4 record](design-review.md) and [D4 verbatim report](d4-reviewer-report.md) |

The record identifies Claude Code 2.1.346 and claude-opus-5-5 across 183 model fields. All 60 requests sent max effort. Server-applied effort remains unobservable. The xhigh coordinator checked citations. Counts remain four design reviews and zero implementation reviews. The recorded review rule requires closure of all blocking and major findings, with explicit justification for accepted trade-offs. Minor findings alone do not block approval.

## Findings and checks for D5

| ID | Decision and basis | Recheck |
| --- | --- | --- |
| D4-01 | Accepted. D3 conflated the submitted blocks with what native history retains. ACP session.rs merges chunks and ID-less prompts, mapping.rs resolves relative files against cwd, Claude prompt_blocks drops File and its UUID echo can be ignored. Codex supplies a native echo. The design now separates request digest, reader-specific identity and stored UTF-8 import ranges. It requires conformance before trusting digest mismatches, positive rewrite evidence and idempotent epoch changes. | D3-01, Stored forms and verification, Reopening, Appendix C and V6. Check both readers and live settlement against the same stored projection. Run the restart matrix below. |
| D4-02 | Accepted. Core set_option has no unconditional idle guard. Permit supported mid-turn changes when earlier work does not conflict. Prioritize verified access reductions even with queued work. Never silently restore wider settings. | V4, [API](../../API.md) and [security](../../../SECURITY.md). Check a native refusal leaves the actual permission mode visible and dispatch paused. |
| D4-03 | Accepted. Stop between turns now holds runnable entries even without a running turn. The stop and dispatch decisions serialize. A captured old turn cannot target its successor. A legacy request arriving after the next turn starts targets that next turn. | V4 before, during and after the dispatch transaction, including stale stops and idle holds. |
| D4-04 | Accepted. Reuse the longest verified prefix on both sides of coverage. Preserve delivery-turn evidence, source restrictions, label revisions and grant dependencies. A fork inherits mapped provenance through the fork point. Unknown lineage blocks export. | V6 rollback after a summary, fork across accounts, revoke a parent grant, verify denial and no second billing. |
| D4-05 | Accepted. The disposable extract database cannot own user decisions. Add context_label, label read and change methods, destination and global scopes, evidence identity, revision, actor and audit references. Exclusions take priority. | V6 restart and rebuild, then select a second destination and race a stale label update. |
| D4-06 | Accepted. Only a newly created takeover destination is provisional for visibility. A first binding follows existing native visibility and approval rules even with automatic policy enrollment. | V1 and V3 paired first-turn approval versus an unconfirmed ACP takeover. |
| D4-07 | Accepted all seven contract clarifications below. | Appendices A–C, V4 and V5. |

### D4-07 details

1. Hold reasons form a sorted unique set in storage and the DTO. An individual release cannot erase other reasons.
2. The first-bind history fingerprint is history_since, current item count and final native key or explicit absence within the same runtime generation. It protects an in-memory snapshot only.
3. Late proof adds historical transfer coverage once and updates caches for the verified epochs. Unmapped spans stay pending. Newer routes and grants remain untouched.
4. Continue all covers only plain recovery holds. Each routeConfirmationRequired hold needs its own target decision.
5. The contiguous checkpoint includes acknowledged summaries and verbatim spans. Excluded, missing and unverified spans cannot bridge gaps. Higher fidelity still requires checking each range.
6. Replace “unbound reservation” with a scheduled operation lacking a destination binding. Size the complete projected queue against the applicable transport limit including the 32 MiB server ceiling and serialization overhead.
7. Include options.rs, user_message.rs and side_questions.rs in the CPUI integration list.

## Simplifications

| ID | Decision and reason |
| --- | --- |
| S01 | Partially accept. Prefer verified native keys for Claude and Codex and skip unnecessary attachment hashing. Keep versioned stored forms for keyless or unstable readers and imported ranges. A key missing from one partial page cannot establish deletion. |
| S02 | Partially accept. Put all managed data in one directory and quarantine it with one same-volume rename. Keep the small external reset journal because a crash between rename and publishing the replacement must remain distinguishable from first use. |
| S03 | Accept the transactional cache option. Compute both high-water marks from authoritative evidence on updates and rebuild on drift. This avoids scanning a growing history on each switch. |
| S04 | Accept. First starts retain existing visibility. Ordinary supported option changes need no idle barrier when no older work conflicts. |

## Restart matrix and limits

Compare one text block, two adjacent submitted blocks, a typed file reference plus hint, replay-preserved image bytes, missing image data, ACP relative paths, Unicode boundaries, split chunks and consecutive messages with no IDs. Preserve the body exactly and exclude only the proven handoff range. Intact certified histories must preserve epoch and coverage. Uncertified differences must preserve prior evidence and mark the affected range unverified. Only proven changes advance the epoch. Verify that the same rewrite cannot advance it again on a later reopen.

The implementation still needs reader-specific conformance evidence. Native replay can be lossy, and permission changes can be rejected by an installed runtime. This revision used static source and document checks only. No build, test, agent launch, remote access or benchmark was performed. The [review and host procedure](d1-response.md) remains applicable.
