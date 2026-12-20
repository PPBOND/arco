# Arco 1.1.0 post-C8 implementation and incremental verification

This candidate addresses the [C8 review](c8-reviewer-report.md) and [supplemental findings](c8-codex-supplement.md). C8 counts once in the [review ledger](code-review.md). It used Claude Code, claude-opus-5-5 in 91/91 requests with max requested. The separate supplemental session reports Codex gpt-6.3-astra at xhigh. Server effort is unobservable. No new reviewer or workflow step was started here.

The user chose implementation of all three outstanding requirements. The original 84-file tracked diff remained bab6f0e6…b8c7 while review was active. Work began in an isolated copy. After the reviews finished, the baseline and every source input were checked again before transferring 20 Rust files. The [design](../../conversation-takeover.md#implementation-amendments-after-c8), [desktop API](../../API.md) and [security notes](../../../SECURITY.md) describe the resulting behavior.

## Scope and evidence

| Item | Change and verification |
| --- | --- |
| C1-02 | Desktop-only bindings resolve each member to a stable root and active recipient. The [sidebar model](../../../apps/windows-cpui/src/sidebar_model.rs) groups loaded members. The [chat list](../../../apps/windows-cpui/src/lib.rs) and [continuity state](../../../apps/windows-cpui/src/continuity.rs) prepend previous native segments and exclude an overlapping live prefix. Tests check A→B→A grouping, stale revisions, stale page replies, draft retention and actual visible text. |
| C1-08 | [Core](../../../crates/arco-core/src/conversation.rs) captures redacted sections on non-Codex departures. Reopen reads them with member and workspace checks and no agent registry. A cold segment and binding fixture checks the order and native cutoff. The projection survives reopen and is removed with membership or invalidated on rollback. |
| C1-11 | The [visibility marker](../../../crates/arco-core/src/home.rs) precedes native creation. [Server](../../../crates/arco-core/src/server.rs) and [RPC](../../../crates/arco-core/src/server/rpc.rs) checks cover direct requests, typed history reads, approval IDs, active and catalog lists, search and event delivery. Tests check persistence across restart, narrowing to a single ID, release by receipt and filtering of a request and catalog event. |

Boundaries for C9 verification include partial member pages, rapid switching and the visibility gap before a native ID is known. During that gap the destination agent can be temporarily unavailable to paired callers. In that period a mixed batch of events may be suppressed. The desktop remains able to process approvals. Project activity counts are aggregate metadata. A proof or explicit reconciliation can trigger resync. A failed durable write can leave the restriction in place.

Past segments render role-labelled text excerpts. Native originals are retained. The desktop stops extending a window after 2,048 entries or 4 MiB and offers segment history in Usage. Non-Codex cold reads use the last captured projection, with a 384 KiB selection allowance and a 1 MiB serialized limit. Prior sources still have a bounded fan-in. An earlier build may have no projection for a member until the next departure. Changes made externally after capture need a refreshed native session. These cases need explicit omission handling in follow-up review. No promise of lossless replay of every historical attachment, tool or formatting detail is made.

## Original C8 findings

| ID | Implementation and check |
| --- | --- |
| C8-01 | ACP refuses both generic and Kiro steering under SINGLE_SUBMISSION before writing. Kiro marks steering writes. Codex refuses managed steering before reserving a local user message. Targeted Kiro and Codex fake servers observed busy and legacy steering. |
| C8-02 | Takeover never enters the normal native queue path. A busy destination fails before attach or during the final locked check. The race fixture verifies an active target and a nonempty queue leave no takeover entry behind. |
| C8-03 | Retry local settlement, side and hold writes once. Remember failed settlements and reservation cleanup in process and repair before the next ledger action. An injected write failure checks conversion to unknown without provider replay. Guard queue custody deletion by the phase update count. Previously unrepairable disk damage may still require storage recovery. |
| C8-04 | Defer managed drain until the queued receipt commits. The idle-gap test checks FIFO and no spurious hold. |
| C8-05 | Use a lifecycle gate for takeover and reset. Reject outstanding operations, reservations, route guards, pending bindings and provisional destinations during reset. The fixture exercises the exclusive gate. |
| C8-06 | Require the operations lock for the reservation compare-and-swap. The fixture holds a drain lock, verifies refusal and checks success after release. |
| C8-07 | Refuse detach even with force while managed entries remain. The race test checks the original entry survives. |

## Supplemental findings

| ID | Implementation and check |
| --- | --- |
| C8-S01 | Preserve exact takeover text blocks and ordering in pending and recovery saves. Preserve keys when recovery lookup fails. The file fixture loads interleaved UTF-8 and file blocks with a newer draft. |
| C8-S02 | Persist the selected destination with the draft, mark selection changes dirty and restore no consent. Normal preview revalidates the target. File round trip checks retention. |
| C8-S03 | Serialize option admission and mutation, reject managed queue conflicts and recheck stored model and agent before dispatch. A conflicting queue is held. A real two-device model race remains to be exercised. |
| C8-S04 | Separate the single dispatch writer constraint from unresolved delivery. Recheck pending delivery before queue dispatch and takeover commit. Exercise an older ambiguous receipt arriving while a second writer exists. |
| C8-S05 | Validate typed operation identity and phase. Failed, uncertain and mismatched results no longer complete the pending draft as successful. The CPUI receipt matrix covers missing and mismatched operations and every phase. |
| C8-S06 | Check explicit model responses for managed Codex starts before submitting the turn. A conflicting synthetic response is rejected. The same fixture exercises ordinary native starts. |
| C8-S07 | Keep possible side costs after delivery uncertainty. Test retained model and conversation exposure and explicit closure. |
| C8-S08 | A destination selection blocks typed /btw with guidance to deselect. The fixture verifies no side RPC and no main send. |
| C8-S09 | Use the selected destination's image capability at paste, drop and final validation. The target fixture checks the capability change. Delayed OS drag and drop still needs real input verification. |
| C8-S10 | Distinguish duplicate display labels by model and option ID in mentions. The confirmation and chip tooltip expose those identifiers. Grouped completion and picker tests passed. Dedicated multi-account visual coverage remains outstanding. |
| C8-S11 | Core verifies the generated byte range and digest before supplying reference context separately from draft blocks. Tests cover literal envelope-shaped text, a wrong digest, a UTF-8 suffix, separate context and interleaved recovery. |

## Incremental validation

PowerShell 7.7.1 and the assigned worktree were verified first. The four ordered NAS SSH attempts closed before authentication. The user authorized vm2. The remote-vm skill and host load, memory, container and path were rechecked before jobs. A disposable copy of the C7 source snapshot under a private mount isolated the new inputs. The build container used Rust 1.100.1 on a four-logical-CPU host with 7,678 MiB RAM. Parallelism was two per build. Linux checks used an isolated profile. Windows GNU outputs were built remotely and transferred with SHA-256 verification.

The initial isolated Core run, before the incremental-only instruction, passed 286 tests with seven ignored. That early snapshot predates the delivery changes. Initial compilation identified a moved snapshot and an ambiguous collection type, both fixed. Subsequent executions used focused filters. Test counts overlap between iterations. No full workspace or full CPUI test run was requested or performed for this candidate.

| Area | Verification |
| --- | --- |
| Core | c8p-delta 12 passed. c8p-score 17 passed. c8p-core4 15 passed, 283 filtered. c8p-bindings 4 passed, 296 filtered. The last two runs include the consent recovery, unknown writer race, cost retention, cold segment and paired request checks. |
| Adapters | Filtered fake_acp managed-steer and fake_app_server managed-steer passed. The synthetic Codex harness additionally observed the conflicting-model rejection. No live account was contacted. |
| Lints | Strict Clippy passed on the changed Core, ACP and Codex libraries. The Windows SDK has the existing two missing field documentation warnings. |
| Windows | Compiled the test executable separately with the CPUI crate at opt-level 0. First focused selection 6 passed. The expanded selection ran 16 cases on Windows in a disposable profile in 11.07 s, 675 filtered out. Inspected the rendered prior-member messages above the live session. The desktop release build took 6m26s. Two additional Core test bodies were added after the release build started. No product logic changed after its inputs were copied. |

~~~sh
cargo test --locked --offline -p arco-core --lib --all-features -- takeover_ cold_non_codex candidate_is_private route_survives model_budget unbound_option reservation_wait managed_queue --test-threads=2
cargo test --locked --offline -p arco-core --lib --all-features -- logical_timeline paired_candidate candidate_is_private cold_non_codex --test-threads=2
cargo test --locked --offline -p arco-agent-acp --test fake_acp -- managed-steer
cargo test --locked --offline -p arco-agent-codex --test fake_app_server -- managed-steer
cargo clippy --locked --offline --lib -p arco-core -p arco-agent-codex -p arco-agent-acp --all-features -- -D warnings
cargo test --locked --release --target x86_64-pc-windows-gnu --manifest-path apps/windows-cpui/Cargo.toml --lib --no-run -j 2 --config profile.release.package.arco-windows-cpui.opt-level=0
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop -j 2
~~~

Windows test arguments were `--test-threads=1 logical_sidebar logical_history inactive_route_refusal cross_tool_preview earlier_handoff selected_target_keeps takeover_ recovered_handoff held_draft_retains invalid_send_results recovering_the_original_send mentions_show_grouped existing_model_menu`. Logs are local under the ignored .orchestra/c8-prep folder. Matched-core NAS A/B measurements, live providers, two real paired clients and native Windows input and installer lifecycle are still outstanding. These checks do not establish exactly-once service guarantees.

### Installer and replay smoke

The unsigned setup reports product version 1.1.0. Installation into a disposable network-disabled Wine prefix produced the byte-identical executable and silent removal removed it. Wine printed XDG_RUNTIME_DIR diagnostics. Both jobs returned zero. After transfer, both SHA-256 hashes matched. A separate Windows release process with a disposable replay profile reported ready, rows and agents at 1250.8, 1252.6 and 1460.5 ms. The window responded and the process exited normally. The startup sample reached 44,904,448 bytes of peak working set. This was a single startup check, unrelated to matched takeover performance.

## Candidate fingerprint

Base d47a1dc2852aa2d6fee03e96546c2f3b40294087. No commit, tag, push or publication.

| Component | SHA-256 |
| --- | --- |
| Tracked git diff --binary, 85 files +8343/-1218 | 9041d2d0eb702e3bbea429f1ab0bc89e0cf1cacf26c3bac78eb339770a96b032 |
| CPUI continuity.rs | 207f85bb3fb35a2d4923fb32628629e4e5a0c20ee4a59c17468eb6fb379ff2d3 |
| Core conversation.rs | 2308045e2b1d47529e09395c23b336707b441d643bc9036192ed627156153377 |
| Protocol conversation.rs | 73a048661820281d0774fe2ee2fd0eeedae7df11bd24759fe71975bc920dc119 |
| Design after C8 | 91db63ff3f02944b40df53b34764317a50caea5cda9ba2934158e0c6a7cae03f |
| third_party/cpui/rustfmt.patch | 72905ccea48a551e6131867eb1c935cddc2ea77398dbd30690a946f199580564 |
| apps/windows-cpui/tests/rustfmt.toml | 0ede1c6e4cdc242b6de97d202f3bf965aabdf079000d2e08b3c5fb72e0488ef5 |
| Windows test executable | 0acc9390c133f016f62400109b4f1e76078ae8d8715411001aec04fd57e0bb20 |
| Desktop executable | 4ab1c3eff09d24150b95a765b74c1a2af35e47be26830315f0788c19908f8577 |
| Unsigned 1.1.0 x64 setup, 13,015,708 bytes | e25fa8f6bd3f0eb17b9bf2571cc77bf0718504f1f8ad88c797385802434cb865 |
