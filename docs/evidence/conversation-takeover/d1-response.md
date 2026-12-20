# D0 to D1 change list for independent recheck

D1 reviewed D0 and requested revision. This response identifies the proposed changes for D2. It does not claim a pass. See the [revised design](../../conversation-takeover.md), [round record](design-review.md) and [verbatim review](d1-reviewer-report.md). Both reviewer files remain unchanged. D0 SHA256 was `472f6e9bf03c42f2af383aeb47a89ce1bff579e7a70ccfa4ffc7ff5429401d22`. Baseline 1.0.0 at `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. The workflow checkout had the three untracked design and review files on return. The main checkout still had 110 status entries. Compare overlapping CPUI drafts, search, settings, RPC, storage and SDK work before integration. Do not overwrite those edits.

The record reports Claude Code 2.1.346, claude-opus-5-5, max sent on 85 of 85 requests, server-applied effort unobservable. The coordinator ran xhigh and did not author the review. Current counts are one design review, zero code reviews. Preserve independent evidence for each D round until approval or D6 and for exactly six complete implementation reviews. Record model, request effort, scope, digest, findings, dispositions, fixes, regressions and remaining risks. Review again after each design revision within the limit. Verify and fix after C6 too.

## Findings and regression targets

| ID | Disposition and reason | D2 recheck |
| --- | --- | --- |
| D1-01 | Accepted. Enqueue acknowledges custody and interrupt clears the queue in sessions.rs. Appendix B gives the actor exclusive FIFO ownership, fences both drain paths, parks pre-switch entries and revokes receipts on stop. Explicit plain steer is gated. | V4, confirm recovery and stop racing migration. |
| D1-02 | Accepted. has_work excludes watchers. Keeping A attached protects descendants without blocking a switch. | V4, distinguish interrupt, detach and restart. |
| D1-03 | Accepted. Native events and overlays are per thread. Discovery now joins lookup batches, deduplicates pages and routes search, notifications, unread and drafts to one row. Only representable fields mirror to old overlays. | V1, B arriving first, crash during projection. |
| D1-04 | Accepted. service.rs options can launch a runtime. Targets read cache only with explicit preparation on miss. | V2, observe zero probes while typing. |
| D1-05 | Accepted. Native defaults differ. Compare normalized danger plus planning, read-only and access dimensions, including unknowns, before sending. | V3, plan to write and stale consent. |
| D1-06 | Accepted. [Upstream protocol](https://github.com/openai/codex/blob/rust-v0.63.0/codex-rs/protocol/src/protocol.rs) adds last to total and can overwrite totals on fill. Use verified total differences and reset on synthetic fills. | V7, 900 to 970 across two requests counts 70. |
| D1-07 | Accepted. Repeated cache reads can dominate spend. Reserve occupancy plus new blocks per expected request, then output allowance. | V7, 150k context and two simultaneous admissions. |
| D1-08 | Accepted. Structure is testable. Keep quotations, pins, edit locations, commands, exits, plans and outcomes, without semantic guesses. Bound legacy seeding. | V6, contradictory quotations and absent exits. |
| D1-09 | Chose option A. A second prompt could act independently and spend twice. One reviewed block vector preserves the body. Reject transfer if unsupported. Keep subsequent edits in evidence. | V3 and V6, inspect exact wire block boundaries. |
| D1-10 | Accepted. Appendices A–C define DTOs, event, adapters, paging, ownership, guards, errors, actor limits and schema so implementation choices can be checked. | V1, V5 and V8, key migration and stale cursors. |
| D1-11 | Accepted. Existing native operations await runtime I/O. Split managed dispatch at a fenced snapshot, use mailbox results and reserve before locking to avoid inversion. | V4, blocked agent and simultaneous control. |
| D1-12 | Accepted. Appendix B uses existing busy with scoped reasons. [API](../../API.md) and [security policy](../../../SECURITY.md) distinguish proposed managed restrictions from baseline. | V1 and V4, paired client matrix. |
| D1-13 | Accepted. Correlated refusal proves non-execution. Unknown delivery can close provisionally. Another attempt requires fresh confirmation. Read back before accepting settings. | V5, reconcile late proof once. |
| D1-14 | Chose managed-only coverage to preserve lazy enrollment. Include paired dispatches. Merge provider and model keys only with verified identity. | V7, two tools, different endpoints and unbound sends. |
| D1-15 | Accepted. Exact hello matching requires protocol 1. Negotiate locally and handle unauthorized and not_found. | V1 old host and browser. |
| D1-16 | Accepted. Existing overlay restoration makes it authoritative. save_option is the write path. | V5 crash between option and projection. |
| D1-17 | Accepted. CPUI already journals drafts. Core owns accepted snapshots only until settlement or return. | V5 failed return and newer draft. |
| D1-18 | Accepted. Bound device receipts and retain a monotone replay fence. Legacy keys need a separate capped fence. | V5 replay after eviction. |
| D1-19 | Accepted. Old State rewrites drop unknown fields. Pair a sibling marker with a store ID and block either orphan case. | V5 both missing-partner directions. |
| D1-20 | Accepted. Persist stable origin, model and options because queues outlive a catalog lookup. | V2 catalog change during wait. |
| D1-21 | Accepted. Defer other-binding creation to approved dispatch preflight. A mismatch after creation can still leave an empty session. | V3 cancel before consent and after runtime verification. |
| D1-22 | Accepted. Distinguish Codex windows, Claude rejections and optional ACP readers. Missing telemetry cannot imply exhaustion. | V4 stale quota and manual selection. |
| D1-23 | Accepted. Observe raw cache dimensions before partial sums discard missingness. | V7 zero versus absent. |
| D1-24 | Accepted with stricter proof. An unsolicited ACP update can be unrelated. Require the correlated successful prompt result. | V3 delayed result and early notification. |
| D1-25 | Accepted. Preserve wire inspection under existing local rules. Redact exports and disclose authorized raw access. | V6 inspect private and exported records separately. |
| D1-26 | Accepted. Checkout, build host and review procedure moved to this evidence file to keep the design product-focused. | Check design scope. |
| D1-27 | Accepted. release distinguishes an explicit hold decision from native resume. | Appendix A and B naming. |
| D1-28 | Chose deferred preview. Future text cannot receive informed approval in advance. | V6 changed source after review. |
| D1-29 | Accepted. Documented queue replacement, 1.0 interrupt clearing and [Claude file hints](../../agents/claude-notes.md) to match code. | Compare ThreadEvent, interrupt and Claude mapping. |

## Simplifications

| ID | Decision and reason |
| --- | --- |
| S01 | Accept segments and operation slots. Native readers already own streamed content. |
| S02 | Accept removal of the speculative private channel. No baseline capability demonstrates it. |
| S03 | Accept calibrated byte estimates. Tier sizing tolerates approximation when visibly labeled. |
| S04 | Accept no historical backfill. Policy coverage starts at activation. |
| S05 | Accept a cached client-filtered catalog. Bound the snapshot and scope overflow to an account. |
| S06 | Partial. Reviewed Send with explicit account confirmation and audit is the grant. Reject dropping source lineage because replies can repeat imported material. |
| S07 | Accept Core custody only for accepted work. CPUI retains draft ownership. |
| S08 | Accept contributions and checkpoints. Keep reservations durable across loss of provisional samples. |
| S09 | Accept dispatch-time destination creation. Declined review should not create a session. |
| S10 | Partial. Collapse route and conversation revision and drop the lease. Keep native generation, event sequence and policy version because their changes are independent. |
| S11 | Partial. Keep compact positions and ranges. Missing, excluded and edited spans still need representation and digest to avoid silent gaps or repeats. |
| S12 | Partial. Derive extracts and display rollups asynchronously. Keep admission spend and checkpoints durable with reservations to avoid oversubscription after a crash. |
| S13 | Accept Rust-only local DTOs. Paired clients cannot invoke this feature. |
| S14 | Accept a single reviewed submission. Separate visible blocks avoid an autonomous first turn. |

## Open checks

D2 should recheck every row and inspect interactions between queue return and receipt expiry, bound legacy permissions, option recovery, consent, meter resets and cross-account echoes. Installed runtime support for multiple text blocks, effective settings, UUID persistence, ACP prompt results, Claude counter scopes and reliable fill detection remains unverified. A missing database plus missing marker cannot be distinguished from a fresh home. A non-idempotent agent may leave ambiguous delivery. No build, test, agent launch or benchmark was performed in this design revision.

Before each later remote compilation, test or comparison reread the current remote-vm skill, follow machine selection, recheck and record NAS identity, topology, load and decision. Build only on NAS. Execute Windows binaries on Windows. Keep the integration fingerprint constant across comparison pairs. Use the design's measurement and acceptance plan. Keep evidence sanitized and separate simulated results from native operation.
