# Arco 1.1.0 design for conversation takeover, handoff and token budgets

> Paired devices now have the same access as the desktop. The restrictions that this design puts on them, such as desktop-only destinations and queue ownership, no longer apply.

Revision D4 following independent review of D3. Proposed behavior unless explicitly labeled as baseline.

## Scope and baseline

The root workspace and [Windows CPUI](../apps/windows-cpui/Cargo.toml) both report 1.0.0 at `d47a1dc2852aa2d6fee03e96546c2f3b40294087`.

One local conversation keeps its identity across installed Codex, Claude Code and capable ACP sessions. A selected model takes over on confirmed native acceptance and remains selected until another explicit change. A return resumes the original native history where possible. Provide local, inspectable continuity and per-turn, conversation and model token accounting. Implement domain logic in Rust only. The Windows CPUI is the new entry point. Keep paired clients compatible. Exclude bot group chat, relays, runtime installation, automatic quota failover and publishing.

### Existing path and constraints

1. [Completions](../apps/windows-cpui/src/completions.rs) already recognizes file and agent mentions. [Conversation::send_draft_in and recovery](../apps/windows-cpui/src/application.rs) assemble text, replies, review selections and attachments, then issue `threads.start` or `threads.send` via the [backend](../apps/windows-cpui/src/backend.rs).
2. [RPC](../crates/arco-core/src/server/rpc.rs) scopes send keys to a device and thread. [Sessions](../crates/arco-core/src/sessions.rs) can steer or queue, then call `Session::send`. Events update the native state and reach CPUI via sequenced thread events. [API](API.md) documents bounded in-memory receipts, `recoverOnly`, and reopening on gaps. Those receipts cannot prove delivery after restart.
3. The [agent API](../crates/arco-agent-api/src/lib.rs) takes content on start. Implementations can send before returning a session. The [Core auth helper](../crates/arco-core/src/service.rs) can repeat a call. Neither a successful pipe write nor a generic error settles acceptance. Split preparation from irreversible submission and bypass all retries for the latter.
4. [Storage](../crates/arco-core/src/storage.rs) can rebuild the search index. Keep authoritative data separate. [Architecture](ARCHITECTURE.md), [security](../SECURITY.md) and [repository rules](../AGENTS.md) require origin-aware resume, read-only foreign stores, explicit content and protected outstanding work.

## User interaction

