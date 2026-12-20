# Arco 1.1.0 implementation response to C7

[Review C7](c7-reviewer-report.md) remains CHANGES REQUIRED. Seven of twelve independent code rounds are complete. The [review ledger](code-review.md) records Claude Code with claude-opus-5-5 in 127/127 requests and 370/370 model fields. All 127 requests sent max effort. Effective server effort is unobservable. The reviewer disclosed a temporary helper outside the worktree. No reviewer was launched during implementation. The design count stays at D5.

The incoming tracked diff matched the C6 fingerprint 77be9ed1…5338. The original review report SHA-256 was b6d1082f88bf61776e9f4adda836c6992a971fb3a16b468684fe19920e70b79d. The incoming review ledger was 27007c475ceb820d5e97f84e288b27de7e4abc5f15eb7adae897ca4eb4bc53ae. Removing only its appended workflow result paragraph in memory and restoring the final newline reproduced the return note hash e3820e613a7da488c8b8273a4ddd9666053ac155cf0f07f95ccc23bde50fbbfa. That paragraph remains in the ledger.

## Open scope decisions

All three earlier major findings remain open pending a user decision. No acceptance is inferred from prior approval of D4, the 32k/196k ceilings, the extended review count or the managed-only budget decision. The options below were submitted to the user. Estimates are rough engineering days including regression work, without scheduling independent reviews.

| Finding | Current 1.1 limitation if explicitly accepted | Implementation option and estimate |
| --- | --- | --- |
| C1-02 | One native row per member and a secondary segment view in Usage. No single continuous primary timeline. | Add a stable logical row and cursor-paged merged timeline, with member provenance, retained drafts, approvals and native deep links. Exercise member deletion, archive, restart and reconnect. 4–7 days. |
| C1-08 | Up to four previous members contribute 32 items each when resident or locally pageable through Codex. A cold non-Codex member can be omitted with notice. | Add bounded read-only adapters or incrementally maintained projections for supported histories. Check revisions, permission boundaries and A→B→C after restart. If a provider offers no usable history, disclose the gap. 3–5 days. |
| C1-11 | Before confirmation, authorized paired devices can see a new native candidate and respond to its approvals. | Persist provisional ownership before exposing the candidate. Gate catalog, search, open, pushes, approvals and reconnect. Publish after confirmation and quarantine ambiguous delivery until resolved. 2–4 days. |

The return explicitly calls for options and estimates before any major redesign. None of these is reclassified as a minor issue or a user-approved limitation.

## Changes and regression evidence

| Finding | Implementation | Evidence or residual qualification |
| --- | --- | --- |
| C7-01 | [reclaim_pages](../../../crates/arco-core/src/conversation.rs) drains the result-producing incremental vacuum statement through completion on open and clean finish. | incremental_vacuum_drains_the_batch_and_preserves_legacy_stores creates more than 128 free pages and observes exactly 128 reclaimed in incremental mode. Older stores with no pointer map reuse pages without shrinking. Converting those files requires a full rewrite, deliberately avoided during startup and shutdown. The C6 batch had advanced only one step. |
| C7-02 | [Rollback](../../../crates/arco-core/src/sessions.rs) checks membership under the route gate before taking operations. It invalidates managed coverage only after history checks pass. The invalidation helper also returns early for nonmembers. | unbound_dispatch_does_not_wait_for_integrity_or_ledger_recovery keeps the ready gate closed, verifies completion for unbound invalidation and verifies the managed wait. This corrects the broad C6 fast path claim. |
| C7-03 | Skip clean finish if startup is unfinished, the ledger is damaged or its connection is in use. An open guard marks damage and publishes both readiness gates on unwind. The shutdown timeout identifies Core as well as agents. | interrupted_open_releases_waiters_and_shutdown_skips_unready_store injects an unwind and checks readiness flags. An interrupted open can still require the next launch to check integrity. This is a deterministic gate test. Large dirty-ledger timing remains outstanding. |
| C7-04 | A native queue edit or cancel checks and removes under the timeline lock without joining the operations queue. Managed or journaled entries stay ordered behind operations. | native_queue_edits_are_immediate_during_a_slow_steer verifies busy and independent removal. The [WebSocket fixture](../../../crates/arco-core/tests/websocket.rs) uses a [suspended fake steer](../../../crates/arco-core/tests/fixtures/mod.rs) while the other socket checks both busy responses before release. |
| C7-05 | [Windows guide](../../../apps/windows-cpui/README.md) and [notices](../../../third_party/cpui/README.md) now document 1.1.0, the formatting patch, both tree versions and preserving SDK changes on return to 1.0. | A private temporary Git index on vm2 reversed the patch from 3f86b5bc… to 3cabd194… and applied it back. The original index was rechecked. This verifies source compatibility of the patch only. |
| C7-06 | Ignore blank and zero policies on unbound threads, including reset. Disclose ongoing management in first-switch preview and before saving the first conversation policy. Sending an explicit steer into an active managed queue emits an informational notice. | empty_policy_does_not_enroll_and_managed_steer_explains_queueing checks no ledger creation, then queue and notice. CPUI tests cover both disclosures. Clearing thresholds keeps management. No unenroll control was added. Idle alone cannot prove earlier receipts, late usage and pending recovery are safe to abandon. A future detach would require durable receipt retention and an explicit route disposition. |
| C7-07 | [API](../../API.md) restores native held-queue behavior and the reservation exception. [Security](../../../SECURITY.md) states the actual stopped-flag exception. Messages direct paired clients to desktop recovery and describe the discard option. | Native queue, managed queue, rejection and reservation cases plus desktop routing fixtures. No paired permission expansion or browser binding change. |
| C6-11 residue | Keep the ACP reply receiver on the successful-native, failed-receipt path. Start processing after the pending destination repair attempt. No additional provider send. | repaired_dispatch_consumes_buffered_acp_ack_and_rejection injects queued Received and Rejected replies and checks both resulting phases. Persistent inability to write either store remains a recovery risk. |

