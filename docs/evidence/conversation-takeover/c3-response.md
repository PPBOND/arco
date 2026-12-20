# C3 implementation response for C4

This is an implementation response to the [redacted C3 report](c3-reviewer-report.md). Independent implementation reviews remain at [3 of 6](code-review.md). The design review counter remains at 5 of 6. No implementation session has issued an independent verdict.

## Snapshot and build clarification

C3 reviewed tracked diff 82d2c131…843ded6. After the C2 handoff the user separately authorized vm2 compilation and tests and requested a Rust upgrade. That work overlapped the C3 review window. The earlier [verification record](vm2-verification.md) describes the actual split. Linux compilation and Windows GNU cross-compilation ran on vm2. Windows executed the transferred test harness and product, using isolated fixture profiles. No Windows-host Cargo build ran. Four new ordered attempts to reach the designated NAS endpoints in this round all ended before SSH authentication. The vm2 run supplies supplementary evidence. It does not satisfy the separate NAS benchmarking requirement.

C4 should examine the entire tree, including these differences from C3.

* [application.rs](../../../apps/windows-cpui/src/application.rs) handles refreshed context under Pending::Sent. [completions.rs](../../../apps/windows-cpui/src/completions.rs) fixes the collapsed budget controls and tests consent. [conversation_open_tests.rs](../../../apps/windows-cpui/src/conversation_open_tests.rs) separately completes simulated option discovery after asserting history loading has ended. This fifth file changed after the four-file observation.
* [descendants.rs](../../../crates/arco-agent-api/src/process/descendants.rs) changes forced termination order on Unix. The recorded leader is signalled before its tracked children. This prevents a waiting parent from reporting normal success while the watchdog kills its children. Birth identity checks remain. Graceful stop timing and Windows job objects are unchanged. Reparenting can now occur earlier. The process fixture covers normal and detached descendants.
* [Claude session.rs](../../../crates/arco-agent-claude/src/session.rs) can wait for bounded process exit and redacted stderr on a broken write pipe. A diagnostic changes the error from Internal to AgentUnavailable. Without a diagnostic the original I/O error remains. This affects unbound sessions too, including control requests. The existing retry policy for authentication errors does not apply to that error. The fake Claude crash test exercises the diagnostic path.

## Findings and evidence

The [Core implementation](../../../crates/arco-core/src/conversation.rs), [shared wire types](../../../crates/arco-proto/src/conversation.rs) and [adapter contract](../../../crates/arco-agent-api/src/lib.rs) contain the changes below.

| ID | Response and regression coverage |
| --- | --- |
| C3-01 | Verified the corrected submit branch and its stale_takeover_requests_a_preview_without_reusing_consent regression. Compiled Core tests, the standalone Windows library harness and desktop product separately. |
| C3-02 | Extract terminal command, exit code, filtered output tail, tool diagnostics, error notices and resolved permission choices. Unknown exit is explicit. handoff_keeps_exit_errors_and_permission_outcomes_in_quoted_sections covers nonzero exit, missing exit, error notice and cancellation. |
| C3-03 | Process users first and newest first within the bounded window. Only the newest plan snapshot contributes. newest_user_beats_dense_history_without_inferring_decisions covers a dense history. |
| C3-04 | User quotations outrank failures, changes, commands, plans and assistant text. Removed keyword-based decision claims. The dense-history case includes a question containing must and confirmed. |
| C3-05 | JSON lines carry source agent and model, role and quoted text. Newlines inside quotes are escaped. The editor updates section text separately and clears transfer consent on edits. Core validates the envelope and labels before dispatch. The command fixture includes a forged header. |
| C3-06 | Evidence keys use source identity, ordinal, occurrence, kind and digest, independent of runtime-generated item and turn IDs. The dense-history case changes ACP IDs and checks suppression. Reordered native positions can still cause a repeat. |
| C3-07 | Codex reports acceptance on a successful correlated turn/start with an ID. ACP success and confirmed cancellation use the reply channel. Claude result usage can establish execution even on a failed turn. Existing native turn proofs remain available. Unproven writes do not establish coverage. |
| C3-08 | Strip structured handoffs before extraction, including merged echoes. Legacy prefixes use stored digests across phases. Local forks record an origin. Earlier workspace members can contribute a bounded preview instead of relabelling imported blocks. merged_import_and_fork_never_turn_quotes_into_user_requirements covers the envelope. |
| C3-09 | Persist the approved handoff and ordered body in private custody. A late rejection can hold a switched route, emit a scoped notice and require a member choice. Recovery keeps context separate. rejected_takeover_holds_both_routes_and_preserves_recovery covers the hold. |
| C3-10 | Managed thread title selection skips the recognized handoff block and starts with the body. |
| C3-11 | A newly attributed endpoint can rebase a decreased Codex counter. A repeated endpoint cannot reset the interval. new_turn_counter_drop_rebases_then_counts_the_next_delta checks recovery. |
| C3-12 | Schema 3 preserves existing reasons, adds a recovery reason, releases orphan reserves without upgrading possible to confirmed and clears superseded custody. Uncertain records remain private until reconciled or explicitly resolved. |
| C3-13 | Redact matched credentials in place and reject sensitive edited quotations at dispatch. credentials_are_removed_without_dropping_the_goal covers assignments, token formats, URLs and a benign discussion. This is a heuristic. |
| C3-14 | The preview discloses possible paired-device, log and provider visibility. The segment reader and native document renderer distinguish handoff quotes from the body, including merged text. |
| C3-15 | The RPC worker owns preview completion across disconnects. Core generates a key when omitted, bounds the wait and removes the waiting record. The cancellable reservation fixture covers cleanup. |
| C3-16 | Redacted host names, forwarded ports, private skill digest, transcript paths and session IDs. Private originals were copied to ignored local storage and checked before redaction. The original C3 SHA-256 is f1fa804a9ef7d0ea5b6e9610aec6b80c2b6145940b2cb7637e38d2d02667d9af. |
| C3-17 | Finalization excludes already attributed operations from awaiting. Duplicate attribution inserts are idempotent. Repeated native proof fixtures check replay safety. |
| C3-18 | ACP correlated success remains proof after local close. Ambiguity cannot downgrade settled. Received reconciles an unknown route under the original revision and choice guard. late_received_reconciles_without_overwriting_a_user_choice exercises both choices. |
| C3-19 | Preserve the original ordered body for unedited resubmission, while displaying a separate editable draft. The recovered-handoff and interleaved-block CPUI tests check whitespace and boundaries. Editing the projection returns to ordinary composer serialization. |

