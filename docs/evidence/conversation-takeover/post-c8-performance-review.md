# Arco 1.1.0 message performance after C8

Review date 2026-12-13 UTC. Codex performed this follow-up directly at the user's request. Kettu session metadata reported `gpt-6.3-astra` and `xhigh`. Effective server effort is unobservable. This review covers the integrated post-C8 snapshot and the effect of takeover on existing operations. It does not change product code or the workflow counter. See the [C8 response](c8-response.md) and [review ledger](code-review.md).

## Decision

**Changes required.** Ordinary Codex sends before enrollment showed no consistent increase in latency. Managed sends have a repeatable local cost even when the user does not choose a new model again. The main differences are time to acknowledgement and first text. Streaming cadence was similar. Older logical pages can get stuck after the very first follow-up. A new cross-profile destination causes two global resynchronizations.

## Reproduction

- Windows x64, PowerShell 7.7.1, Node 24.14.0, i7-11800H. Used existing Windows binaries. No compilation, provider calls, remote runs or changes to existing user profiles. The four SSH endpoints in the current remote-vm order failed before authentication. Ports 12345 and 12346 closed and 12347 and 12348 timed out. This is a local Windows experiment. A matched-build NAS comparison remains open.
- The working tree and local main had the same tracked binary diff SHA-256 `35facaf05523458b37fd3518cca779543e1d48fdc20f7da4013c41de95ad716d` on base `d47a1dc2852aa2d6fee03e96546c2f3b40294087`. Core conversation SHA-256 `2308045e2b1d47529e09395c23b336707b441d643bc9036192ed627156153377` and CPUI continuity SHA-256 `207f85bb3fb35a2d4923fb32628629e4e5a0c20ee4a59c17468eb6fb379ff2d3` match the C8 handoff.
- Baseline is the local 1.0.0 taskbar build `a6d5e352965f1b22bd52e7224a84a9d5281f3141d0ffb262f5128d18d2230249`. Candidate is the integrated 1.1.0 executable `b02859334f45482db4ea5a075579550893bb58d0eb6e73a4aecf8e13a494941b` from the local packaging manifest. An initial screen also used the 1.0.0 release build and the earlier post-C8 binary. The main tables use the integrated build. The binaries differ in other features too, including search and rendering. Compare 1.1.0 before and after activation to isolate the effect more closely.
- Adapted the [Core benchmark](../../../scripts/bench/core.mjs), [fixture](../../../scripts/bench/fixture.mjs) and [replay](../../../scripts/bench/replay.mjs) to run the desktop's embedded Core. Every run got a fresh disposable workspace, Arco home, user home and provider roots. The local synthetic Codex app server advertised two model IDs. No real sign-in, inference or network provider latency. The clock covers the loopback WebSocket up to decoded RPC response or arrival of a text event. Desktop frame time, composer draft writes, visible scrolling and real inference require separate measurements.
- Pinned the launcher and inherited desktop affinity to logical CPUs 4, 6, 8 and 10. Verified mask 1360 on the desktop before and after each run. The host was shared. Windows timer and scheduler noise, background work and differences in compiler settings limit attribution. The replay requests 32 chunks spaced 12 ms apart and a 192-chunk burst spaced 6 ms apart. Observed gaps include timer granularity. We cannot infer a real model's generation speed from them.
- Synthetic corpus of 512 threads, 60 short items, 3,000 text items, 30,000 tool-heavy items. Two counterbalanced pairs (1.0, 1.1, 1.1, 1.0). Same thread, warmed first, different model via the existing native option on 1.0 and a reviewed takeover on 1.1. Each version has 18 normal sends before and 18 after, excluding first attach, switching and bursts. P95 uses nearest rank and is sensitive to individual spikes. Reads use 28 samples per version before, 24 after. Each process starts cold, but its filesystem cache may be warm.

## Existing operations

All times in milliseconds. Each cell gives median / P95.

| Operation | 1.0.0 | 1.1.0 |
| --- | ---: | ---: |
| Send acknowledgement before switch | 2.78 / 73.66 | 2.18 / 11.28 |
| First text before switch | 27.91 / 103.17 | 22.58 / 45.09 |
| Send acknowledgement after switch | 1.84 / 7.92 | 8.41 / 21.01 |
| First text after switch | 19.42 / 39.33 | 32.48 / 46.23 |
| Gap between text events after switch | 15.34 / 24.04 | 15.11 / 22.52 |
| Last text after switch | 443.78 / 517.99 | 416.86 / 585.40 |
| Reopen 3,000-item thread after switch | 1.58 / 3.62 | 1.29 / 3.16 |
| Open 30,000-item thread after switch | 2.23 / 5.16 | 1.84 / 3.55 |
| Read 200 older native items after switch | 1.72 / 3.57 | 1.89 / 3.48 |
| List 100 threads after switch | 3.09 / 6.70 | 2.67 / 5.95 |
| Search message bodies after switch | 0.71 / 3.28 | 0.65 / 1.43 |
| Open heavy thread during burst, both phases pooled | 2.43 / 4.48 | 2.19 / 5.39 |

