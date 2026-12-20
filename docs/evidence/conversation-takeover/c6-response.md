# Arco 1.1.0 implementation response to C6

This is the implementer's response for independent C7 review. [C6](c6-reviewer-report.md) found three major and nine minor issues. [The code review ledger](code-review.md) counts six of twelve. The five design rounds are separate. C6 used Claude Code with claude-opus-5-5 on all 112 requests and all 338 model fields. Every request asked for max effort. Actual server effort was unobservable. No reviewer was launched here.

The input tracked diff and both untracked Rust files matched the [C5 freeze](c5-response.md). The C6 report SHA-256 matched 7f7414ba238f854988bf7afe3730ccbb1e4f429833677e3e9a7821c957f4b45c. Before this response, the working review ledger hashed to 7f2dea00edb4a7d5d31e692a3d3e42d41e5df8feaa50b1bd1884c749fce87aac. The return note gave 87ca7775…0d53. The cause of the difference is unknown. The existing six reviews were retained. The return to implementation succeeded.

## Findings and evidence

The changes are in [Core](../../../crates/arco-core/src/conversation.rs), [sessions](../../../crates/arco-core/src/sessions.rs), [storage](../../../crates/arco-core/src/storage.rs), [Rust protocol](../../../crates/arco-proto/src/conversation.rs), [desktop RPC](../../../crates/arco-core/src/server/rpc.rs), [application](../../../apps/windows-cpui/src/application.rs), [composer and Usage](../../../apps/windows-cpui/src/completions.rs) and [UI fixtures](../../../apps/windows-cpui/src/project_picker_tests.rs). The [C6 amendments](../../conversation-takeover.md#implementation-amendments-after-c6), [API](../../API.md) and [security notes](../../../SECURITY.md) specify the resulting boundaries.

| ID | Change and remaining limit | Check |
| --- | --- | --- |
| C6-01 | Select by priority, then sort by member group, native ordinal and occurrence. The envelope declares oldest first within each source and places the current member last. Readers still recognize old envelopes. Revisited members do not share a proven global timeline. | selection_priority_never_reverses_a_user_correction verifies the rendered order PostgreSQL → SQLite → tests, an older source, and the old header. |
| C6-02 | handoff_capacity applies the short ceiling to unknown capacity. A known window reserves space for work and applies a 25% margin to estimated input. The approval binds the result. Recheck a resumed target before writing. | handoff_limits_unknown_and_resumed_destinations_without_touching_the_body covers unknown, overfull, small and large windows and a model mismatch. With 200k total, 30k occupied and 10k current input, 50k is reserved and a 150k handoff cannot fit. The computed history allowance is 85,948. This is arithmetic with synthetic counters. |
| C6-03 | Chose the reviewer's explicit managed-only coverage alternative. No enrollment on an ordinary new start. Show managed and visible native root counts and current enrollment in Usage. The count is a local catalog snapshot, not account spending. No polling or catalog count on the ordinary send path. | coverage_counts_only_visible_catalog_roots_and_distinguishes_unmanaged_starts exercises 1 of 2 eligible roots. unbound_option_change_ignores_exhausted_managed_model and long_model_budget_list_pages_and_preserves_the_draft exercise the scope and UI. |
| C6-04 | Early membership readiness separates unbound actions from integrity and recovery. During a cold start all callers can still wait for the membership index. Clean shutdown attempts incremental vacuum and checkpoint. On dirty, legacy or unmarked open, verify integrity. No receipt deletion or bulk rewrite. | unbound_dispatch_does_not_wait_for_integrity_or_ledger_recovery, startup_repairs_stale_membership_backup_without_reset and unbound_threads_ignore_a_damaged_ledger_and_managed_auth_is_single_shot. Large-ledger startup timing is outstanding. |
| C6-05 | Display estimated handoff size, spare allowance, known headroom and work reserve. Update threshold feedback on edits. Latch dispatch warnings in the receipt transaction and notify after success. | warning_threshold_matches_admission_and_latches_once_for_a_takeover and cross_tool_preview_requires_both_consents_and_preserves_the_body. |
| C6-06 | Desktop-only activeMember resolves the current native member without sending. The UI can navigate from the inactive member. It ignores stale replies, preserves drafts, and offers Usage for recovery. | inactive_route_refusal_links_to_active_thread_and_keeps_draft plus usage_popover_dismisses_without_changing_the_draft. |
| C6-07 | Track a reviewed shortened quote with a distinct anchor derived from the original evidence. Edits cannot prove unchanged delivery. The omitted part stays in native history. | approved_shortened_quotes_do_not_reappear_when_the_budget_changes and edited_repeated_sections_cannot_prove_both_occurrences. |
| C6-08 | Filter bounded failure output before either tail cut. Omit oversized logs and orphan key endings. Filtering cannot guarantee detection of an unidentified secret fragment. | redact_entire_pem_before_both_tail_boundaries and credentials_are_removed_without_dropping_the_goal use synthetic evidence only. |
| C6-09 | Restore native fork success and attachment if overlay persistence fails. Record the metadata failure. The missing ancestry may require repair. | native_fork_stays_attached_when_overlay_write_fails uses a fake native session and a deliberately unwritable fixture state path. |
| C6-10 | Check interrupted reservations and staged owner keys before staging another body and in the idle preparation path. Return Busy with recovery instructions. | reservation_wait_is_cancellable_and_releases_the_saved_body checks a competing attempt, a single retained body and cancellation cleanup. |
| C6-11 | Retry the idempotent local transaction once without retrying the native request. On persistence failure after native success, hold membership, attempt a pending binding backup, report DeliveryUnknown and repair on subsequent ledger access. Double failure of both durable stores can only be guarded in memory until restart. | retrying_a_ledger_record_is_local_and_repair_never_replays_the_provider fault-injects local rollback and repeated repair. Power loss and dual disk failures remain untested. |
| C6-12 | Ran both format checks, strict workspace Clippy and all-feature workspace tests. Addressed existing lints and formatting. The pinned CPUI preparation verifies the prior tree before applying a formatting-only patch and verifies the resulting tree. No browser binding or provider business logic was moved to scripts. | Commands and results below. The Windows SDK still emits two nonfatal missing field documentation warnings in scroll.rs. |

## Corrections to earlier evidence

* Before this fix every send, option change and side question could wait for the entire ledger open. The ordinary fast path in the C5 description applied only after readiness.
* C5 imposed no window test on a fresh destination and reserved only 1,024 tokens on a resumed one. The old budget caption implied wider coverage than the implementation. C5 also sliced a failure tail before redaction.
* Large recovery files are synced inside the open transaction before committing the reference. This can extend the serialized write time.
* Only the root dependency constraint was linked to Rust 1.91 compatibility. The CPUI lock changes and cssparser-macros are separate. The Windows package retains its own toolchain requirement.
* C5 references to the final sixth round predate the extension. The handoff candidate still has the C1-02 protocol subset, C1-08 bounded cold-history coverage and C1-11 native visibility differences. Newly created members can appear to authorized paired clients before delivery confirmation. The timeline retains separate native rows. This step adds no independent multi-model fan-out.

## Build and verification on the candidate

The Windows shell was verified as PowerShell 7.7.1. The four ordered NAS entries failed before authentication on both checks. On recheck three closed and one timed out. The user authorized vm2. The current remote-vm skill was reread and checked before remote work. Host load, free memory, running tasks, container and working path were checked. This was a four-logical-CPU, 7,678 MiB host with isolated build directories and a temporary Debian container. The build and CI tools used Rust 1.100.1 and Windows GNU. A separate offline toolchain exercised the root minimum at 1.91.1. No Windows build was run locally. All 82 tracked or added non-document inputs in the change set matched the build tree by SHA-256.

~~~sh
node apps/windows-cpui/prepare-sdk.mjs
cargo fmt --all -- --check
cargo fmt --manifest-path apps/windows-cpui/Cargo.toml -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo +1.91.1 test --locked --offline -j 1 -p arco-core --all-features --lib -- --test-threads=2
cargo +1.91.1 test --locked --offline --lib -p arco-core --all-features -j 1 --config profile.test.package.arco-core.opt-level=2 conversation::tests::adaptive_window_observation -- --ignored --exact --nocapture --test-threads=1
cargo test --locked --release --target x86_64-pc-windows-gnu --manifest-path apps/windows-cpui/Cargo.toml --lib --no-run -j 2
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop -j 2
~~~

| Scope | Observed result |
| --- | --- |
| Format and lints | Both checks passed after baseline formatting, including the pinned SDK. Strict workspace Clippy passed. SDK preparation succeeded twice on the same prepared checkout. |
| Workspace | All-feature test targets built. The Linux run recorded 573 passes, zero failures and 15 ignored. Includes Core, protocol, stores, fake providers, transport and WebSocket fixtures. |
| Minimum Rust | Core compiled with the locked dependencies on 1.91.1. 279 passed, zero failed and seven ignored. These overlap the workspace run. |
| Web checks | Frozen dependency install, typecheck, i18n check and production build passed on vm2. Browser bindings and protocol version stayed unchanged. Paired-client interoperability is outstanding. |
| Windows compilation | CPUI release test executable and release desktop executable both built on vm2. The optimized test build took 5m32s and the desktop build 7m16s with overlapping jobs. |
| Windows execution | Verified transferred binary run on Windows in a disposable profile with a single test thread. 669 passed, zero failed and 17 ignored in 58.77 s. A preliminary six-test run also passed. CPUI fixtures rendered 154 PNGs. Inspected consent, managed scope, inactive routing and narrow composer frames. Separate one-round light and dark panel exercises each recorded 25 surfaces with nonnegative warm open and close samples and no reported error. |
| Windows startup | Ran the actual desktop executable with --new-instance on isolated replay data. The process reported ready, rows and agents at 879.3, 880.9 and 1035.1 ms. It responded, created no conversation ledger before interaction and exited with code zero. Observed startup peak working set was 62,644,224 bytes. |
| Packaging | NSIS produced an unsigned x64 setup with Windows product and file versions 1.1.0. A fresh, network-disabled Wine container installed it silently. The installed executable compared byte-for-byte equal to the release build. Silent uninstall removed the executable. Wine printed XDG_RUNTIME_DIR diagnostics and returned success. Both transferred files matched the source hashes. No real installation was replaced. |

### Small synthetic observations

The Core observation used Rust 1.91.1 with package opt-level 2 on vm2. Each row has 25 samples of resident projection, selection and rendering, using a 192-entry tail plus early evidence. Values count the selected sections before destination capacity, consent and framing. The separate Windows CPUI test at 1440×900 alternated two fixture threads, with four cold and six warm visits per size. No real provider account was used. Jobs overlapped. The observations are unsuitable for release comparisons.

| Synthetic history rows | Core p50 / p95 µs | Estimated section tokens | Windows cold open median ms | Windows warm switch p50 / p95 ms |
| ---: | ---: | ---: | ---: | ---: |
| 16 | 645 / 675 | 3,331 | — | — |
| 192 | — | — | 18.775 | 6.836 / 8.680 |
| 700 | 7,631 / 7,882 | 40,896 | 16.514 | 5.622 / 14.904 |
| 10,000 | 7,604 / 7,880 | 40,961 | 20.759 | 3.929 / 6.771 |

The observations do not include real switch RPC and model latency, first-message overhead, peak switch memory or billed token deltas. Run the matched NAS comparison against 1.0 with SMT load and physical-core affinity recorded before final validation. Also outstanding are low-cost real managed CLI turns and interrupted delivery, paired 1.0/1.1 clients, real Windows input and tray behavior, installation, upgrade, downgrade and removal on actual Windows. Preserve original profiles. Use disposable data.

Private logs for local verification remain in the ignored .orchestra/c6 folder. The logs folder contains c6-format-final, c6-clippy-final, c6-suite, c6-msrv, c6-sdk, c6-web, c6-windows, c6-desktop, c6-setup, c6-install and c6-observe with exit codes. Native runs are in verified, panels-light, panels-dark, open-switch and smoke. Earlier probe logs preserve the initial format and lint failures.

## C7 review snapshot

Base d47a1dc2852aa2d6fee03e96546c2f3b40294087. The binary diff covers tracked files only. Four additional non-document files and the amended design are listed separately. No commit, tag, push or publication.

| Input or artifact | SHA-256 |
| --- | --- |
| Tracked git diff --binary, 81 files, +7406/-1136 | 77be9ed17c413a4297ddec33518ab59606e0492164bf1697e5b30586a68a5338 |
| Core conversation.rs | 7687451a264348b32e069b312990900fdc4eda97dead7aaad50cd3e51a3308d3 |
| Protocol conversation.rs | de982b583955d7c7abc75eebf2921fd58d21becda2cd329347429c718676a8cf |
| Design with C6 amendments | 9139cd084ca884f99288ff46e7d14bcd0d8c2c525be77576fac090ba74999336 |
| third_party/cpui/rustfmt.patch | 72905ccea48a551e6131867eb1c935cddc2ea77398dbd30690a946f199580564 |
| apps/windows-cpui/tests/rustfmt.toml | 0ede1c6e4cdc242b6de97d202f3bf965aabdf079000d2e08b3c5fb72e0488ef5 |
| CPUI test executable | 77e38ac4070094b64516dfdb81c5dea2902261f57aff2115b1ca0b6167f31202 |
| Desktop executable | 4516489c13359372f2705da058f9696dd2ee0538120326cc56242869b24f6d35 |
| Arco-1.1.0-windows-x64-setup.exe, 13,027,565 bytes | 507f6621af8521780969a83ae0b114e40ec47965b020c75b20dd74f7c0b1633d |