## Verification and handoff to C8

Windows PowerShell 7.7.1 was verified. All four ordered NAS SSH connections closed before authentication. The user-authorized vm2 host was checked for load, path, prior inputs, free RAM and container jobs. The remote-vm skill was checked again before remote jobs. The existing disposable source copy started at the C6 Core and protocol hashes. All 85 changed non-document inputs and SDK guides compared against the remote source matched. No host packages were changed. The transient Debian container used the 1.100.1 Windows GNU image, four logical CPUs, 7,678 MiB host RAM and two jobs per release build. Windows release builds overlapped. No compilation ran on the Windows workstation.

| Check | Result |
| --- | --- |
| SDK and browser | prepare-sdk.mjs, frozen pnpm install, typecheck, check:i18n and build passed. Disposable index round trip matched both SDK trees. |
| Formatting and lints | Both workspace and CPUI format checks and strict all-feature workspace Clippy passed again after adding the two-client regression. |
| Linux execution | Final all-feature workspace run passed 578, failed 0, ignored 15. The WebSocket harness passed with the suspended steer. Core alone passed 284, failed 0 and ignored 7 on both 1.100.1 and 1.91.1. Counts overlap. |
| Windows compilation | CPUI optimized test program and desktop release compiled separately on vm2 in 6m16s and 7m17s. Existing SDK scroll field documentation warnings remain. |
| Windows execution | The verified binary on Windows passed 669, failed 0 and ignored 17 in 59.75 seconds with disposable data. First-switch disclosure and budget disclosure fixtures passed and the rendered frames were inspected. The supplemental light panel test completed. The interrupted dark run is excluded. |
| Desktop startup | A separate release process using replay data reached ready, rows and agents at 744.2, 745.5 and 755.1 ms, responded, created no ledger before interaction and exited normally. Startup peak working set was 43,814,912 bytes. This single observation measures neither takeover nor provider performance. |
| Setup | Unsigned x64 product version 1.1.0. Network-disabled Wine silent install matched the desktop binary byte for byte. Uninstall removed it. Wine emitted XDG_RUNTIME_DIR diagnostics. Both exit codes were zero. The transferred package and desktop hashes matched. |

~~~sh
cargo fmt --all -- --check
cargo fmt --manifest-path apps/windows-cpui/Cargo.toml -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo +1.91.1 test --locked --offline -j 1 -p arco-core --all-features --lib -- --test-threads=2
cargo test --locked --release --target x86_64-pc-windows-gnu --manifest-path apps/windows-cpui/Cargo.toml --lib --no-run -j 2
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop -j 2
~~~

Private logs remain under .orchestra/c7/logs, verified and smoke. NAS matched-core 1.0 comparisons, live managed CLI paths, paired browser interoperability, real Windows interaction and actual installation, upgrade, downgrade and removal remain outstanding. No publication, tag, push or commit. The implementation is frozen for C8 on base d47a1dc2852aa2d6fee03e96546c2f3b40294087.

| Input | SHA-256 |
| --- | --- |
| Tracked git diff --binary, 84 files +7578/-1146 | bab6f0e68ad593b54ba9180230a08aed42f865646b1ee1460bfd109d655cb8c7 |
| Core conversation.rs | b76b6ec240323fb911adfdc3f004c7eebcc5c5dfa42e6d6198db9472fb9795e2 |
| Protocol conversation.rs | 8960d7d31278e3e9c7f6ccf1a6d813ee6f2f4e27d5df2432136528d0569db359 |
| Design after C7 | 044bcfe2546c1c7021b17ca135b334ef5cb6f90d02feaf79f09778afe513427f |
| third_party/cpui/rustfmt.patch | 72905ccea48a551e6131867eb1c935cddc2ea77398dbd30690a946f199580564 |
| apps/windows-cpui/tests/rustfmt.toml | 0ede1c6e4cdc242b6de97d202f3bf965aabdf079000d2e08b3c5fb72e0488ef5 |
| CPUI test program | 7fcd5a709f8f6a7695659828f4be99eb1835b0a7e6ca31864b982e73d91b6a62 |
| Windows desktop | 4cec5f0fa4295f3f85552b74b8a7ea1bb15f5297edb1f1659400e4828f1c8c0c |
| Setup, 13,017,653 bytes | 09798e820fd56677e8649da9bd8d71429384a0e4ce7bdeb872209dc2eb153d18 |