The 1.1 send acknowledgement rose by 6.23 ms within the same build. The per-round medians rose from 2.50 to 14.51 ms and from 1.95 to 6.37 ms. The 1.0 control fell from 2.06 to 1.52 and from 4.24 to 2.17 ms. First text in 1.1 rose by 9.90 ms overall. The replay's last-text tail and burst results were noisy. No claim of a throughput improvement or a universal bound. Peak working set for the desktop process was 76.0–76.3 MiB in 1.0 and 77.0–77.1 MiB in 1.1. These numbers exclude the replay child and cannot establish memory growth over a long session.

On the switch itself, each 1.0 option-change plus send took 25.0 and 19.5 ms to acknowledge. The 1.1 preview plus submit took 72.0 and 93.0 ms excluding human review. The verified same-session handoff text was empty. The first preview can create and initialize the ledger. There are only two samples per version.

## Cross-profile comparison

Three independent 1.1 runs used isolated synthetic Codex profiles with different models. Each performed A → B → A → B → A using the real preview, transfer approval, submit, timeline and binding RPCs. Identity checks required the original IDs on each return and two bound members. This exercises cross-profile routing with the Codex adapter. Claude and ACP providers and real paired devices were outside these measurements.

| Switch | Preview median | Submit median | Handoff estimate | Global resync events per run |
| --- | ---: | ---: | ---: | ---: |
| First A → B | 81.23 ms | 143.00 ms | 747 tokens | 2 |
| Return B → A | 4.31 ms | 9.78 ms | 825 tokens | 0 |
| Return A → B | 7.57 ms | 10.93 ms | 763 tokens | 0 |
| Return B → A | 3.66 ms | 11.60 ms | 630 tokens | 0 |

The first B submission includes native session creation. The setup used warmed model catalogues. The estimates come from the preview and are not provider bills. Subsequent ordinary messages carried a single user block with no new handoff. For 24 warmed messages per phase, the median acknowledgement was 2.29 ms before switching, 15.67 ms on B and 10.48 ms after returning to A. Median first text was 27.46, 34.48 and 31.56 ms. The corresponding median event gaps were 15.52, 15.13 and 15.05 ms.

## Effect on an unrelated conversation

A separate three-run control used the same integrated binary and process per run. It sent 10 warmed ordinary messages on a separate unbound thread, switched another 3,000-item conversation to a new B profile, then repeated 10 messages in the unbound thread. All 30 sends on each side used the same replay schedule. The other thread was reopened before measuring. This isolates persistent send cost after a switch and does not measure the transient disruption of a global refresh.

| Unbound thread | Before another conversation switched | After it switched |
| --- | ---: | ---: |
| Acknowledgement median / P95 | 1.93 / 2.64 ms | 1.88 / 2.36 ms |
| First text median / P95 | 34.72 / 50.14 ms | 32.63 / 46.05 ms |
| Event gap median / P95 | 15.72 / 26.99 ms | 15.65 / 26.71 ms |
| Last text median / P95 | 490.52 / 571.07 ms | 495.62 / 528.88 ms |

## Local evidence

All three raw JSON files are under the ignored project directory `.orchestra/c9-perf/`. The corresponding replay drivers are final.mjs, cross-final.mjs and others.mjs with the synthetic model fixtures. Timings and hashes are public-safe. No user transcripts were read. A separate local desktop process and other tasks may have affected scheduling. No raw sample was trimmed from the main tables.

| Samples | SHA-256 |
| --- | --- |
| final.json | `e35731261c88d3c6401635a81d373afe7ecc40ee424f9d4730e219219cf444c6` |
| cross-final.json | `c164a73f6a81f60dee0a288f9e93a28920bc0b4a2483cbe88eb1ffa770a4c9bd` |
| others.json | `2346f3734172960f392e6c7b5a0a60be99eea409e5d0db77034bbb0fc84458ae` |

## Review findings and optimizations

### P01 · Major · Older logical history stops paging after a follow-up

**Evidence.** Reproduced twice in the integrated build and twice in the post-C8 candidate. Read the first logical page, send a normal follow-up on the same member, request the next page with the prior revision. All four calls returned busy. A fresh lookup advanced the revision by one. [Core](../../../crates/arco-core/src/conversation.rs) increments the route revision at 4012 on every admission. Lines 4531–4562 use that revision as the segment cursor guard. [CPUI](../../../apps/windows-cpui/src/application.rs) 2426–2431 sets only failed, and [continuity](../../../apps/windows-cpui/src/continuity.rs) 149–160 reuses the same cursor. The ordinary native paging numbers above do not cover this failure.

**Change and verification.** Separate the historical segment version from the send/approval revision. Invalidate for membership, segment or history edits. On a real mismatch, rebuild once while retaining the viewport anchor. Test send, side question, rollback, concurrent takeover and retry after a stale page. Preserve all authorization checks.

### P02 · Major · Global refreshes can defeat navigation and evict warm state

