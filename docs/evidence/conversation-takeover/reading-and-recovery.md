# Recovery, model selection and reading performance

13 December 2026 UTC. Follow-up to the independent recovery recheck. This work does not change the workflow review count.

## Changes and verification criteria

| Case | Invariant | Regression evidence |
| --- | --- | --- |
| R1 | A managed write must match the admitted agent, account, native ID, model and approved access. A failed restore must leave the draft unsent. | In the restart fixture, A was limited to one token after selecting B. B restoration failed. Two attempts returned `bad_request`. The rejected operation contributed zero, with A and B still at 201 estimated tokens each after the first attempt. The positive control restored B and the first follow-up raised B to 402. |
| R2 | Pre-write cancellation and entry into the adapter are mutually exclusive. An interrupt after entry cannot promise non-delivery. | The slow settings fixture delayed each change by 1.3 seconds. Cancellation won, the operation returned busy and the adapter restored A without a new prompt. The Rust gate regression exercises both winners and a second attempted write. |
| R3 | A route change and its segment boundaries commit together. Selecting the active member again is idempotent. | After a missing native receipt on B → A, sends stayed gated. Choosing A closed B at 7 and opened A at 3004. The timeline returned four rows before and after a follow-up. Rust coverage includes choosing either member and late evidence. |
| R4 | A rejected write followed by a failed rollback keeps a durable route hold until the user chooses a destination. | With rollback rejected, the next send returned busy and the provider observed no follow-up. With rollback successful, the next send reached A. The recovery panel distinguishes the current model from the saved model. |
| R5 | Only the recorded originating position and the stored digest can identify an inserted handoff. Available native item and turn IDs must also match. | A later literal copy totalling 1,739 bytes including its suffix survived native history, preview and logical paging. An ordinary send still allowed loading 48 older rows. |

The [Core](../../../crates/arco-core/src/conversation.rs) uses indexed identity and provenance records. It narrows prefix candidates by ordinal before hashing. Rollback invalidates stored prefix positions. History that predates these proofs is preserved. Earlier members require a verified source scope even if their history is resident. Account checks depend on the identity reported by provider detection. The [API catalogue](../../API.md) describes the cancellation boundary.

## Reading performance

The [Rust layout](../../../apps/windows-cpui/src/document_outline.rs) preserves soft breaks and groups explicit numbered document records while retaining source text. It keeps ordinary paragraphs in bounded chunks. Lists, quotations and code have their own formatting rules.

Paired Windows x64 release binaries used the same Rust benchmark and the same host with process affinity mask 1360. The order was AB, BA, AB, AB, BA. Each process parsed each 144-line case 16 times, reopened it five times and rendered 160 scrolling frames. Values below are medians of the five run medians in milliseconds. The samples measure offscreen CPUI work, excluding the compositor and monitor.

| Corpus | Parse before → after | First frame before → after | Scroll frame before → after |
| --- | --- | --- | --- |
| Chinese lines | 0.102 → 0.131 | 14.444 → 4.353 | 7.423 → 0.795 |
| Numbered outline | 0.076 → 0.157 | 11.183 → 2.723 | 6.050 → 1.351 |
| Markdown table | 0.281 → 0.290 | 1.957 → 2.210 | 1.038 → 1.298 |

The parser spends more time on structure. Long answers benefit from less repeated layout. Plain tables did not show a consistent improvement. The last two pairs were within 0.04 ms per scroll frame of one another. The source and benchmark are in [conversation_perf_tests.rs](../../../apps/windows-cpui/src/conversation_perf_tests.rs). The review frames use synthetic text and include neighboring test messages.

## Validation scope

A Windows x64 GNU release build and the affected test binaries were built remotely on the authorized fallback VM. The package was compiled with Rust 1.100.1. The root workspace keeps its 1.91 minimum. The checks used incremental filters only.

- Core with all features passed 27 targeted tests, with 279 filtered out.
- Adapter unit tests passed 4 for ACP, 2 for Claude and 4 for Codex. Clippy passed for Core, the adapter API and all three adapters with warnings denied.
- The Windows CPUI test target compiled. The external SDK still emits two missing documentation warnings. On Windows 99 focused native tests passed, with 614 filtered out. The latest light, narrow and dark frames have the same hashes as the frames inspected during layout work.
- The desktop and embedded Core ran on Windows with disposable profiles and a local synthetic Codex provider. The cross-profile fixture that tracks the model on native creation supplied the R3 and R5 observations. A repeated receipt and a recovery lookup produced one provider write in total. Missing consent and a stale preview produced no destination writes.
- `ARCO_TAKEOVER_TIMING=1` enables diagnostic timings on standard error for the wait before entering the admission transaction, the admission transaction through commit, time from adapter entry to the first prompt write attempt and total adapter duration. This excludes preview, provider generation and visible presentation. Timings contain no identifiers or text. The switch stays off by default.

These checks do not measure paid model generation, live account switching, paired browser interaction or physical display latency. The Windows host comparison covers two 1.1 builds. It does not substitute for the separate same-core NAS comparison with 1.0. The installer checks in Wine do not establish native Windows upgrade or downgrade behavior.

## Windows replay on the packaged build

The synthetic cross-account benchmark ran four times on each binary in ABBA BAAB order after an excluded pilot. A is the previous desktop at SHA-256 `20d5f849…e93f3` and B is the packaged desktop. Each run uses the same fixture shape, process affinity mask 1360 and one measured follow-up per destination after a warmup. Values are medians in milliseconds unless marked otherwise. The first text event is observed by the replay client. No frame or paid model latency is inferred. Four observations per build are a smoke comparison only.

| Metric | Previous | Packaged |
| --- | ---: | ---: |
| Unbound send acknowledgement | 3.112 | 2.47 |
| First A → B preview | 54.951 | 59.547 |
| First A → B submit | 120.671 | 116.616 |
| B send acknowledgement | 9.558 | 15.165 |
| B first text event | 32.824 | 34.783 |
| Return B → A preview | 4.15 | 4.397 |
| Return B → A submit | 18.595 | 17.964 |
| A send acknowledgement | 14.481 | 14.545 |
| A first text event | 34.141 | 30.057 |
| Desktop peak working set in MiB | 78.514 | 78.475 |
| A → B estimated handoff tokens | 635 | 635 |
| B → A estimated handoff tokens | 673 | 673 |

There were no global resync events in either direction. The B follow-up acknowledgement results varied from 4.22 to 16.44 ms on the previous build and from 5.12 to 15.80 ms on the packaged build. The higher median warrants further sampling. The measurements do not isolate an adapter, storage or scheduling cause.

The packaged release reopened an isolated rollback-failure profile on Windows. Read-only ledger queries before launch, while running and after a clean exit showed the same rejected hold with zero estimate and zero reserved amount. This persistence check did not submit a new prompt. The desktop launched and exited normally on a separate disposable profile. In an isolated Wine prefix, silent install and same-version update matched the desktop binary and icon. Uninstall removed both. Wine emitted an XDG runtime directory warning.

The unsigned installer has SHA-256 `61f0acd0ec911a4cde35b2219f3991f0e3ca128562d0116a867dafc13f30e9c4`. The x64 desktop has SHA-256 `25b67dd1b390651229a9dbf253752bd75291a22b12684c36bcaa2a2f3024a52a`.