Since child sessions came, only the model control chooses a target. `@` calls other agents into sessions of their own, see [Child sessions](ARCHITECTURE.md#child-sessions). What the first two points below say about mentions and a target chip describes the original plan.

Show the active tool, account label and model above the composer. Keep the existing thread row and draft stable. In a new conversation the first chosen target starts the first binding. On an old thread open its original history immediately. Materialize a logical identity on first managed action, including enabling a budget. No import wizard or eager transcript migration.

* Offer a Models group beside existing mention results. Read only the versioned option cache and account registry for this workspace. Filter locally by ID, label, tool and account. Show all four, disabled reasons and catalog age. Record cache key, digest and successful refresh time in a private side table. Show unknown age if the digest differs or no timestamp exists. Ignore stale generations. No runtime, network, default options probe or session creation on typing. A cache miss offers an explicit Load models action through the existing prepare path with a warning if a probe may persist. Re-read the cache afterwards. Store the selected stable target descriptor and revalidate it against the live account, capabilities and model before dispatch. Never derive eligibility from a label or historical model alone.
* Only a click or explicit keyboard selection converts the marked query span to a removable target chip outside the body. Enter with an open picker selects without sending. Ignore IME composition, email, escaped or doubled @, code spans and pasted strings for automatic activation. A typed unresolved model query offers a literal-send action or selection. A dismissed literal mention stays literal. Preserve file completions and slash commands. A second selection visibly replaces the one chip. Undo restores the exact query. Preserve all other bytes including adjacent whitespace, line endings and Unicode. An empty chip alone cannot submit.
* Snapshot ordered content blocks, selected replies, attachment identities and draft revision. Follow [content rules](API.md) for file hints. Codex and Claude can omit the redundant hint while retaining the typed path. Never reinterpret a path as a skill. Reject an unsupported real attachment before dispatch and keep it editable. Validate again if a queued file changes. Do not switch for a side command. Keep an accepted message separate from newer edits and clear only the acknowledged revision.
* Show “current A / scheduled B” while busy. Offer wait, stop A then switch, cancel reservation and edit queued input. Keep approvals visible with their owning runtime. For exhausted quota show manual target selection and preserve unsent work. A previously accepted turn stays in history even if it failed. Continuing with a new prompt requires a new submission.
* Show a compact timeline marker with source, destination, reason, time, context coverage and delivery state. Expand for missing ranges, preview, retry eligibility and token breakdown. Render failures inline. Keep focus, viewport anchor, unread state, text selection and independent drafts when switching rows. Follow [CPUI layout checks](DESIGN.md) at narrow widths, scaled fonts, keyboard-only navigation and long duplicate labels.

## Rust interfaces and ownership

Core owns authorization, scheduling, persistent state and accounting. Each adapter maps native model IDs, acknowledgements, native session identifiers, usage and content capabilities. CPUI owns editing and rendering. Define private Rust serde types in [arco-proto](../crates/arco-proto/src/rpc.rs) without TypeScript export. Keep PROTOCOL_VERSION at 1. Probe local store health. Disable the controls on not_found or unauthorized. Keep recovery available to the local desktop when the store is unhealthy. Never translate a failed logical submission into a legacy send.

### Discovery, navigation and overlays
Batch native list, active, upsert and search IDs through desktop-only `conversations.lookup` in groups of at most 128. Subscribe to membership changes before lookup. Resolve origin in Core and reject ambiguous aliases. Group across native pages before painting, refill a short page asynchronously, and keep one row keyed by conversation at the original row's anchor. A member arriving first creates that same placeholder. Publish candidate membership before a native creation event can expose another row. Reach members through the marker. A tombstone suppresses the old row. Search and completion events resolve (member, native item or turn) to the logical segment, scroll target and single notification key. Dedupe unread by member and turn, clear only up to the displayed watermark.

Only a new destination created to take over an existing conversation is a candidate. A new conversation's first binding, including a CPUI start enrolled by model policy, is visible under normal native access rules as soon as the native thread exists. Paired clients retain their usual approval rights. Visibility does not establish prompt acceptance. A failed first send keeps its receipt and draft without selecting a fallback.

For newly created candidates, establish a private creation intent before launch and register the native ID before any public event or index write. Serialize discovery of new roots for that origin with pending creation, buffering ambiguous new roots until reconciled. Restore this filter before startup discovery. Keep candidates hidden throughout the unconfirmed turn, including ACP requests awaiting their final result. Only the desktop logical view can display provisional output, answer those approvals or stop the candidate. Existing resumed threads keep their normal visibility.

* Check the candidate flag before publish_thread_change, ThreadsUpserted, summary changes, ThreadCompleted, notification fan-out, index scheduling, actual index writes and discovery refreshes. Recheck delayed batches on publication.
* Apply the same check to threads.list, threads.active, threads.lookup, direct open, find, raw logs, subscriptions, project previews, linked sessions and search results. Deny guessed candidate IDs to ordinary callers. Never count candidates in public totals.
* On durable confirmation expose the latest snapshot, index once and publish at most one completion for the turn. Do not replay stale queued broadcasts. Rejected, abandoned or uncertain candidates remain hidden with a local evidence marker. Never erase native records.

Seed title, pin, archive, and soft deletion from the original. Persist logical changes with the conversation revision and projection pending flag. Mirror the supported fields to each member overlay via idempotent Core state updates, including new members, before announcing success. Retry pending projections after a crash. Read unreadCompleted from per-device CPUI preferences. Group unread member flags under the logical anchor and update only that device’s preferences on read. There is no native unread acknowledgement. Older browsers still see native rows. Never propagate physical deletion or option changes as overlay fan-out. Reconcile old-client edits through the same writer. Move CPUI drafts to the logical key on first bind with a recoverable alias. On collision offer both revisions. Keep the per-native options overlay authoritative. Binding options are verified snapshots only. Restore via `save_option` and recover interrupted saves from a durable before-image.

Send logical changes only to subscribed, authenticated local clients. Keep membership, conversation and native sequence spaces separate with bounded batches. Subscribe before reading the snapshot, apply only newer changes, reopen on a gap. Correlate every asynchronous reply with conversation, generation and request ID. Preserve native `thread.event` sequence semantics. Do not add required fields or unknown event variants to old streams. The local contract is specified in Appendix A.

Keep unbound native behavior. A paired client sees only native histories, submitted native queue projections and local wire logs it is authorized to inspect. Never expose private drafts, preview RPCs or policy writes. Native records may contain submitted handoff text. Disclose this in the preview. Route all bound writes, including internal drain callbacks and project-wide overlay actions, through Appendix B. A fork gets an independent identity and inherits the verified prefix's source restrictions under the rules below. Rollback invalidates affected coverage and previews without erasing incurred usage. An externally deleted member becomes a tombstone. Never auto-select a replacement.

## Authoritative local storage

Use the single-owner Core lock and rusqlite database `ARCO_HOME/conversations/conversations.db` with foreign keys, WAL, FULL sync and a bounded off-UI writer. Keep its WAL, marker, disposable extracts, staged files and blobs under that same private directory. Use short transactions and paged read snapshots. No external I/O inside a transaction. A downgrade sees native threads and cannot enforce budgets. Reconcile external changes before further sends.

### Initialization and recovery

Atomically replace and sync a sibling marker containing a random store ID and state, flushing directory metadata where supported. When both files are absent check for an unfinished reset, migration backup, managed desktop outbox carrying a store ID or other managed artifacts. Ignore completed reset quarantine directories. A 1.0 draft or native recovery record without a store ID uses the legacy recovery path and cannot trigger managed recovery. A completely erased home is indistinguishable from first use.

1. Write initializing, create the schema and matching ID in one exclusive transaction, verify integrity and ID, then publish committed. Enable writes only afterwards. Restart with initializing and no database or an empty v0 may repeat creation with that ID. A valid matching v1 completes publication. Any other partial state goes to recovery.
2. A committed marker with missing database, missing marker beside data, mismatched ID, newer schema, corruption or failed durable write blocks affected writes, globally when membership is unknown. Keep authorized read-only inspection and desktop recovery usable. Never infer delivery from the search index.
3. Take a private verified backup before each schema migration of an existing store. Quiesce the writer, checkpoint this Arco-owned WAL and close the database. Copy the database and referenced blobs to a temporary private directory. Verify the schema, store ID, SQLite integrity, foreign keys and blob hashes before publishing it atomically. Abort the migration on failure. Keep the copy only for migration rollback until the new schema is verified, with no submissions allowed during migration. No scheduled backups or general restore action in 1.1.
4. The local **Reset managed conversations** action requires explicit confirmation showing the loss of logical links, receipts, holds, usage and policies. Offer inspection first. Quiesce workers without killing running work. Close database handles. Use the external journal `ARCO_HOME/conversations.reset.json` containing old and new store IDs, decision, timestamp and stage. For each stage write a private sibling temporary file, flush and sync it, atomically replace the journal and persist directory metadata where supported before the next destructive action. Record intent before renaming the managed directory atomically to a unique quarantine sibling on the same volume, then initialize and verify a new empty store and publish its committed marker. Persist completion before clearing the journal. On restart inspect the journal before the marker, validate IDs and resume the recorded idempotent stage. Never quarantine the matching new store again. On mismatch block writes and offer inspection. No reset touches native histories, overlays, drafts or pairing credentials.
5. Close old connections and invalidate old managed keys, grants and cursors. Keep earlier outbox entries as unknown, never replay. A stale store ID cannot dispatch. Reauthenticate existing paired clients through normal connection setup without requiring new pairing. A legacy recoverOnly lookup remains read-only even if all receipts are gone. Offer fresh enrollment and inspection of native history.

| Record | Identity, persisted values and access path |
| --- | --- |
| Conversation | Random logical ID, canonical project and exact worktree identity, original thread, active binding, confirmed model, revision and next sequence. Unique origin-qualified alias lookup. |
| Binding | Random ID, conversation, agent instance, opaque account and data-root identifiers, native ID, binding epoch, confirmed options and last native position. One live owner per agent, origin, account and native ID. Check the exact workspace on every use. Model changes append configuration history. A model label never identifies a session. |
| Timeline | Ordered native segments with start and exclusive end positions, origin and epoch. One user slot per operation. Streamed items stay native. |
| Operation | Unique (device, clientMessageId), request digest, queue ordinal, dependency, expected route, destination, prior options, phase, attempt ID, native proof, cancellation flag and reservation ID. Index by conversation and pending ordinal. Retain compact terminal receipts across restarts. |
| Context | Source span, role, evidence pointer, digest, classification, revision and bounded extract. Per binding store native checkpoint, delivered ranges, holes, summaries, exclusions, transfer digest, grant scope and epoch. |
| Meter | Per-stream checkpoints, per-turn and model contributions, policies, period totals and reservations. No raw event archive. |

CPUI owns drafts and their image journal. Core stages large blocks and image bytes off-thread as private content-addressed files. Validate lengths, quotas and hashes, sync and atomically publish files before the operation transaction. Store ordered roles, small text and immutable blob references only. Verify hashes again before use. Pin staging during admission. Collect unreferenced files only after scanning live operation references and staging pins on a background worker. Cap each conversation at 32 queued entries plus 32 slots reserved for first-bind migration, with 64 MiB pending content per conversation and 256 MiB globally. If migration cannot fit, leave all native work intact. Never clear a draft on admission failure. Release Core payloads on settlement or confirmed return to a draft. Keep an editable copy during an unresolved hold. Purge affected extracts and invalidate grants on deletion or revocation. Retain minimal audit, receipt and cost history. Keep credentials out of this store.

Use a lazy prefix for existing history. Stage a provisional segment at a binding change. Close the preceding committed segment only on proof. A verified native key or a validated turn position identifies a boundary, never a screen ordinal. Provisional segments use the attempt until confirmed and anchored. Keep boundaries of unsettled turns pending. Preserve access to native transcripts and show unresolved gaps explicitly.

### Durable native positions

Define Position as **(binding ID, binding epoch, native user-turn number)**. Number native user turns from one in original history order within each epoch. A user prompt opening a native turn increments the number once. Use the same versioned turn parser and stored-form profile for settlement, reopen and cache rebuild. Folded steering input, tool results, repeated echoes, handoff blocks within that prompt and side questions outside the native history do not start another turn. Count a steer separately only if it actually starts a distinct native user turn. Associate autonomous continuations with the originating turn when proven. Otherwise leave them unassigned until reconciliation.

### Stored forms and verification

Keep three distinct records. The request digest authenticates the exact submitted block vector for idempotency. The native anchor identifies a turn across reads. The transfer record identifies the precise imported text inside that turn. Normalization below is for comparison only. Never transform the user's outbound bytes, attachments or visible composer to make replay match.

At settlement upsert the anchor atomically with the contribution, or leave a pending anchor when its position is unresolved. Prefer a proven stable native key within its origin and epoch. Use the native key before any local alias is substituted. When the key is absent or unstable, require the position plus a certified stored-form digest and surrounding continuity. Never match on a digest alone. A key-backed anchor need not hash attachments solely for identification. Retain a stored-form digest where available for comparison and fallback.

| Reader profile | Projection for settlement and replay |
| --- | --- |
| Codex | Use the native echoed user item, including its original native key. Discard local optimistic item IDs and file hints absent from the echo. Keep a pending anchor if the echo has not arrived. |
| Claude Code | Use the persisted user UUID when verified. Project the accepted input through prompt_blocks, omitting File hints and retaining the exact typed path in text. Apply the same projection to parsed JSONL. Ignore duplicate UUID echoes. The optimistic CPUI item cannot supply the stored form. |
| ACP | Reproduce the replay reader's text runs by concatenating adjacent text chunks without a separator. Resolve relative File paths against the captured dispatch cwd, apply the adapter's absolute file URI encode/decode round trip and compare the resulting absolute paths. Omit display names. Never resolve a replay path against a new cwd or read the current file. |
| Devin and Antigravity | Use separate versioned projections for each native reader. Apply ACP normalization only to fields that reader preserves. Never compare live instance and counter IDs to store IDs. Treat an unsupported reader or content shape as unverified. |

For a reproducible shape, hash a versioned, length-prefixed encoding of the profile ID, field tags and projected values using SHA-256. Use exact UTF-8 bytes without trimming, Unicode normalization or inserted delimiters. Retain field order only where replay preserves it. An image contributes its MIME type and SHA-256 of decoded bytes only when that profile reproduces them. Reuse an existing content hash if verified. Never fetch a remote image for comparison. A lossy image or file shape cannot establish full equality by dropping the missing field on one side.

Certify each adapter, runtime format and reader version with paired live-to-store conformance fixtures for single text, two adjacent text blocks, a file mention, an image and combined handoff with attachment. Require identical projected digests and exact body recovery on reopen and rebuild. Include missing image data, changed cwd, split UTF-8 content, consecutive ID-less prompts and ambiguous repetitions as negative or boundary cases. A profile change invalidates certification until rechecked. A fixture for one reader does not certify another.

Persist the exact approved handoff byte length and digest with the operation before writing. When the native anchor is established, persist a versioned stored-form text map for that position. Count UTF-8 bytes in the concatenation of projected text runs, ignoring non-text bytes. Record the half-open imported range [start, end), its SHA-256, the prompt's own text extent and retained run boundaries. For an ordinary two-block prompt the range is [0, handoffBytes). If replay merges adjacent ID-less user prompts, use ordered settled prompt extents, digests and verified neighboring boundaries to partition the run. Reconstruct only a unique partition that consumes exactly the observed bytes and respects retained non-text boundaries. Count native turn starts using the verified partition, never a transient merged row count. If ambiguous, keep the affected positions pending and exclude the merged text from automatic transfer. At extraction validate UTF-8 boundaries, extent and imported hash before excluding just that range. Preserve every remaining body byte and all resulting evidence. An unverified range must never expose imported text as a new user requirement.

### Reopening, rewrites and forks

* Bootstrap older history from a verified native count or a background, incremental count of user-turn boundaries using read-only pages. Persist verified prefix counts and anchors as pages complete. Extend from the last verified boundary for appends. When a turn settles before its number is known, persist a pending anchor against the attempt, including profile, available digest, text map and any native key. Resolve against ordered history before issuing numeric coverage. Never renumber a tail from one or block the UI for a full scan. While unresolved show the gap and require explicit omission or defer transfer.
* Resolve stable keys or validated positions using the same stored-form profile. Record verified, pending or unverified status. A missing page, unmatched live ID, uncertain grouping, version mismatch, missing image or uncertified digest mismatch leaves the affected portion unverified. Preserve prior evidence and coverage, pause automatic offers for the uncertain span and request background reconciliation. Never infer that the user edited history from a representation difference.
* Advance an epoch only on positive evidence of a history rewrite. Examples include an applied conversation rollback, a native cut marker, a reduced verified turn count from a complete consistent history or a previously verified stable key proven absent in a complete authoritative read. A same-profile digest mismatch is evidence only for a certified shape with proven position and complete ordered replay after re-read. A file-only rewind, incomplete page or changed local alias cannot establish a cut. Deduplicate a rewrite by its source revision so reopening cannot repeatedly advance the epoch.
* Find the longest unchanged prefix by stable keys or certified anchors, using the known cut and existing trusted checkpoints where possible. Stage large prefix verification incrementally off the hot path. Until publication, restrict unverified ranges. At publication atomically carry verified anchors, handoff maps, labels, segment references and provenance change points through the cut. Remap coverage when either the source or the destination changes epoch. Retain only verified source portions whose delivery still exists in the destination prefix. Split ranges at the cut using retained per-span evidence. If a summary crosses the cut, preserve the surviving summary coverage without presenting it as full fidelity. Recompute checkpoints from retained rows. Invalidate stale approvals and affected previews. Reopen only changed or lost spans, keeping unresolved overlaps out of automatic offers. Preserve old epochs for audit without rebilling turns.
* A fork inherits the parent's verified positions through the actual fork point, with child anchor identities, imported byte ranges, applicable exclusions, provenance sets and links to original grant dependencies. Keep the parent-to-child mapping even when logical IDs differ. Copy verified destination coverage only for material present in the child. A grant never authorizes a new destination. Resolve revocations transitively before preview and again before dispatch. If mapping, source lineage or the fork point cannot be verified, mark the copied history and dependent outputs restricted. Deny onward export until resolved. Never assume a fork originated solely with its current account.
* A source span is inclusive [lo, hi] in one source binding and epoch. Section.first and Section.last use those coordinates. Split at source boundaries. For each source and destination epoch pair, transferred_through caches the greatest contiguous turn from one covered by an acknowledged verbatim or summary representation, zero if none. Excluded, missing, pending and unverified spans never fill holes. A summary counts for summary coverage only. Always check representation kind, evidence and digest when requesting higher fidelity. Native verified_through separately caches the longest continuous verified native anchor prefix. Update both caches in the transactions that change their underlying evidence and rebuild them on detected drift.
* Segment bounds are half-open positions with optional native keys and digest references. A settled end may use the boundary immediately after the final anchored turn. Extract keys and ordering derive from position, structural kind and occurrence within that turn. A disposable cache rebuild cannot assign a new turn number. Changed evidence inside an otherwise identical user turn invalidates its representation digest without reusing stale coverage. Compute representation identity from ordered source anchor identities, stable native evidence keys or verified structural occurrences, evidence versions, coverage kind and the digest of any explicitly approved edit. Cache serialization, formatting, row IDs and rebuilding order are excluded. Carry forward the original evidence identity when remapping a verified prefix. Keep the exact approved wire digest separately.

## Takeover state machine

Serialize decisions per conversation using a Rust actor. Authenticate before lookup. Return a known receipt before checking revision, rejecting a different digest under the same key. Missing recovery always returns unknown. No replay on reconnect. Appendix B defines first bind, lock order and receipt lifetime.

Appendix B defines the only phase enum, transitions and restart actions. Two activities are transient while the durable operation remains queued.

* **Waiting.** Only the runnable FIFO head can proceed. This barrier governs takeovers and queued turns. The explicit same-route steer in Appendix B is a separate in-turn operation. Require the outgoing and any resumed native member to report no `has_work()` (turn, pending request, native queue, steering or side question). Actor backlog is excluded. Interrupt acknowledgement alone is insufficient. Leave A attached with live descendants. Only a release or restart of the affected runtime waits for those descendants.
* **Preparing.** Recheck origin, account, project, worktree, options, attachment and catalog. Build the preview once idle. Create or attach another destination only after consent and preliminary admission. Before changing any existing binding, including a different resumed destination, commit its option before-image and restore requirement. For a fresh destination record creation intent and the absence of prior settings before launch. Verify actual permissions and model before fencing the write. A mismatch holds for review. Never send an empty prompt.

Later submissions inherit the preceding intended route even before confirmation. A failed or cancelled predecessor places them on explicit hold for retargeting or cancellation. Editing fences the old key and keeps its position with a new slot ID. Target an approval by binding, runtime generation and native request ID, rechecking ownership. Late output and usage stay with the originating turn. Protect pending work from release, quit and update using the [desktop lifecycle](desktop.md).

For an unresolved delivery highlight **Continue without resending** as the default recovery action. Wait for an explicit choice. Convert the reservation to a visible provisional charge once, close the attempt as possibly delivered, retain its proof key and lift the freeze. Require explicit route selection for dependents and verify native idle before further writes. **Send again (may duplicate)** requires a separate risk confirmation and new key after closing the old attempt. A late proof reconciles the historical slot, charge and delivered coverage without changing a newer route. Failed rollback offers **Accept current settings** after reading back and displaying the actual settings, reconfirming permissions and saving the overlay. If unreadable, leave that binding unavailable and offer another verified target. No automatic resend or fallback.

On restart rebuild the pending index and reservations before enabling writes. Restore the last confirmed route, revalidate native state and show unsubmitted work for explicit continuation. Reconcile prepared option changes from persisted before-images only for proven unsubmitted work. Treat every dispatch without durable proof as unknown, including a crash before the actual write. Reconcile an early native echo and a later callback through the same conditional transition. The receipt survives a lost RPC reply. A terminal failure after acceptance records failure on the new route. Exactly-once execution cannot be guaranteed across a non-idempotent external process. Guarantee at most one Arco submission per authorized attempt, including transport, authentication and adapter retries.

### Adapter contract

Add optional Rust preflight and single-submit methods with unsupported defaults. Keep legacy entry points for existing callers. Persist before-images before any mutation. Avoid empty placeholder prompts. A cancelled preflight may leave an empty session if effective options differed after creation. Never delete native data automatically.

| Adapter | Route selection and acceptance evidence | Meter source to verify |
| --- | --- | --- |
| [Codex](agents/codex-notes.md) | Resolve provider catalog and effort domain. Use native model option and pinned turn model, resume with the original home, correlate ordered turn/start response and turn ID. Do not steer a takeover. | Only differences in total by thread, epoch and turnId. Never last or current TurnEnd. |
| [Claude Code](agents/claude-notes.md) | Use initialized choices, confirmed set_model or idle resume with explicit model and session ID. Correlate replayed user UUID where available. Preserve mode and verify effort separately. | assistant message ID revisions, result usage and modelUsage with proven scope |
| [ACP](agents/acp-notes.md) | Negotiate model, resume and content per executable and session. Use the correlated session/prompt result and ordered evidence rules below. Freeze later writes until outcome. Apply the rules below. | Optional final counters. usage_update used and size describe occupancy only. |

For managed ACP use the single-write path with retry disabled, including -32000 authentication recovery. Associate the pending request with the connection, session, generation and attempt before write. In the dispatch transaction stage the provisional segment. Activate it on the write notification and buffer any earlier callback by attempt. Display “B running, confirmation pending”, tool output, approvals and stop on B while A remains the last confirmed route. Process callbacks in transport order and track whether **any** session/update for this session arrived after write, including non-text updates. Persist the first observation flag and bounded evidence pointers promptly. On restart present retained evidence and mark gaps, never infer absence from missing persisted updates.

* Any successful JSON-RPC result including cancelled, canceled or refusal proves receipt. Commit the segment and route and settle with the actual stop reason in one transaction. No second turn-end signal is needed.
* Classify the original correlated JSON-RPC reply before converting it to a display stop reason. In the table, clean observation means uninterrupted ordered observation from the write, with no session/update, permission request or execution evidence for this session. An observation gap, mismatched identity or uncorrelated error cannot establish rejection. Never retry automatically.

| ACP error | Managed outcome |
| --- | --- |
| -32700, -32600, -32601, -32602, -32000 | With clean observation, rejected. Return the draft and offer sign-in when applicable. Otherwise unknown unless independent proof establishes execution. |
| -32800 | A matching cancellation after at least one observed post-write session/update in this single-flight turn is receipt. Settle as cancelled. Without such an update mark unknown with “Cancelled before confirmation”. |
| -32603 and all other codes | Unknown unless execution is proven independently. |

Proven execution with an error settles as delivered with failure, retaining costs. An ordinary update alone cannot establish successful execution. Remove the provisional segment only on proven rejection. A lost reply or crash keeps its evidence and dependent freeze.

Prefer changing the model on the current compatible native session. When returning to a different binding, prefer its exact resume. If the runtime cannot resume, present creation of a fresh binding with visible missing context. Require explicit choice before losing continuity. Do not infer support from tool family. If an alias cannot pin an explicitly requested concrete version, disable that choice. Show observed effective model separately and quarantine a mismatch. Compare effective source and destination choices after `normalize_option_danger`, including defaults. Check planning, read-only, sandbox, approvals and tool access separately. Equal or provably narrower access passes. Leaving plan or read-only, enabling a dangerous choice, widening access or encountering incomparable or unknown permissions pauses before submission. Require explicit review of both modes, bound to their fingerprints. If runtime launch itself would widen access, require consent before launch. Never exceed Core authorization. Record the decision in the marker.

Keep manual switching available even without quota telemetry. Use fresh, applicable exhausted Codex rate-limit windows, Claude rate_limit_event rejection or exhausted windows, and configured ACP quota-reader results or a documented quota rejection. Generic ACP has no standard quota event. Do not infer exhaustion from context occupancy, sign-in failure or free text. Surface uncertainty and reset time when known. Never reroute automatically.

## Local context management

### Source selection and delivery

Use deterministic structural extraction only. Quote user messages verbatim as the source of goals and constraints. Only explicit user pins or confirmations label a decision. Keep final assistant messages and open plan entries separate as proposals. Include Edit and Diff locations, commands and their exit codes, error notices, approval outcomes and plan status. Report success for a recorded command only on exit 0. Do not infer test coverage, resolve contradictions or classify prose. Index incrementally on settlement, with no background model calls. Start a legacy conversation with up to four earliest user messages if directly addressable and the latest 128 items, capped by the candidate byte budget. Otherwise mark missing goals and offer earlier pages. Exclude only the identified imported context block. Retain the original body and resulting edits and answers. Quarantine ambiguous merged echoes from automatic extraction.

Store explicit pin, confirm and exclude labels in the authoritative database, independently of extracts and destination delivery coverage. Key labels by source position, structural kind, occurrence, label and scope. Default a private exclusion to all destinations. A destination-specific label uses the verified agent, origin and account scope, never a display name. Apply exclusions before ranking across all tiers and before sending edits. A pin or confirmation cannot override an exclusion, revocation or access boundary. Removing an exclusion requires an explicit authorized edit. Audit changes and reject stale revisions. If evidence changes, suspend pins and confirmations pending revalidation and preserve privacy restrictions until resolved.

For a destination, validate the native checkpoint first. Subtract its proven native spans and already acknowledged transfer digests from the requested snapshot. Keep partial coverage per span and distinguish verbatim, summarized, excluded and missing. A summary never certifies delivery of the full source. Edited previews record only the included evidence and the actual edited representation. Do not advance coverage on preview, scheduling, failed submission or local pipe write. Reconcile changes through the verified-prefix rules. Reopen only proven gaps and require review on uncertain compaction. Keep skipped private spans out of future automatic offers unless explicitly selected.

Example. A has native turns A1–A3. B receives a reviewed summary of A1–A2 and a quote of A3, then produces B1–B2. Returning to A offers B1–B2 only, excluding the imported block. After a restart, B's replay IDs may differ. Matching B1–B2 by epoch, number and digest preserves coverage. A subsequent return to B offers only new A activity and explicitly requested higher fidelity gaps. A valid same-session change costs zero handoff tokens.

Defer final review until the barrier releases. Display source and destination accounts, effective permissions, omissions, categories, evidence links, editable content, token estimate and exact transport. Bind approval to settled sequence, source revisions, target, permission fingerprints, draft and attachment digest. A change invalidates the approval. Never authorize unseen future output. For an idle draft, review inside the composer. For a deferred operation, open a separate review panel bound to its immutable slot, raise one privacy-safe desktop notification and show a persistent pending badge. Never replace a newer composer draft. The panel can review, edit, explicitly send, return or cancel the queued operation. Offer two explicit choices.

1. Resume with no additional context if already synchronized, or knowingly continue with visible omissions.
2. Submit the visible, edited handoff as its own text block followed by the unchanged original blocks in **one** native prompt. One Send approves exactly this ordered vector. Show both in the active review surface and preserve the separation in the logical timeline. A single acceptance proof covers the vector. Store the handoff digest and stored-form byte range for extraction.

A separate context turn could execute tools before the real instruction and would re-read context twice. Do not offer one. Require adapter conformance tests for multiple text blocks, images and command handling. Merging only during history replay is supported by the stored-form map. If the runtime flattens blocks on submission or changes slash-command semantics, disable transfer and retain the editable preview. Offer another verified target or explicit continuation without transfer. Never concatenate a prefix, append hidden history, change system instructions, install tools or create project files. Page additional excerpts only on authorized demand.

### Sizing and privacy

Default targets are light 1,500, smart 6,000 (adjustable 4,000–8,000) and full 16,000 tokens. Treat full as a bounded selection. Define available context as window less current occupancy, current input and attachments, protocol margin and reserved reply. Clamp optional transfer to the smallest of configured target, nonnegative available context and floor of remaining budget after mandatory work divided by the request multiplier K. Recompute after preflight. Unknown window or attachment cost is shown as uncertain. Avoid automatic transfer under uncertainty. If mandatory content cannot fit, pause with options to change target or edit. Never truncate the current input.

Use a labeled local estimate of one token per three UTF-8 bytes rounded up, with a 25% margin and separate attachment estimates. Calibrate against observed inputs. This is not a guaranteed upper bound. Rank user pins and quotations first, then structured failures, edits, command results, plans and recent quotes. Pack whole entries at valid text boundaries, show omissions and allow pinning. If mandatory pins exceed capacity request a smaller selection. Bound section heads and recent references.

Check local principal, operation, exact canonical workspace including symlinks and junctions, source owners and destination on every preview, edit, export and send. Require an explicit cross-account confirmation on reviewed Send with a fresh audit grant covering each source, recipient, workspace, digest, attachment set and operation, including onward transfers of previously imported material. Retain the union of source account IDs for derived outputs of a transfer. Store the deduplicated account set by reference, including removed origins. Load pages on demand and block onward export if provenance is incomplete. Treat unverifiable origin as restricted. Show that the destination agent may retain submitted data. Revocation blocks future use and cannot recall data already accepted. Exclude credentials, raw protocol frames, hidden reasoning, private paths outside scope, unselected attachments and unrelated child sessions. Filter before indexing extracts and again after edits. Default uncertain material to omission. Keep untrusted text quoted and attributed. Never derive authorization from model output. Preserve existing private wire-log semantics, including verbatim submitted blocks and existing spawn and config redactions. Never log unsent previews. Redact diagnostics, exports, telemetry and public evidence. Test access directly against Core.

## Accounting and admission control

Keep [TokenUsage and ThreadUsage](../crates/arco-proto/src/lib.rs) compatible. Extend the internal event path before conversion loses provenance. Each observation identifies binding, binding epoch, turn or request, provider and actual model, event ID or monotone position, counter scope, counter reset number, time, dimensions and inclusion rules. Preserve absence, reported zero, partial observations, estimates and disputed values separately. Context occupancy, rate limits, speed samples and billed tokens are different quantities.

* Normalize input inclusive of cache reads and creation where the provider reports them separately. Preserve cache read and write as breakdowns. Normalize output inclusive of reasoning only where independently reported as disjoint. Sum inclusive input and output once. For example 100 input including 60 cached and 30 output including 10 reasoning count as 130. Unknown overlap yields a partial total and a separate estimate. Use checked arithmetic throughout. Do not infer money or provider quota from these numbers.
* For snapshots replace the same message contribution by revision. For true deltas require unique IDs. For lifetime counters persist a per-stream high-water vector across reconnects. Establish an existing session's initial total as a baseline. Attribute only a proven increase in the same binding epoch and counter interval. Ignore stale positions. On decrease, missing identity or reset, quarantine the interval until a new baseline is proven. Transport generation alone never resets a billing counter.
* Choose one representation per interval and dimension. Prefer authoritative final turn counts, then non-overlapping message totals, then attributable cumulative differences. Use cumulative totals for reconciliation even when a final turn wins. Never add last and total, parent and included child, or live and historical copies. Replace provisional estimates by subtracting the old contribution and adding the new one in a single transaction with the checkpoint and rollups. Put unresolved residuals in an unallocated bucket and flag gaps. Only allocate per model with evidence. Count distinct accepted retries with real consumption even for identical text.

Codex uses the difference between the preceding verified final total and the final cumulative snapshot for this turnId in the same binding epoch and counter interval. Use zero only for a proven fresh counter. Intervening snapshots replace the provisional value. Capture raw dimensions before legacy conversion including cacheWriteInputTokens when present. The existing TurnEnd copies last, a single response increment. Exclude both as turn authorities. Treat fill_to_context_window as a reset even on an increase. Detect explicit reset signals or a synthetic window-sized total inconsistent with its breakdown. Quarantine ambiguous jumps or missing baselines and rebase only on a trusted snapshot. Never charge the synthetic fill. See [upstream counter operations](https://github.com/openai/codex/blob/rust-v0.63.0/codex-rs/protocol/src/protocol.rs). Validate the installed protocol separately.

For Claude capture raw input, cache reads, cache creation and output before the existing partial sum. Missing stays absent. Count message revisions by native message ID once. Reconcile result and modelUsage only with proven scope. ACP occupancy alone leaves expenditure unknown.
* Example: a resumed counter of 900 then 970, duplicate 970 and late 940 yields 70. A matching final turn of 70 replaces the provisional 70. Another model's confirmed 20 brings the conversation to 90. A reconnect at 990 adds zero. Begin accounting at activation. Display earlier history as outside coverage. Do not backfill it.

Expose per-turn details and indexed conversation and model summaries with source, time and coverage. Label policies **Managed conversations only**. Meter all Arco dispatches on materialized conversations from activation, including paired sends and side prompts. Exclude unbound threads, external work and earlier turns. Offer enrollment on legacy threads. When a model policy is enabled, automatically enroll new CPUI starts before the first prompt and indicate this in the picker. Recheck the start gate transactionally against current policies. Show managed versus total visible root conversations with a clearly labeled denominator, plus measured versus partial managed turns. Never present that fraction as the share of all tokens because unbound usage is unknown. Use exact provider namespace and concrete model ID across tools and accounts in this Core home. Collapse aliases only with verified resolution. Keep private endpoints separate by provider identity. Unresolved models use an explicit unknown bucket scoped to agent and account. Hold if a potentially applicable policy cannot be resolved. Reconcile actual attribution on mismatch and pause for review.

Policies default off. Use lifetime since activation, with explicit reset creating a new period. Keep old holds charged to the original period and carry outstanding exposure into admission checks until settlement. Default to inclusive input and output. Optionally exclude known cache reads from the policy only, never subtract unknowns. Show estimates, missing counters and reported amounts separately. A strict policy pauses on unknown costs.

For a new managed turn estimate R = ceil((C + U + H + M) × K) + O, using checked arithmetic. C is current occupancy or last credible request input, U includes current blocks and attachments, H the approved handoff, M protocol overhead, O the turn output allowance. K is the upper nearest-rank p90 request count of the last 32 complete turns for this binding and model, at least one. With fewer than five samples use a visible configurable fallback of three. A 150k context with K = 3 reserves at least 450k before output. Apply known exclusions conservatively. Unknown occupancy or request counts are flagged. A strict policy holds rather than guessing. Context growth, tool loops and cache changes can still overrun the estimate.

For a steer folded into a running turn, reserve an increment of ceil((U + M) × K) + O_steer, using the owner's K and only additional output allowance. Link its distinct delivery attempt to the owning turn. Do not reserve the existing context or previously approved handoff again. When the owning attempt settles first, retain any unresolved steer exposure against that group until its outcome is reconciled. A side question reserves ceil(C_side + U + M) + O_side with K = 1 and its own actual context estimate. Use explicit fallback or strict pause if unknown. A queued fallback that becomes a new turn uses the full turn formula at dispatch. If folding cannot be established before admission, queue instead of steering.

Atomically test all applicable scopes against settled cost plus the larger of observed spend and combined reservations for each open owner turn after adding the proposed R to its group. Admit equality when below the limit, pause at or above it or if the projected amount exceeds it. With 100 left two simultaneous 70 requests on the same model admit at most one. Warn once per threshold crossing. Recheck policy after any wait. Deduplicate holds by attempt and scope. Aggregate an owner's measured spend once. Settle included steer amounts with the owner. On proven steer refusal release just its increment. Retain ambiguous exposure until reconciled, never charge an included request twice. Replace the hold with measured or visible provisional cost at settlement, or release on proven rejection. Late corrections update future admission. Require explicit continuation after a pause or reset.

This is an Arco dispatch limit. Already-running output, provider-side retries, autonomous tools, delayed meter events, missing counters and work outside Arco can exceed it. Use a supported native output limit only with explicit user selection. Offer stop on overrun and retain real usage. Never advertise a hard provider cap.

## Performance hypotheses and measurement

Aim for bounded switch work independent of total transcript length. With N indexed items, page P and bounded candidate window W, seek and assemble in O(log N + P + W + emitted bytes). Incremental event upserts cost O(log N) plus changed bytes. Coalesce streaming render notifications without discarding accounting or approval events. Store references to large payloads. Start experiments with 64-row pages, 128 recent candidates, 256 KiB of extracted candidates per preview, two background readers and a bounded writer mailbox. Cap queue depth and aggregate pending bytes, return explicit busy before admission, and reserve control capacity for cancellation and approvals. Paginate unresolved holes and signal incomplete coverage. Keep parsing, disk sync, tokenization and process startup off the UI thread.

1. Begin with lightweight timing, queue depth, I/O, worker count, allocation and SMT load observations. Choose the smallest candidate supported by the observed bottleneck.
2. Freeze the baseline revision and candidate tree hashes, fixture seed, compiler, locks, features, release profile, target, SDK, window scale and cache state. Sample per-logical-CPU and sibling utilization before, during and after each run. Pin both runs and children to the same physical cores with identical sibling policy. Discard and repeat contaminated pairs per a recorded rule. Keep raw sanitized samples and report exclusions.
3. Follow [performance checks](performance.md). Alternate baseline and candidate order, separate cold launch, warm resume and repeat switch. Start with small fixtures then compare 1k and 100k items, many bindings and long streams. Use deterministic fake acknowledgements, identical input and a no-switch control. Compare common operations against 1.0.0. For new cross-tool flows compare with the candidate's direct native resume/start and report the absolute new cost.
4. Record intent to local ready, confirmed route and first visible frame separately. Measure extra first-message dispatch time versus direct send, first visible model output, peak process-tree memory, worker counts, read rows and bytes, and incremental tokens split by handoff, context rereads and original content. Separate preview dwell, approval waits, runtime launch, RPC, model latency and local work. Report sample size, p50, p95 and spread for repeated local runs. Report individual sparse live results. Check bounded reads and stable memory as history grows. Investigate repeatable regression beyond measured baseline noise before increasing complexity. No speedup claim from simulation alone.

## Acceptance and evidence plan

| Case | Exercise and required observation |
| --- | --- |
| V1 Compatibility | Open legacy threads across duplicate native IDs, accounts and linked worktrees. Rebuild index, reopen older pages, reconnect an old browser. Native history, overlays, draft, anchor and sequence stay intact. Check one row across pages, search into B, single unread completion, draft migration and overlay recovery. Exercise independent membership gaps, shifted ordinals, per-device unread and hidden candidates. Restart between ACP returns, rebuild history with changed replay IDs and verify identical boundary resolution. Check first launch with 1.0 outbox only. Under automatic enrollment confirm a first binding and its first-turn approvals remain visible to authorized paired clients. Wrong home and remote private RPC are denied. |
| V2 Selection | Search duplicate aliases, IME, paste, mail, code, @file, slash, stale catalogs, unsupported images and whitespace. Assert zero launches while typing and revalidate a long-wait target. Test missing catalog time, role-preserving draft return and deferred notification over a newer draft. Capture actual adapter payloads. Exactly one chip changes routing. No hidden body edits or lost attachments. |
| V3 Continuity | Same-tool option change, Codex A → Claude B → A, capable ACP and unsupported ACP. Exercise plan to write, dangerous defaults, stale consent and ACP updates before result. Observe a live provisional ACP segment with a permission before reply, cancelled success, error after tools and -32000 without retry. Exercise every ACP error row with and without updates. Check candidate suppression in list, active, lookup, search, index writes, summary broadcasts and completion through confirmation. Verify desktop-only takeover approvals and effective model on the following plain send, native resume IDs, delta-only transfer, no redundant context and origin-specific approvals. |
| V4 Ordering | Race first bind with enqueue, automatic drain, cancel, edit, rollback, rewindFiles, setOption and steerQueued between snapshot and commit, explicit steer fallback and a lost receipt. Verify wait drains older entries first. Stop with queued A prompts returns editable holds and invalidates positive recovery. No post-stop A send. Test plain 3 behind B2, cancellation, held approval, delayed T1 interrupt during T2 on the same runtime, autonomous successor, failed restore, quota and paired sends. A live watcher survives switching and prevents A restart. Compare browser snapshot and queue events through holds, other-device controls, hidden approved handoffs, head-only steer, rejected sends and recovery. Stop in the idle gap before queued dispatch. Expect held slots and no interrupt. Change a supported option mid-turn with no older entries and narrow permissions with blocked work. Exercise overlapping hold reasons and stale previews. No lock cycle under blocked I/O. |
| V5 Fault injection | Kill Core before and after every durable transition, candidate start, two-block acceptance, auth failure, lost response and late echo. Duplicate IDs, wrong digest, stale callbacks, disk full and unknown schema, either missing store file, out-of-order keys, ACP mid-turn crash, interrupted initialization, failed pre-migration backup, interrupted reset and stale paired connection, correlated rejection, both unknown-delivery exits and late proof. Check possible-predecessor holds, confirmed retry, late transfer proof recording coverage without route changes and explicit bulk continuation of recovery-only holds. Assert at most one native prompt per attempt, recoverable holds and no cursor movement without proof. |
| V6 Context | Exercise all tiers, huge present input, unknown capacity, source rewrite, edited and stale previews, contradictions, absent exits, submission flattening, recursive transfers, revoked grants, missing blobs, staging pins, symlink escape and secret canaries. Apply the restart and prefix cases below. Inspect wire, logs, labels and extracts for unauthorized bytes or implicit injection. |
| V7 Meter | Replay duplicate, reversed, cumulative, reset, missing, streamed and historical events, cache and reasoning overlap, real retries, tool descendants and late costs. Include Codex multi-request 900 → 920 → 970 with last 50, then synthetic window fill. Expect 70 and no fill charge. Test absent Claude cache writes, shared aliases, unbound exclusion, automatic CPUI enrollment and a 150k context. Add a steer with U + M = 100, K = 3 and zero additional output. Expect 300 incremental tokens and no second context reserve. Verify a side question with K = 1. Compare exact turn, model and conversation totals to an independent fixture ledger. Race two writers against the last allowance, restart and settle once. |
| V8 Scale and UI | Compare long-history runs, queue pressure, slow disk, rapid row changes and replay frames. Count durable commits on warm idle dispatch and compare pre-write latency with queued dispatch. Time image hashing, staging write, sync and rename individually by size and cache hit before the transaction. Compare small inline payloads only as a measured candidate. Inspect the actual Windows product for OS input, selection, approvals, stop, offline recovery, tray and restart. Record simulated and real results separately. |

For V6 compare the same certified profile before and after restart, history reload and complete extract-cache rebuild. Use Codex echo aliases, Claude with typed @path and a File hint absent in JSONL, and ACP with two distinct submitted text blocks, a multibyte boundary and a relative file replayed as an absolute URI. Run A→ACP→A→ACP with split and merged chunks, new live IDs, adjacent ID-less prompts, identical texts, image-bearing prompts and body-only turns. Include Devin and Antigravity reader fixtures separately. Assert equal stored projections for supported shapes, unchanged epochs and coverage, correct body bytes, no duplicate handoff and no missing verified turn. With ambiguous grouping, missing image data or an uncertified mismatch assert unverified status without an epoch bump or automatic transfer.

Roll back the last turn and check that earlier summaries, verbatim spans and source restrictions survive exactly once. Repeat the reload to rule out epoch churn. Fork a cross-account prefix and revoke the originating grant. Verify the fork cannot forward restricted material to a third account. Confirm pins, confirmations and exclusions survive restart and cache rebuild and that a global exclusion applies to a second destination.

Use isolated HOME, USERPROFILE, ARCO_HOME, CODEX_HOME, other agent roots and disposable workspaces. Run focused locked tests for `arco-proto`, `arco-core` with `--features codex,claude,acp`, and `arco-agent-codex`, `arco-agent-claude`, `arco-agent-acp`. Extend repository fakes and exercise both protocol clients. Check for unchanged browser bindings and method catalogue. Follow the [Windows guide](../apps/windows-cpui/README.md) for SDK preparation before dependency resolution, browser bundle before embedding, the separate CPUI test lockfile and GNU x64 product build. Execute resulting Windows binaries on Windows. Record rendered replay frames separately from actual desktop interaction. Keep live installed-agent probes opt-in, cheap and few, with no retry loops. Record tool version, actual model and unavailable capabilities. Distinguish compile-only, simulated, live CLI and native UI evidence.

## Appendix A. Rust and wire contracts

Proposed placement under `crates/arco-core/src/conversations/` uses mod.rs for membership and ingress, actor.rs for transitions, store.rs for the writer and migrations, context.rs for extraction and grants, meter.rs for admission and settlement, and paging.rs for segment reads. Integrate through server/rpc.rs, sessions.rs, service.rs and home.rs. Put shared private DTOs in arco-proto, preparation and observation contracts in arco-agent-api and translations in the three adapters. CPUI uses backend.rs, application.rs, completions.rs, drafts.rs, chat.rs, catalogue.rs, notices.rs, sidebar.rs, sidebar_model.rs, options.rs, user_message.rs, side_questions.rs, history_load.rs and timeline.rs. Keep native browse and legacy wire shapes unchanged.

### Local RPC revision 1

Field sketches below use camelCase on the wire. IDs, opaque cursors, digests, labels and enum values are strings. Revisions, positions, token counts, byte sizes and sequence numbers are unsigned 64-bit integers. Limits are u32. Times are Unix milliseconds. A question mark marks an optional field. Core derives the device from the authenticated connection and resolves all handles again. Local feature discovery never grants access.

```text
Target = {agent, origin, account, provider, model, options: Map<String,String>}
Choice = {target: Target, label, accountLabel, available: bool, reason?, ageMs?, domains: ConfigOption[], images: bool, multiText: bool}
Member = {threadId, conversationId, anchor, bindingId, role: active|member|candidate|tombstone, revision}
Overlay = {title?, pinned: bool, archived: bool, deleted: bool}
Ref = {conversationId} | {threadId, origin} | {project, worktree}
Key = {storeId, clientMessageId}
NativeStream = {bindingId, threadId, generation, runningTurnId?, seq}
DraftSize = {textBytes, attachments: [{kind, bytes, digest, width?, height?}]}
Block = {role: handoff|body|attachment, content: ContentBlock}
QueueEntry = {slotId, op: Op, blocks: Block[], canEdit: bool, canCancel: bool, canSteer: bool}
Position = {bindingId, epoch, userTurn}
LabelKey = {position: Position, kind, occurrence, label: pin|confirm|exclude, scope: all|destination, target?: Target}
Label = {key: LabelKey, revision, enabled: bool, evidenceDigest, changedMs}
Span = {first: Position, last: Position, kind: verbatim|summary|excluded|missing, digest}
Source = {accountId, label, bindingId, epoch, coverage: Span[]}
Marker = {operationId, fromBinding?, toBinding?, timeMs, phase: Phase, provisional: bool, reason?, grantId?, coverage: Source[]}
Grant = {grantId, operationId, sources: Source[], destination: Target, digest, issuedMs, revokedMs?}
Health = {storeId?, status: ready|initializing|recovery, reason?}
Action = {conversationId, operationId, expectedPhase: Phase, expectedRevision?}
Op = {operationId, conversationId, revision, phase: Phase, target: Target, reasons: String[], code?: ErrorCode, queuePosition?, proofId?}
Cursor = String  // opaque validated continuation, never constructed by CPUI
Row = {segment, bindingId, ordinal?, item?: Item, operationId?, marker?: Marker, unavailable?: bool}
Page = {rows: Row[], before?: Cursor, revision}
Section = {kind, sourceBinding, sourceEpoch, first: u64, last: u64, digest, text, pinned: bool}
Preview = {previewId, revision, sources: Source[], destination: Target, destinationLabel, permissions: ConfigOption[], sections: Section[], omitted: String[], estimatedTokens, availableTokens?, uncertain: bool, uncertaintyReasons: String[], expiresAt, digest}
Approval = {previewId, digest, editedSections: Section[], sourceAccounts: String[], destinationAccount, accessDigest, allowTransfer: bool, allowAccessChange: bool}
Scope = {conversationId} | {provider, model}
Policy = {scope: Scope, version, period, warn?, limit?, outputReserve, steerOutputReserve, sideOutputReserve, fallbackRequests, includeCacheReads: bool, strict: bool}
Amounts = {input?, cacheRead?, cacheWrite?, output?, reasoning?}
Usage = {turnId?, conversationId?, provider?, model?, measured: Amounts, estimated: Amounts, missing: String[], source: String[], provisional: u64, reserved: u64}

conversations.capabilities({}) -> Health
conversations.recoveryOptions({}) -> {challenge, expiresAt, affected: String[]}
conversations.recover({challenge, decision: reset, confirmed: bool}) -> Health
conversations.subscribeMembership({}) -> {membershipSeq}
conversations.unsubscribeMembership({}) -> Empty
conversations.targets({workspace, threadId?, agent?, account?}) -> {catalogRevision, choices: Choice[], missingAgents: String[]}
conversations.lookup({threadIds: String[0..128]}) -> {members: Member[], unbound: String[], membershipSeq}
conversations.open({ref: Ref, limit?}) -> {conversationId?, revision, seq, streams: NativeStream[], active?: Target, overlay: Overlay, pending: Op[], policies: Policy[], page: Page}
conversations.close({conversationId}) -> Empty
conversations.queued({conversationId, before?, limit?}) -> {entries: QueueEntry[], before?, seq}
conversations.labels({conversationId, before?, limit?}) -> {labels: Label[], before?}
conversations.setLabel({key: LabelKey, expectedRevision, evidenceDigest, enabled: bool}) -> Label
conversations.grants({conversationId, before?, limit?}) -> {grants: Grant[], before?}
conversations.revoke({grantId, expectedDigest}) -> Grant
conversations.policies({before?, limit?}) -> {policies: Policy[], before?, managedRoots, visibleRoots, measuredTurns, partialTurns}
conversations.items({before: Cursor, limit?}) -> Page
conversations.preview({ref: Ref, expectedRevision, target: Target, draftDigest, size: DraftSize, tier, tokenTarget?, operationId?, edits?: Section[]}) -> Preview
conversations.submit({ref: Ref, key: Key, expectedRevision?, target?: Target, mode?: ThreadSendMode, content: ContentBlock[], draftRevision, approval?: Approval, waitMode: wait|stop, transfer: review|omit}) -> Op
conversations.receipt({key: Key}) -> Op
conversations.stop({conversationId, bindingId, generation, runningTurnId?, operationId?}) -> {held: Op[], interruptRequested: bool}
conversations.cancel({action: Action, returnToDraft: bool}) -> {op: Op, returned?: Block[]}
conversations.release({action: Action, decision: proceed|continueWithoutResend|acceptSettings|returnReceived|replace|sendAgain, approval?: Approval, replacementKey?: Key, target?: Target, content?: Block[], duplicateRiskAccepted?: bool}) -> Op
conversations.continueAll({conversationId, expectedRevision, operationIds: String[]}) -> {released: Op[], remaining: Op[]}
conversations.usage({scope: Scope, period?, before?, limit?}) -> {totals: Usage, rows: Usage[], before?, coverageStart}
conversations.setBudget({ref?: Ref, expectedVersion, policy: Policy, reset: bool}) -> Policy
conversations.update({conversationId, expectedRevision, patch: Overlay}) -> {overlay: Overlay, revision}
conversations.membershipChanged = {membershipSeq, members: Member[], removedThreadIds: String[]}
conversations.changed = {conversationId, seq, revision, streams?: NativeStream[], op?: Op, marker?: Marker, overlay?: Overlay, usage?: Usage, queueChanged?: bool, invalidatePage?: bool}
```

Opening an unbound reference is read-only. Create its logical ID transactionally at initial submit or enrollment. A route-changing submit requires expectedRevision (zero at first bind). Plain sends bind to the confirmed route or FIFO tail under actor serialization without a revision precondition. Do not let a stale explicit target silently become a plain send. Controls compare operation ID and phase. Target replacements require current revision. Previews and approvals validate all source digests and permissions independently. Verify DraftSize against the actual payload at admission and use the stored snapshot for queued review. An edited preview needs a fresh digest. An expired approval or missing consent holds the operation. Explicit omission requires an omission warning when coverage is incomplete. Target lookup returns up to 512 cached choices with narrower account filtering on overflow. Label mutations resolve the source position and target under current local authority. Require a target exactly for destination scope and normalize it to the origin/account tuple. Reject stale evidence. Record a new revision and audit row in the same transaction and invalidate affected previews before reuse.

Queue retrieval is local, authorized and byte-paged. Fetch whole entries within the accepted per-message limit. Only expose actual submitted blocks to eligible viewers. Use the stable slot ID as a before-key under the snapshot sequence and refresh on a gap. Never include a proposed handoff before approval. Restore body and attachments to their original positions and handoff to its separate editor, never flatten via restore_draft. Persist a draft return idempotently under operation ID before returnReceived. See Appendix B for the compatible native projection. When canSteer is true CPUI invokes threads.steerQueued with the owning native threadId and queueId equal to slotId. Recheck eligibility in Core. Private handoff operations never expose steer. Desktop stop supplies the last observed turn ID when running. An omitted ID requests a queue hold only.

Use authenticated desktop-only event types outside exported ServerEvent. Subscribe to membership before batched lookups. Buffer subsequent events and apply only membershipSeq values newer than each lookup snapshot. On a gap resubscribe and refresh visible IDs, including removals. Closed conversations require no logical subscription. Open atomically registers the logical subscription and native subscriptions for the active, provisional, running and approval-bearing members, returning their individual sequence baselines with the snapshot. Historical members use paged reads. On set changes subscribe before publishing the replacement streams vector, buffer native events until its baselines arrive and release obsolete references after reconciliation. Each native gap reopens its own stream. Authorize every added stream independently. Pending candidate streams are visible only through the authorized desktop logical subscription until confirmed. A conversation seq gap reopens only that conversation. Close and disconnect release references without disturbing independent native subscribers. No logical or membership event consumes a thread sequence.

Only the authenticated desktop owner can obtain a single-use recovery challenge scoped to the current store and reset decision. Require explicit confirmation in the recovery screen, reject stale challenges, revalidate the store identity and record the decision. Revocation is idempotent and serialized with dispatch. Invalidate dependent queued approvals before returning. Once a write is fenced, report that revocation may be too late.

### Native contracts

```rust
// Methods added to Agent and Session respectively, with unsupported defaults
async fn prepare_target(&self, request: PrepareTarget, sink: EventSink) -> Result<Prepared>;
async fn submit_once(&self, blocks: Vec<ContentBlock>) -> Outcome;

struct PrepareTarget { cwd: PathBuf, native_id: Option<String>,
    model: String, options: BTreeMap<String, String> }
struct Prepared { session: Arc<dyn Session>, native_id: String, effective: Vec<ConfigOption>,
    model: String, supports_multiple_text: bool }
enum Outcome { Accepted(NativeProof), Rejected(AgentError), Unknown }
struct NativeProof { native_id: String, request_id: String,
    turn_id: Option<String>, user_uuid: Option<String> }
enum CounterKind { Delta, MessageSnapshot, TurnFinal, Cumulative, Occupancy }
struct Observation { stream: String,
    turn: Option<String>, request: Option<String>, event: Option<String>, position: Option<u64>,
    provider: Option<String>, model: Option<String>, source: String, kind: CounterKind,
    input: Option<u64>, cache_read: Option<u64>, cache_write: Option<u64>,
    output: Option<u64>, reasoning: Option<u64>, context: Option<u64>, window: Option<u64>,
    includes_read: Option<bool>, includes_write: Option<bool>, includes_reasoning: Option<bool>,
    reset: bool, at_ms: i64 }
```

Core resolves the agent instance and origin before prepare_target. Its session sink stamps raw observations, requests and proofs with binding ID, binding epoch, runtime generation and the owning attempt. Associate the native request ID via a pre-write sink notification. Reject stale callbacks against that mapping. Adapters supply only native identities, order, measurements and outcomes. Capture observations before legacy TokenUsage conversion. Rejection requires proof of non-execution. Independently proven partial execution counts as delivery with failure. Otherwise ambiguous write, lost reply or process exit maps to Unknown. The ACP rule above applies even if the remote error is correlated.

### Paging

Core clamps limits to 1–128. CPUI echoes an opaque cursor on Earlier. Core authenticates and decodes conversation, revision, segment, binding epoch, turn position, optional native key, exclusive ordinal, optional marker slot and snapshotSeq. Resolve each boundary for this snapshot through its verified anchor, using the position fallback for ACP, Devin and Antigravity. Never persist an ordinal as a segment boundary. Show a gap only when the anchor cannot be verified. Core maps each native segment to the same `threads.open` snapshot and `threads.items(threadId, before, limit, snapshotSeq, deferTerminalOutput=true)` semantics used by backend.rs. Use the native exclusive ordinal, clamp to the segment's half-open bounds, page backward until the segment start and then continue at the preceding segment's end using **its own** snapshot. Use a tagged slot cursor for a page ending on a marker so no native item is skipped. A cursor is validated against conversation revision and binding epoch, independent of streaming updates. On history_changed, invalidated snapshot or an unprovable anchor, reopen around the verified turn position or native key, keep selection and discard stale generations. Limit a response to four segment reads and return a continuation even for a sparse page. Never synchronously traverse the full history.

## Appendix B. Serialization, compatibility and failure rules

### First bind and actor lifetime

Create a mailbox lazily on first mutation, recover pending metadata before serving writes and reactivate on demand. Cap resident actors at 128 and ordinary commands at 64 per actor. Reserve eight control slots and coalesce state refreshes. Apply backpressure to proof producers outside native locks. Evict only idle actors without in-flight commands or live work after 60 seconds. Keep durable held entries addressable. At capacity return busy before accepting new work. Reserve recovery capacity for existing work before admitting new conversations.

1. A short membership gate issues a generation-fenced permit to each native mutator, including rollback, rewindFiles, setOption, cancelQueued, editQueued, steerQueued, all interrupt and clear paths, enqueue, inline and automatic drain, before `Thread::operations`. Mark first bind closing to new permits. Finish or reconcile in-flight sends, steer and drain before snapshotting. Do not wait for the whole running turn. An ambiguous in-flight write becomes an unknown predecessor. Duplicate or recoverOnly requests consult both receipt domains while transitioning.
2. Extend native queued entries at enqueue with original device, attempt key, mode and digest. With membership closed and prior permits drained, snapshot ordered queue IDs, digests, held state, history and option fingerprints, requests and receipts under operations and the short state lock. The history fingerprint is (history_since, current item count, last native key or explicit absent sentinel) within one native generation. Pair it with the option digest and mutation counter. history_since is an in-memory rebuild marker, never a durable anchor. Stage payloads outside locks. Immediately before authorizing the commit reacquire operations and state, compare live ordered IDs, content digests, held state, history and option fingerprints and mutation counter. Abort and resnapshot on mismatch. Drop locks but keep the exclusive membership permit through writer commit and publication, so no mutator can slip between validation and commit. Blocked callers then re-resolve membership and slot ID or return busy without claiming success. Import older entries ahead of B with their routes and original IDs, including held status. Copy accepted receipts as custody evidence only. Clear the native backing queue and publish the actor projection only after commit. A precommit abort leaves native custody untouched. After commit the database wins. A keyless entry gets a synthetic internal slot without a positive recovery claim. Never infer identity from text.
3. Bound sends never enter Thread.queue. Both send_queued and drain_queue require the caller to obtain a permit before locking, then verify its generation locally before popping. A bound wakeup posts an actor tick. A stale permit cannot dispatch after handover. Apply the same gate to the inline drain in send and manual steer. Only the actor owns pending order. Never steer a takeover. A plain active-route send can steer only with explicit steer, native support, no pending predecessor or change, no open approval, unambiguous accounting and a free dispatch slot. If a new plain send requests steer but is ineligible, queue it in order and show a notice. A separate steerQueued request for an existing ineligible entry returns busy and leaves it in place. Ordinary busy sends queue. Use a separate steer delivery key with the incremental reservation attached to its owning turn. An ambiguous managed steer leaves the runnable FIFO and enters unknown.
4. Wait drains pre-switch A entries in order. Stop is a priority control evaluated at switch admission or while waiting, even if earlier entries exist. Stop then switch atomically parks unsent A entries outside the runnable FIFO as editable Returned holds behind B, preserving their relative order. Revoke their original positive receipts in both stores before sending a turn-scoped interrupt without clear_queue. A late recoverOnly or repeat of that key reports returned via busy and never re-enqueues. Held items require explicit replacement or return to draft. No automatic delivery to A. The switch depends on the last dispatched entry after parking. Later submissions depend on the switch. An already dispatched entry requires normal proof reconciliation. Interrupt failure leaves work protected and B waiting. Plain stop preserves pending entries on hold. Unbound interrupt retains its baseline semantics.
5. The actor posts writer and worker commands and receives fenced results. It never waits for operations. Reserve before the irreversible write worker takes operations. Native lock order is operations then short state lock. Enter the agent Registry via Registry::enter outside operations. Never acquire the membership gate or Registry guard, await the writer or call back into the actor under either. Validate the in-flight token, snapshot the session and release both locks before runtime I/O on the managed path. A per-binding in-flight flag serializes writes until the result returns. Attach, detach, restart and idle release must respect this flag. Interrupt uses the running turn identity below. Request responses check the originating session, generation and request ID. A cancellation after the dispatch fence is potentially sent. Existing unbound workers may retain operations during I/O but must finish before transfer and cannot call the actor under lock.

Keep compact receipts for the lifetime of operation history, including superseded and cancelled entries. Use a random clientMessageId per logical intent with a store ID checked before admission, independent of device order. Store ID changes only on recovery or reset, never for connection churn. Exclude transport metadata from the canonical intent digest. Enforce uniqueness per authenticated device and retain the original digest and operation reference. Persist receipt and operation atomically. On duplicate return the same operation's current disposition even when two conversations commit out of order. Reject conflicting digests. Keep legacy thread-scoped hashed keys with their operations, without time eviction or a renewal cap. Require clientMessageId for managed legacy sends. Missing recoverOnly returns delivery_unknown. Never convert it into a fresh send.

### Queue projections

The logical queue includes held and returned entries. Its projection never participates in has_work(). Check native transport capacity before accepting a mirrored entry. Use the smallest applicable message limit including the 32 MiB MAX_MESSAGE_BYTES in server.rs. Budget the serialized UTF-8 JSON envelope, escaping, base64 and queue payload for both replacement events and open snapshots. Bound other snapshot content by paging. Return busy before custody if the projected queue cannot fit. Expose a stable slot ID, phase, reason and role-tagged blocks via queued. A replacement retains order but gets a distinct slot ID. Preserve migrated IDs, scoped to their original thread. Mirror only ordinary native-addressed messages including their holds, in FIFO order, as ThreadOpenResult.queue and complete ThreadEvent::Queue.messages. All authorized subscribers see the same projection and sequence. Publish a full replacement even when the visible list is unchanged if allocating a native sequence. The projection never dispatches.

Every takeover, entry carrying a handoff (even after approval), mixed-role review and scheduled operation without a destination binding stays in the desktop panel. Show a generic scoped notice without target, payload or source metadata when a private entry blocks the native queue. No paired edit, cancellation or steer may address a hidden entry, even with a guessed ID. Ordinary native text and attachments remain editable together. Only the desktop can restore role-tagged content.

The submitting authenticated device owns each ordinary slot. Persist its identity at acceptance and preserve it at migration. The desktop owner may manage all entries. Paired devices may edit, discard or steer their own mirrored entries only. Reject controls on another device's entry with unauthorized and “Only the submitting device or desktop can change this queued message”. Unknown-origin entries require desktop action. A device may discard its own unsent holds via cancelQueued even during a pending change or on a former member. Only the actual runnable FIFO head may be steered. Never bypass an invisible predecessor.

Precheck legacy sends under the gate. If budget, quota, permissions, policy, dependency or review already requires a hold, return busy with the specific reason before custody and leave the draft intact. A successful Empty acknowledges custody only. If a later change blocks drain, retain the entry, publish the queue and a scoped native notice, expose the reason on desktop and return busy on attempted steer. Never auto-route it. A legacy edit atomically cancels the slot by its immutable ID. The caller already has the original content from the native queue snapshot. On reply loss retain the terminal receipt and allow local recovery, never enqueue a duplicate.

### Canonical durable transitions

Phase is the following closed enum. The exact lowercase tokens below are also its wire and database values.

```text
Phase = queued | held | dispatching | confirmed | unknown | possible | settled | rejected | cancelled | superseded
```

The writer compares the current phase, attempt and required authority before each transaction. Publish only after commit. Structural changes increment conversation revision. Streaming and queue changes increment event sequence without invalidating the layout. Waiting and preparing are in-memory activities of queued work. Never write an intermediate phase just to report progress.

Hold reasons form a set, persisted as a sorted unique array in operation.reasons and surfaced as Op.reasons. Add reasons by union, clear only the condition actually resolved and release only when the set is empty and all guards pass. Keep mapped busy text concise on legacy clients. Continue all is limited to a FIFO prefix whose only reason is recovery. routeConfirmationRequired always requires an explicit individual target decision, even after recovery or late proof.

| From | Guard and destination | Atomic effect |
| --- | --- | --- |
| Absent | Unique authorized key and custody capacity → queued or held | Register operation, receipt, target, dependency, snapshot, order and known hold reason. Include migrated or parked entries and receipt revocations when applicable. |
| Absent or queued | Preflight complete, proof channel ready, idle head or eligible in-turn operation, policy and permissions current → dispatching | Record custody if new, exact digest, attempt, native identity, provisional boundary, approval audit and all reservations. Commit the potentially sent mark before one write. |
| queued | Waiting for barrier or preparing without external mutation → queued | No commit. Before any external option mutation or candidate creation, durably record before-image or creation intent while still queued. |
| queued | Predecessor failed, cancelled or possibly delivered (reason routeConfirmationRequired), stopped, stale preview, missing consent, quota, budget, changed live settings or failed restoration → held | Store reason, invalidate stale grants, restore staged settings if safe and freeze affected route until verified. Parking changes receipt disposition and dependent links. |
| held | Explicit release resolving all reasons → queued | Recheck current rights, refresh approval and dependency. A parked return requires replacement or draft return. Never resume solely on a timer. |
| held | Additional reason or partial resolution → held | Update the reason set atomically. Keep the slot and all unresolved barriers. |
| queued or held | Edit or explicit retarget → superseded plus new queued or held | Close old receipt, transfer order, link new key and rebind dependents only with explicit consent. |
| queued or held | Cancellation wins before fence → cancelled | Revoke custody, mark restore and optional draft handback pending, hold dependents. |
| queued, held or dispatching | Definite non-execution → rejected | Retire provisional segment if any, release unused reservation, require verified rollback, retain draft and hold dependents. |
| dispatching | Cancellation after fence → dispatching | Set cancellation flag once, interrupt only the matching running turn and reconcile. No rollback on silence. |
| dispatching | Live mismatch discovered after fence but proven before write → held | Invalidate attempt and provisional segment, release funds and require fresh review. With any doubt go to unknown. Normal preflight mismatches occur before the fence. |
| dispatching | Missing or ambiguous proof → unknown | Preserve provisional segment and reservation, freeze dependents. |
| dispatching or unknown | Proof → confirmed, or settled with terminal result | Promote provisional segment, commit user slot, verified coverage, active route, configuration, receipt and projection intent. For terminal proof also settle amounts and release reservation exactly once. |
| unknown | Definite non-execution → rejected | Apply rejection compensation and allow draft return. |
| unknown | Explicit continue without resending → possible | Convert exposure to a provisional charge once. Atomically mark queued dependents held with routeConfirmationRequired and add that reason to existing dependent holds. Require explicit route choice. Never advance coverage on uncertainty. |
| unknown | Explicit sendAgain with duplicateRiskAccepted, fresh key and selected target → possible plus new queued or held | Apply the same closure and dependency holds, then create one distinct replacement in the original order position. Check its key before phase checks on a repeated RPC. Revalidate consent, native idle and budget before dispatch. |
| possible | Explicit sendAgain after closure with the same guards → possible plus new queued or held | Preserve the original provisional charge. Record a single successor link and return it on duplicate. Reject another successor for the same decision. Do not permit a repeat after compaction without an explicitly supplied and reviewed replacement payload. |
| possible | Late proof → confirmed or settled, definitive non-execution → rejected | Correct historical slot and charge. On acceptance add the original transfer coverage idempotently for its exact source and destination epochs, including mapped verified prefixes. Update cached cursors in the same transaction. Mark unresolved mappings pending. Never alter newer routes, options, approvals or grants. Carry historical-only status through settlement. |
| confirmed | Terminal evidence → settled | Apply usage or provisional charge and release holds once. Cancel while running requests interrupt without changing phase. |
| rejected or cancelled | Return requested or acknowledged → same terminal phase | Idempotent handback by operation ID, clear payload only on acknowledged return or explicit discard. |
| possible, settled, superseded, rejected or cancelled | No pending compensation or return → same phase | Compact payload and before-images, preserving proof keys, receipt, provenance and usage. Keep unresolved evidence pointers for possible. |

A new idle send with no review, membership migration, option mutation or candidate creation uses **one** pre-write FULL transaction, combining initial custody, admission and dispatching. Stage files first. If admission fails, return a refusal without custody or atomically create a desktop hold. All other paths retain required durability boundaries. Do not claim one disk flush for blob writes or post-write settlement.

At startup rebuild membership, holds and outstanding exposure before enabling new writes. Apply these rules even if CPUI never received an acknowledgement.

| Stored phase | Restart action |
| --- | --- |
| queued | Reconcile staged changes, convert to held with recovery reason and require explicit continuation. Never restart waiting or preparing automatically. The desktop offers Continue all for explicitly listed plain, never-dispatched recovery holds. Validate the displayed IDs and route, release only an eligible FIFO prefix after user action and recheck admission at each head. Stop at any other hold, change of destination, option edit, attachment change or review requirement. |
| held | Preserve reason, revoke stale approvals, reconcile before-images and require an explicit decision. |
| dispatching | Convert to unknown before any possible write. Show provisional evidence. |
| unknown | Reconcile read-only evidence. Leave frozen until proof or an explicit exit. |
| confirmed | Resume observation only. Do not submit. Keep exposure until terminal evidence or verified idle with provisional settlement. |
| possible | Keep the historical provisional amount and late-proof key. Do not reactivate the route. |
| settled | Restore receipt and totals, finish pending projections only. |
| rejected or cancelled | Resume compensation or handback, never execution. |
| superseded | Return terminal receipt only. Recover the replacement independently. |

Any unset transition is rejected. On restore failure keep the flag set across restarts, block further dispatch and offer Accept current settings. The dispatcher checks pending restore flags before release, recording verified rollback or explicit acceptance of current settings. A deliberate repeat after possible is a separately confirmed new operation, never a transition back to queued on the original key.

### Native write matrix

Apply normal project, device and native capability checks first. Pending includes a switch, unsettled delivery, held order or recovery fence. A permitted operation still observes native idle and budget checks. The inactive column applies even during a pending switch. Reject tombstones with not_found. Read-only calls remain subject to visibility checks.

At legacy interrupt RPC ingress capture the named thread's current runningTurnId alongside runtime generation, before asynchronous lookup or queueing. Allocate a fresh runningTurnId for every native turn start, including autonomous turns. Use the owning attempt ID where known and a fresh Core token otherwise. Correlate native start echoes without replacing the token. Steering into the same turn keeps its token. Clear on terminal evidence. Plain stop also applies to an idle member. At Core ingress place a per-member stop barrier ahead of new dispatch fences. Atomically move that member's runnable unsent entries through the captured queue tail to held with reason stopped, including a preparing head. Publish the new queue before acknowledging. If no turn was running, issue no native interrupt. If the dispatch fence committed first, reconcile that attempt as potentially sent. The barrier and dispatch decision share the same serialization point. A legacy stop arriving after T2 starts targets T2, regardless of when the client sent it. For a running turn compare the captured identity and generation at the gate and immediately before the adapter writes the interrupt. Reject a changed identity with busy without undoing queue holds. Fence successor dispatch until the interrupt write resolves. Use native turn-targeted cancellation when available. For an untargeted runtime that can advance autonomously, reject a delayed stop if the adapter cannot safely address the captured turn. Never retarget a stale request. Apply this rule to desktop stop, stop-then-switch and cancellation too. Publish the runningTurnId in the desktop stream snapshot and on every turn boundary. Never accept a stale control from a previous connection.

| Legacy operation | Active, no switch | Active, pending | Inactive member |
| --- | --- | --- | --- |
| send, queue | Actor admission on named route | P | I |
| send with explicit steer | Steer if eligible, else queue with notice | P | I |
| steerQueued | Eligible head only, else busy | P | I |
| editQueued, cancelQueued | Authorized visible unsent slot | Same, including holds | Own visible holds or desktop |
| interrupt, respond | Exact running turn or original request | Same | Same, never retarget |
| setOption | Active option rules below, including during a turn | Narrowing only, else P | I |
| sideQuestion | Meter and admit only if supported | P | I |
| fork, rollback, rewindFiles apply | Idle, authorized and fenced | P | I |
| detach | Idle with descendant check | P | Idle with descendant check |
| update, project archive, acknowledgeFailure | Logical projection or member acknowledgement | Same | Same |
| setDeleted | Logical soft delete when idle, no physical fan-out | P | I |
| start | Independent new thread, no inherited route | Same | Same |

On the active member allow native setOption during a running turn whenever no older queued or held entry or other change conflicts. Keep the existing native capability checks. Record the confirmed effective settings, history and marker. A live change does not retroactively reassign costs. Never force detach while protected work is running.

Always admit a proven access reduction on the active member as a priority control, even during a switch or hold. Fence competing dispatch, invalidate incompatible approvals and update staged restoration targets so rollback cannot silently widen access. Revalidate waiting entries. If the adapter cannot apply it live, show the actual unmodified permissions and error, pause new submissions and offer stop. Never claim a reduction before native acknowledgement. Unknown or incomparable choices cannot use this exception.

P returns busy. Prefer “Held messages are waiting” when a hold blocks the head, with “Discard your held messages or continue on the desktop”. Use “Conversation change pending” for a switch. For non-narrowing setOption with earlier queued work return “Finish or cancel earlier messages first”. Never park an option mutation to apply later. I means busy with “Inactive conversation member”. Other busy messages identify a stale revision, key conflict, returned input, capacity, pending consent, changed preview, quota, budget, unmet dependency, option restore or unavailable permission comparison. Accepted holds return Op with phase held and reason plus mapped code. Refused requests return the existing ErrorCode and message. Use bad_request for malformed fields, missing required keys, unsupported content or model, unauthorized for caller or path denial, auth_required for agent sign-in, agent_unavailable for failed launch, not_resumable for unavailable native continuity, not_found for absent records or obsolete approvals, history_changed for stale pages, background_work for blocked restart, delivery_unknown for uncertain native acceptance or missing proof, internal for persistence failure. Stale runtime controls fail busy. A paired client receives no private target details.

## Appendix C. SQLite schema version 1

Migrate only a newly authorized empty v0 store in one exclusive transaction. Insert the marker ID before committing. Future migrations advance user_version one step at a time after a verified backup. Use checked nonnegative SQLite integers within i64 range for counters and reject overflow. BLOB values encode versioned Rust records from Appendix A, including provenance, bounds and missing values. Use canonical serialization for digests. Keep content only in payload or bounded, rebuildable local extracts.

```sql
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;
PRAGMA synchronous = FULL;
BEGIN EXCLUSIVE;
CREATE TABLE store(id TEXT PRIMARY KEY, membership_seq INTEGER NOT NULL);
INSERT INTO store VALUES(:marker_id, 0);
CREATE TABLE conversation(
 id TEXT PRIMARY KEY, workspace TEXT NOT NULL, worktree TEXT NOT NULL,
 anchor TEXT NOT NULL, active TEXT, revision INTEGER NOT NULL, seq INTEGER NOT NULL,
 next_slot INTEGER NOT NULL, overlay BLOB NOT NULL, projection_pending INTEGER NOT NULL);
CREATE TABLE binding(
 id TEXT PRIMARY KEY, cid TEXT NOT NULL REFERENCES conversation(id),
 agent TEXT NOT NULL, origin TEXT NOT NULL, account TEXT NOT NULL, native TEXT NOT NULL,
 thread TEXT NOT NULL, epoch INTEGER NOT NULL, model TEXT NOT NULL,
 options_snapshot BLOB NOT NULL, candidate INTEGER NOT NULL DEFAULT 0, tombstone INTEGER NOT NULL DEFAULT 0);
CREATE UNIQUE INDEX live_owner ON binding(agent,origin,account,native) WHERE tombstone=0;
CREATE INDEX by_thread ON binding(thread,origin);
CREATE INDEX members ON binding(cid,tombstone);
CREATE TABLE segment(
 cid TEXT NOT NULL REFERENCES conversation(id), number INTEGER NOT NULL,
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL,
 first_boundary BLOB NOT NULL, end_boundary BLOB, provisional_attempt TEXT UNIQUE,
 PRIMARY KEY(cid,number));
CREATE TABLE operation(
 id TEXT PRIMARY KEY, cid TEXT NOT NULL REFERENCES conversation(id), slot INTEGER NOT NULL, device TEXT NOT NULL, intent BLOB NOT NULL,
 cancel_requested INTEGER NOT NULL DEFAULT 0, predecessor TEXT, phase TEXT NOT NULL
 CHECK(phase IN ('queued','held','dispatching','confirmed','unknown','possible','settled','rejected','cancelled','superseded')),
 reasons BLOB NOT NULL, target BLOB NOT NULL, slot_id TEXT NOT NULL, return_pending INTEGER NOT NULL DEFAULT 0,
 dispatch_kind TEXT NOT NULL, owner_attempt TEXT, repeat_of TEXT UNIQUE REFERENCES operation(id),
 observed_update INTEGER NOT NULL DEFAULT 0, evidence_refs BLOB, historical_only INTEGER NOT NULL DEFAULT 0,
 attempt TEXT UNIQUE, generation INTEGER, before_image BLOB, payload BLOB,
 digest BLOB NOT NULL, handoff_bytes INTEGER, handoff_digest BLOB, proof BLOB, marker BLOB, approval BLOB, restore_pending INTEGER NOT NULL,
 binding TEXT REFERENCES binding(id), segment INTEGER, native_item TEXT, created_ms INTEGER NOT NULL);
CREATE UNIQUE INDEX slot_identity ON operation(cid,slot_id);
CREATE INDEX fifo ON operation(cid,slot,id);
CREATE INDEX pending ON operation(cid,phase,slot);
CREATE INDEX echoes ON operation(binding,native_item);
CREATE TABLE receipt(
 device TEXT NOT NULL, message TEXT NOT NULL, digest BLOB NOT NULL,
 op TEXT NOT NULL REFERENCES operation(id), status TEXT NOT NULL, PRIMARY KEY(device,message));
CREATE TABLE legacy_fence(
 device TEXT NOT NULL, thread TEXT NOT NULL, key_hash BLOB NOT NULL,
 op TEXT REFERENCES operation(id), status TEXT NOT NULL, digest BLOB, PRIMARY KEY(device,thread,key_hash));
CREATE TABLE catalog_stamp(cache_key TEXT PRIMARY KEY, digest BLOB NOT NULL, refreshed_ms INTEGER NOT NULL);
CREATE TABLE configuration(
 binding TEXT NOT NULL REFERENCES binding(id), revision INTEGER NOT NULL,
 op TEXT REFERENCES operation(id), effective BLOB NOT NULL, at_ms INTEGER NOT NULL,
 PRIMARY KEY(binding,revision));
CREATE TABLE transfer_grant(
 id TEXT PRIMARY KEY, op TEXT NOT NULL REFERENCES operation(id), destination BLOB NOT NULL,
 workspace TEXT NOT NULL, digest BLOB NOT NULL, issued_ms INTEGER NOT NULL, revoked_ms INTEGER);
CREATE INDEX grants_by_op ON transfer_grant(op,issued_ms);
CREATE TABLE provenance_set(id BLOB PRIMARY KEY);
CREATE TABLE source_account(
 set_id BLOB NOT NULL REFERENCES provenance_set(id), account TEXT NOT NULL,
 source_binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL,
 PRIMARY KEY(set_id,account,source_binding,epoch));
CREATE INDEX source_use ON source_account(account,set_id);
CREATE TABLE provenance_from(
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL,
 first_turn INTEGER NOT NULL, set_id BLOB NOT NULL REFERENCES provenance_set(id),
 PRIMARY KEY(binding,epoch,first_turn));
CREATE TABLE grant_source(
 grant_id TEXT NOT NULL REFERENCES transfer_grant(id), account TEXT NOT NULL,
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL, coverage BLOB NOT NULL,
 PRIMARY KEY(grant_id,account,binding,epoch));
CREATE TABLE audit(
 id INTEGER PRIMARY KEY, op TEXT REFERENCES operation(id), grant_id TEXT REFERENCES transfer_grant(id),
 action TEXT NOT NULL, device TEXT NOT NULL, digest BLOB, at_ms INTEGER NOT NULL);
CREATE INDEX audit_grant ON audit(grant_id,id);
CREATE TABLE blob_ref(
 op TEXT NOT NULL REFERENCES operation(id), block_no INTEGER NOT NULL,
 hash BLOB NOT NULL, bytes INTEGER NOT NULL, role TEXT NOT NULL, PRIMARY KEY(op,block_no));
CREATE INDEX pinned_blob ON blob_ref(hash);
CREATE TABLE turn_anchor(
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL,
 user_turn INTEGER NOT NULL CHECK(user_turn>0), native_key BLOB,
 profile TEXT NOT NULL, digest_version INTEGER NOT NULL, user_digest BLOB,
 verification TEXT NOT NULL CHECK(verification IN ('verified','pending','unverified')),
 text_map BLOB, evidence_key BLOB NOT NULL,
 PRIMARY KEY(binding,epoch,user_turn));
CREATE UNIQUE INDEX stable_turn ON turn_anchor(binding,epoch,native_key) WHERE native_key IS NOT NULL;
CREATE TABLE pending_anchor(
 attempt TEXT PRIMARY KEY REFERENCES operation(attempt), binding TEXT NOT NULL REFERENCES binding(id),
 epoch INTEGER NOT NULL, native_key BLOB, profile TEXT NOT NULL, digest_version INTEGER NOT NULL, user_digest BLOB, text_map BLOB,
 evidence BLOB NOT NULL);
CREATE TABLE prefix_origin(
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL,
 parent_binding TEXT NOT NULL REFERENCES binding(id), parent_epoch INTEGER NOT NULL,
 through_turn INTEGER NOT NULL, source_revision BLOB NOT NULL, restricted INTEGER NOT NULL,
 PRIMARY KEY(binding,epoch));
CREATE TABLE provenance_grant(
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL, first_turn INTEGER NOT NULL,
 grant_id TEXT NOT NULL REFERENCES transfer_grant(id),
 PRIMARY KEY(binding,epoch,first_turn,grant_id));
CREATE INDEX revoke_dependents ON provenance_grant(grant_id,binding,epoch);
CREATE TABLE context_label(
 binding TEXT NOT NULL, epoch INTEGER NOT NULL, user_turn INTEGER NOT NULL,
 kind TEXT NOT NULL, occurrence INTEGER NOT NULL,
 label TEXT NOT NULL CHECK(label IN ('pin','confirm','exclude')),
 scope TEXT NOT NULL, revision INTEGER NOT NULL, enabled INTEGER NOT NULL,
 evidence_digest BLOB NOT NULL, device TEXT NOT NULL, changed_ms INTEGER NOT NULL,
 audit_id INTEGER NOT NULL REFERENCES audit(id),
 PRIMARY KEY(binding,epoch,user_turn,kind,occurrence,label,scope),
 FOREIGN KEY(binding,epoch,user_turn) REFERENCES turn_anchor(binding,epoch,user_turn));
CREATE INDEX label_scope ON context_label(binding,epoch,scope,label,user_turn);
CREATE TABLE native_progress(
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL,
 verified_through INTEGER NOT NULL, resume_key BLOB, PRIMARY KEY(binding,epoch));
CREATE TABLE checkpoint(
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL,
 source TEXT NOT NULL REFERENCES binding(id), source_epoch INTEGER NOT NULL,
 transferred_through INTEGER NOT NULL, PRIMARY KEY(binding,epoch,source,source_epoch));
CREATE TABLE coverage(
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL,
 source TEXT NOT NULL REFERENCES binding(id), source_epoch INTEGER NOT NULL,
 lo INTEGER NOT NULL CHECK(lo>0), hi INTEGER NOT NULL CHECK(hi>=lo),
 kind TEXT NOT NULL, digest BLOB NOT NULL, delivery_turn INTEGER, verification TEXT NOT NULL, op TEXT NOT NULL REFERENCES operation(id),
 PRIMARY KEY(binding,epoch,source,source_epoch,lo,hi,kind,digest));
CREATE INDEX coverage_lookup ON coverage(binding,epoch,digest);
CREATE TABLE meter_cursor(
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL, stream TEXT NOT NULL,
 counter_reset INTEGER NOT NULL, position BLOB, high_water BLOB NOT NULL, dedup BLOB NOT NULL,
 PRIMARY KEY(binding,epoch,stream));
CREATE TABLE contribution(
 binding TEXT NOT NULL REFERENCES binding(id), epoch INTEGER NOT NULL, turn TEXT NOT NULL,
 model_key TEXT NOT NULL, cid TEXT NOT NULL REFERENCES conversation(id), at_ms INTEGER NOT NULL,
 attempt TEXT, amounts BLOB NOT NULL, evidence BLOB NOT NULL,
 request_count INTEGER CHECK(request_count>0), complete INTEGER NOT NULL, dispatch_kind TEXT NOT NULL,
 PRIMARY KEY(binding,epoch,turn,model_key));
CREATE INDEX model_turns ON contribution(model_key,at_ms,turn);
CREATE INDEX conversation_turns ON contribution(cid,at_ms,turn);
CREATE INDEX request_window ON contribution(binding,model_key,at_ms DESC,turn)
 WHERE complete=1 AND request_count IS NOT NULL AND dispatch_kind='turn';
CREATE TABLE policy(
 scope TEXT NOT NULL, period INTEGER NOT NULL, version INTEGER NOT NULL,
 config BLOB NOT NULL, start_ms INTEGER NOT NULL, end_ms INTEGER,
 spent BLOB NOT NULL, warned INTEGER NOT NULL, PRIMARY KEY(scope,period));
CREATE UNIQUE INDEX current_policy ON policy(scope) WHERE end_ms IS NULL;
CREATE TABLE reservation(
 attempt TEXT NOT NULL, scope TEXT NOT NULL, period INTEGER NOT NULL,
 owner_attempt TEXT NOT NULL, estimate INTEGER NOT NULL, observed INTEGER NOT NULL,
 PRIMARY KEY(attempt,scope), FOREIGN KEY(scope,period) REFERENCES policy(scope,period));
CREATE INDEX open_exposure ON reservation(scope,period);
CREATE INDEX turn_exposure ON reservation(scope,period,owner_attempt);
PRAGMA user_version = 1;
COMMIT;
```

Use one binding epoch for a native history continuity interval. The meter_cursor.counter_reset distinguishes an independent provider counter reset within that interval. A runtime generation fences callbacks. Running turn IDs additionally protect controls. Encode segment boundaries as position and optional stable key, a boundary after an anchored position, an explicit start/end sentinel or a provisional attempt. Persist anchors even when the extract database is discarded. For unsettled or incompletely indexed turns, retain pending evidence until the anchor can be verified. Do not use the digest as a unique key. Store text_map as prompt extents, run boundaries, imported range and imported digest under the reader profile. Bind each coverage row to its delivery turn when resolved. A pending row cannot advance the checkpoint. Prefix_origin records the verified cut for rollback or fork. Preserve inherited grant dependencies in provenance_grant. Deny forwarding if the parent prefix or dependency set is incomplete. Store context_label.scope as the reserved all-destinations tag or an origin-qualified destination key. Keep disabled revision tombstones for stale-edit detection.

At transfer, compute the sorted distinct union of origin tuples including inherited sources. Intern that immutable set by canonical digest, checking equality before reuse. Append provenance_from only when the inherited set changes, effective from the confirmed transfer's destination user turn inclusive. Resolve each later output by the greatest first_turn at or before its turn within the same binding epoch. Keep an immutable grant_source snapshot per grant. If the destination position is pending, block onward export until the change point is resolved. For an accepted but unsettled transfer, use its grant to restrict provisional output even before a turn anchor exists. Only verified inherited prefixes or newly verified origins are eligible for export after an epoch change. Never infer that prior material has no sources after a rewrite. Record grant, revocation, permission decision and settings changes with audit digests atomically. Recheck the grant at dispatch. Configuration rows track effective choices with native overlays authoritative.

Use a tagged native turn key for contribution.turn when verified. Otherwise use a tagged attempt ID for unknown, possible or provisional cost. Reconcile to the real key by replacing or merging the provisional row and adjusting rollups once in the same transaction. Do not count both. Store request_count only for a proven count of distinct requests. Missing remains NULL. Query the 32 most recent complete main turns for that binding and model via request_window. Exclude side prompts, separate steer records and provisional duplicates. Sum reservation increments per owner_attempt and record observed group spend only on the owner row.

Use a separate disposable private `conversation-extracts.db` with normal sync for derived extracts. Cache an evidence key, role, provenance reference and bounded excerpt. Check source epoch, digest and grant state on use. Discard stale or missing entries and rebuild incrementally through authorized readers. A cache hit never grants permission.

```sql
CREATE TABLE extract(
 binding TEXT NOT NULL, epoch INTEGER NOT NULL, user_turn INTEGER NOT NULL,
 kind TEXT NOT NULL, occurrence INTEGER NOT NULL, revision INTEGER NOT NULL,
 role TEXT NOT NULL, source_op TEXT, digest BLOB NOT NULL, excerpt BLOB NOT NULL,
 PRIMARY KEY(binding,epoch,user_turn,kind,occurrence));
CREATE INDEX recent_extracts ON extract(binding,epoch,user_turn DESC);
```

The writer validates active membership and the unique runnable owner of a slot on every transition. Operation markers, receipts and turn contributions share the history lifetime. Terminal compaction drops payloads, temporary before-images and sensitive preview content. Grant metadata never contains the submitted text. Record the chosen policy periods per turn in contribution evidence so late adjustments hit their original periods. Persist checkpoints and provisional contributions together at bounded intervals and immediately on settlement or dispatch barriers. Deduplicate by monotone source position or bounded per-turn event identities. Hold ambiguous, unbounded unordered deltas for reconciliation instead of dropping the replay fence. After a crash keep exposure until authoritative reconciliation or explicit provisional closure. Rebuild extracts and in-memory display aggregates asynchronously from native evidence and indexed contributions respectively. Keep admission totals in the durable writer transaction.

## Implementation amendments after [D5](evidence/conversation-takeover/d5-reviewer-report.md)

These rules take precedence over D4 including the example schema and wire types.

1. Settle live positions by reader boundaries. Codex uses native turn IDs, Claude counts each non-synthetic, non-injected top-level user entry, ACP counts replay user messages, Devin counts user input nodes and Antigravity follows its replay merges. Certify V6 for steering, mid-turn input and Kiro merges across restart.
2. Apply the verified UTF-8 handoff byte range during both extraction and rendering of merged live ACP echoes and replay. Include two text blocks followed by a file mention in V3 and echo certification.
3. Compare generation, history_since, user prompt count and last user prompt key, option digest and mutation counter at first bind. Ignore assistant deltas. Stop preempts binding and invalidates its snapshot before retry.
4. Replace label occurrence identity with a native evidence key (call ID or message ID plus block index), falling back to kind, occurrence and evidence digest. Persist extractor version. Unmatched exclusions cover the entire turn until revalidated.
5. Reserve remaining exposure under the destination model before a running model change. Reject the change if admission fails.
6. Key cumulative meter cursors by binding, stream and counter reset. Only contributions carry the history epoch.
7. Publish a scoped native hold notice at stop. A caller with stop rights can discard entries held solely for stopped after rechecking scope.
8. Verify matching same-position digests with continuity checks. Require certification for mismatch as rewrite evidence and identical runtime and reader versions for a missing key.
9. Recovery accepts explicit continue, stopped accepts resume or discard, returned requires explicit resubmission and routeConfirmationRequired requires destination approval. Resolve each reason independently. Serialize prompt submission, attach, detach and restart. Allow approvals, interrupts and eligible options during proof waits. Stop marks committed dispatch for cancellation and interrupts on start. Deduplicate rewrites by durable rollback ID or first divergent anchor digest. The 32 MiB inbound frame cap is a conservative outbound sizing target.

## Implementation amendments after C5

The user approved automatic handoff selection and subsequently specified about 32,000 estimated tokens for a short task and a maximum of 196,000 for a complex task. These replace the manual presets in the earlier proposal. The original D4 approval remains historical. This amendment is for the final implementation review.

* An ordinary switch sends no handoff settings. No token controls occupy the composer. Existing voluntary conversation and model policies remain effective. Native recovery is preferred. A later decision of the user removed the separate permission and sharing decisions: Send is the consent to both, see [SECURITY.md](../SECURITY.md). The access of the conversation goes along and does not grow, apart from the two exceptions named there, and the settings are compared right before the message is written. Statements about reviews and approvals of a switch in the proposal above no longer apply. The unmodified current input is never a candidate for history truncation.
* A longer available history, a request for earlier context, eight or more tool, plan or notice items, twelve or more user items or more than 96 KiB of sampled user text selects the complex ceiling. The recorded destination headroom and remaining budget can lower either ceiling. The JSON-lines envelope has a separate 640 KiB limit. These are maximums. No padding or model call is performed to reach them. A provider may report no usable window, reject a large message, or internally compact its native context.
* Read the current bounded window and at most four earlier member tails. The main window starts at 192 items. A client can extend it by 192 items up to three times with `historyPages`. The desktop does not. Include up to four early user items from the first addressable 128 entries. Memory-resident and locally paged evidence are supported. Skip unavailable earlier sources with a warning. Never fall back to a replay process during preview.
* Protect recent user text, early goal candidates and a representative entry from each evidence category before spending the balance. Distinguish user text, prior agent assertions, plan suggestions, permission outcomes, failure evidence and file changes. Long historical quotes may be shortened with visible omission markers. Historical pictures and files contribute counts only. Current attachments keep their original order and bytes. No heuristic infers that a user approved a model assertion.
* The preview cache holds one set of projected sections keyed by bounded source projections, their profiles, destination, coverage, route revision, permissions and available capacity. Reuse is limited to 90 seconds. Submit validates a fresh snapshot and checks the approval digest including the current body, selected target, settings and requested scope. An edit or stale proof cannot silently select a previous model.
* Current limits include bounded fallback coverage for partial histories without stable timestamps, uncertainty about dormant provider context, no general native replay index for cold non-Codex members, and no full isolation of provisional native threads. See [the C5 response](evidence/conversation-takeover/c5-response.md) for remaining differences from the original design.

## Implementation amendments after C6

This revision follows the [sixth review](evidence/conversation-takeover/c6-reviewer-report.md). The user extended independent code review to twelve rounds. Design approval remains at D5.

1. Use priority to select evidence. Then group older members before the current source and restore native order within each group. A user correction therefore follows the original instruction. A member can be revisited. Its native order does not establish a global clock across different providers. Mark shortened, approved excerpts separately so that returning to the same destination can skip that excerpt without claiming coverage of the original text.
2. Use the 32,000 ceiling for new destinations or missing occupancy. Discard a window reported for a different model. For a known window reserve one quarter, with a 16,000 minimum capped at half the window. If occupancy is missing, assume only half the window is free. Subtract the work reserve and 64 tokens, divide by 1.25, then subtract the full current submission estimate. Never trim the current input. Apply the tighter of the resulting allowance, history ceiling, envelope byte limit and applicable budget. The UI reports estimated size, spare allowance, available window and reserve when known. Unknown capacity can still cause a provider refusal.
3. Model policies apply to managed operations only. This deliberately changes D4 automatic enrollment and V7. Saving a conversation policy or using takeover can enroll a thread. Opening a new native session alone does not. Show current enrollment and managed over visible native roots on demand. This preserves the unbound path and does not impose any provider-wide limit.
4. Make the membership set available before slow recovery. A cold operation may wait for that set. After a clean shutdown skip the full integrity scan. Use incremental reclamation where supported. Keep receipts and original history. If a post-send write fails, retry the local transaction once, never the provider. Report uncertainty when persistence cannot be confirmed. Keep the new member under guard and try to recover its pending binding. Validate prior reservations before further switches.

See the [implementation response and verification record](evidence/conversation-takeover/c6-response.md) for experimental limits and unresolved differences.

## Implementation amendments after C7

* An unbound thread enters management through approved takeover or a positive warning or pause threshold. An empty, zero or reset-only policy does not enroll it. The desktop explains queued follow-ups, retained input on Stop, message IDs for paired devices and desktop recovery before enrollment. Clearing the thresholds later leaves receipts and membership intact. There is no per-member undo.
* Restore immediate edit and cancel for native queue entries. While the entry is steering, return busy without waiting for its send lock. Hold a pending takeover queue on Stop even before the first binding. Direct recovery instructions to the desktop.
* Check membership before taking the rollback operations lock. Do not wait for an unfinished ledger open to mark a clean exit. Drain up to 128 pages on incremental stores. Older stores can reuse free pages without shrinking.
* Keep listening for a correlated provider reply after a successful send and a failed receipt write. The local repair can update the pending operation without resubmitting the prompt.

The [C7 response](evidence/conversation-takeover/c7-response.md) lists scope options for the unified timeline, cold history and provisional visibility. None has been accepted as a release limitation.

## Implementation amendments after C8

The user selected implementation of all three items in [the C7 scope discussion](evidence/conversation-takeover/c7-response.md). They remain acceptance requirements. See the [C8 implementation and evidence](evidence/conversation-takeover/c8-response.md) and the [supplement](evidence/conversation-takeover/c8-codex-supplement.md).

* Group native members under a stable root. The sidebar resolves the active recipient. Native drafts, approvals and message IDs stay with their original threads. Prepend older segments in the primary list with provenance, cursor paging and generation checks. When returning to a previous native session, skip its duplicate prefix in the live renderer.
* For non-Codex departures keep a bounded projection of already filtered evidence in local SQLite. Include original ordinals and occurrence keys. Check the member and workspace before reading. Remove the projection on rollback or member removal. Continue to use paged Codex history where available. The timeline prefers the record that an agent such as Claude or Pi keeps on disk, once the account, workspace and thread match those of the departure. It shows the projection, marked as an excerpt, only when that record cannot be read. No cold-history read may start a provider solely for handoff. Missing or incomplete evidence is disclosed and is never authority for new permissions.
* A new native destination is desktop-only until delivery evidence or explicit desktop resolution. Persist the restriction before calling the provider. Narrow an initially unknown destination to its exact ID when available. Paired devices must pass the same visibility checks for typed reads, other thread operations, listings, search and live or replayed events.
* Managed submissions require a separate turn. Recheck the destination under the send lock and again after attach. A queued follow-up is journaled before draining. Keep a single dispatch writer while allowing older, independently correlated unknown results to block future dispatch. Refuse detach with queued managed entries and reset during a takeover. Keep uncertain side-question costs provisional.
* Restore selected destinations and exact takeover content across restart. A restored choice always requires fresh preview and consent. Validate the operation key and phase before completing a draft. A string resembling an envelope is ordinary user content unless the recorded byte range and digest both match.

The current user instruction calls for incremental regression testing. The validation log identifies the targeted cases separately from earlier baseline runs.

## Performance changes after integration

1. Timeline reads use a separate version for segment, membership, route and history changes. Follow-ups, side questions and budget updates leave historical cursors valid. A changed cursor triggers a single fresh read while existing rows stay on screen.
2. Narrowing a provisional visibility restriction leaves the desktop navigation generation intact. Confirmation advertises the affected thread. The desktop still checks ownership of a late switch response.
3. Keep durable admission before native dispatch. Reserve the writer before releasing the operation lock. A positive synchronous native receipt allows acknowledgement before that ordered settlement finishes. A failed transaction is retried locally and unresolved writes are repaired as uncertain. A crash before settlement never authorizes an automatic resend.
4. For unchanged resident previews, reuse redacted evidence only after validating the actor, source revision, account, options, permissions, budget room and delivery coverage. For cold history include the account in the scope and preserve omissions. Recognize inserted history only with a matching byte range and digest.

See the [original measurements](evidence/conversation-takeover/post-c8-performance-review.md) and [targeted retest](evidence/conversation-takeover/post-c8-optimization.md).