**Evidence.** In all three integrated cross-profile runs both app.resync events arrived on the local WebSocket before the first B submit reply. [Core](../../../crates/arco-core/src/conversation.rs) 1658–1687 publishes a global resync both when narrowing provisional visibility to an ID and when releasing it. [The desktop](../../../apps/windows-cpui/src/lib.rs) 787–795 marks every cached session dirty, refreshes the catalogue and reopens the current thread, advancing generation at 408. [Application](../../../apps/windows-cpui/src/application.rs) 1284–1288 also clears all logical mappings and requests agents, projects and remote status. At 2083–2096 a changed generation prevents automatic navigation to B. The event order is measured. Whether the in-process UI stays on A depends on event handling order and was not observed visually.

**Change and verification.** Target visibility refreshes to the affected paired clients. Invalidate the relevant bindings and catalogue entries locally, without resetting unrelated hot sessions. Keep the user's own navigation protected from late replies. Test two visibility changes before receipt, the reverse order, and an intervening manual selection. Count native opens and confirm B is visible only when authorized.

### P03 · Moderate performance risk · Managed sends serialize disk work and copy too much data

**Evidence.** [Sessions](../../../crates/arco-core/src/sessions.rs) 1845–1891 skips admission for a known unbound thread. Managed sends await admission and settlement at 1888–1890 and 1919–1927. [Core](../../../crates/arco-core/src/conversation.rs) 254–255, 1943–2013, 3906–4053 and 4290–4336 uses a single writer and FULL synchronization. Body staging at 356–403 also scans the staged table and syncs large files. Snapshot creation in sessions.rs 1300–1329 and 3340–3347 copies full recent items, options, commands and the entire queue under the timeline lock. Queued work can therefore repeat large attachment copies. The observed delay covers the whole path. It does not isolate time spent on individual SQL statements or file syncs.

**Change and verification.** Retain durable admission before writing to providers. Use a compact immutable admission snapshot with counters, model, bounded evidence and queue state. Avoid cloning queued bodies and unrelated tool output. Move CPU-only serialization and digest work outside the writer. Cache frequent prepared statements and update staging totals transactionally. Measure writer wait and commit separately with one and several active threads, 32 queued entries, and large images. Require restart and lost-reply regression checks before changing transaction boundaries.

### P04 · Moderate performance risk · Preview and submit repeat history preparation

**Evidence.** [Core](../../../crates/arco-core/src/conversation.rs) 2016–2027, 2234–2294, 2552 and 2655 samples the current thread, consults prior members and hashes snapshots before the preview cache can hit. For same-provider switches the current sample is still built even though no handoff is sent. Non-Codex departure additionally extracts and serializes history inside the writer at 1491–1523 and 2859–2861. [Sessions](../../../crates/arco-core/src/sessions.rs) 521–618 bounds the window, so this is repeated bounded work. The cost of the non-Codex branch was not timed.

**Change and verification.** On native-only changes fetch only identity, current options, capacity and the evidence needed for metering and approval. On cross-provider changes cache the redacted projection by verified history revision, source identity, access and coverage. Prepare it outside the writer and revalidate before committing. Compare a cold switch, an unchanged approval and an intervening user edit.

### P05 · Major · Cold history can be mislabelled after an account change

**Evidence.** [Core](../../../crates/arco-core/src/conversation.rs) 1514–1536 stores one bounded projection per thread scoped by workspace and agent ID. Lines 2264–2272 and 2307–2330 obtain the account label from current detection. If a provider account changes under a stable non-Codex agent ID, earlier text can be labelled with the new identity. Approval still runs, but may describe the wrong origin. Cold timeline paging at 4575–4596 also drops stored omission notes. This is a static finding. The synthetic Codex profiles do not exercise the non-Codex storage branch.

**Change and verification.** Store the source profile/account identity and evidence revision with each retained projection. Reject stale or unverifiable transfers, preserve omission notices, and verify the earlier authorization after restart or sign-in change. Keep the original record read-only.

### P06 · Minor · Literal handoff-shaped content can still disappear from history

**Evidence.** [Core](../../../crates/arco-core/src/conversation.rs) 935–941 accepts a syntactically valid envelope before checking known prefix hashes. Line 1369 excludes header-shaped user text and line 4674 parses by shape during paging. The verified recovery fix at 5132 covers a separate path. A user quoting an example may lose it from the next preview or logical page.

**Change and verification.** Use the recorded byte range and digest on each path. Preserve literal text and mark uncertain provenance as unavailable for automatic transfer. Test a quoted envelope, a generated prefix with a literal suffix and a genuine separate handoff block.

## Coverage

The C8 changes include managed steering guards in both adapters, direct takeover dispatch, serialized option admission, distinct handling of late unknowns, retained side-question costs, typed receipts, exact saved pending content and draft target restoration. The incremental review found P01 and P02 in the new continuity paths. The performance samples do not exercise every cancellation, disk fault, real approval, large attachment, live tool, or real pointer interaction. No changes to runtime code were made in this review.