## Remaining differences

Cross-tool previews consult up to four earlier members in the same workspace, using bounded native tails. This is incomplete for very old sources, unverified external forks and transitive account grants. Effective access is checked using reported controls before a managed write. A provider that exposes no controls cannot be independently verified. Fresh preview can prepare a session. Multi-hop provenance, pins and a complete membership event API remain below the approved design.

The native segment browser still does not replace every native sidebar row. Provisional destinations and prompts can be visible to authorized paired callers. Unknown fresh sessions without an ID require inspection. Matching still uses a dispatch ordinal when there is no direct identity proof. The counter model lacks complete provider-specific cache creation and strict enforcement. Unmeasured terminal costs retain a provisional estimate. The [corrected C2 response](c2-response.md) explains earlier overstatements.

## Verification and frozen handoff

The user-authorized vm2 host had four logical CPUs and 7.5 GiB RAM. Verification used the isolated Rust 1.100.1 image with MinGW POSIX and the pinned patched CPUI tree 3cabd194c0f51ae60f7a53acb7bdfeeed16062de. Cargo jobs were capped at three for the initial Windows build and two per final build. The remote-vm skill and machine load were checked before launches. The same isolated source directory and previously prepared web bundle were reused. Checksums matched all 240 Rust, TOML and Cargo lockfile inputs before the final build and again after compilation. The source manifest SHA-256 is dd1b5b6c3ce9b27861506eaa02e9e370d47e0ae2728056f970387b9a903bd00d.

| Stage | Result |
| --- | --- |
| Compilation | Core with all features and lib test target compiled. Independent Windows GNU release test harness and desktop product both compiled. The pinned CPUI SDK emitted two missing-field-documentation warnings. |
| Linux execution | 524 passed, 0 failed, 13 ignored including 259 Core passes. The focused conversation suite had 30 passes and one ignored benchmark, counted only once. Separate process transport, Codex, ACP, Claude and WebSocket fixtures passed. |
| Windows execution | 655 passed, 0 failed, 17 ignored on Windows with one test thread and isolated home directories. 107 frames exported. Checked the preview frame, consent controls, stale review, interleaved block recovery and separation of prior handoff context. |
| Product smoke | Separate instance of the transferred 1.1.0 release executable with disposable replay data. Ready, history rows and agents markers appeared. Window responsive, exit 0. The original running instance remained in place. |
| Static checks | Clippy completed with the existing collapsible-if and type-complexity warnings. Rust formatting, both locks, 16 RPC names, links and tracked plus disposable-index whitespace checked. |
| Unverified | No live provider usage, NAS A/B sampling, native billing calibration, installation or publication. Fixtures cannot establish live-agent guarantees. |

The following commands describe the build and test split. Linux and Windows binaries used separate profiles. The two Windows executables were SHA-256 checked on transfer before execution.

~~~sh
cargo test --locked -j 2 -p arco-core --all-features --lib --no-run
cargo test --locked -j 2 -p arco-proto -p arco-agent-api -p arco-agent-codex -p arco-agent-claude -p arco-agent-acp -p arco-core --all-features --no-fail-fast -- --test-threads=2
cargo test --locked --release --no-run --target x86_64-pc-windows-gnu --manifest-path apps/windows-cpui/Cargo.toml --lib -j 2
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop -j 2
~~~

| Frozen component | SHA-256 |
| --- | --- |
| Tracked git diff --binary, 31 files, +2277/-91 | 780ddb3417018f38270ed943115914b00bd619416f3ba040e581e6cf053a7a39 |
| Untracked Core conversation.rs | a70cb8a30a8cda41556a60e7e83e0d259d827d3b9416df402636534be077c27d |
| Untracked protocol conversation.rs | f1fba26cf018fe17310c0a8764f3cc8a915ad2433e2099b71ec885afd6c3d86f |
| Unchanged design with D5 amendments | 574c664f266755fbf8a0f1a679697ddc19c8c9b6ca9924abc329b836a0602ed3 |
| CPUI test binary | 07b08691f11e9b5c2462c2eea6f4cb0fc86ca50121457cf45a0f0c21581af6f9 |
| Desktop release executable | 2cdec665f2be3a61cb737034bc29ece453fe7880b88d997fed8a390a037c2ac2 |

Base revision d47a1dc2852aa2d6fee03e96546c2f3b40294087. The project and step prohibit committing. The worktree is handed off uncommitted. No writer or build process was left running by this implementation session.
