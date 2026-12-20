# Post-C8 response to the performance review

This work follows the [integrated message performance review](post-c8-performance-review.md). It does not advance the independent code review count. The sidebar also combines project expansion and project loading in one row, with separate history navigation below. The button labels, keyboard targets, disabled states and counts remain independent.

## Changes

| Finding | Implementation and incremental evidence |
| --- | --- |
| P01 | A separate SQLite history version changes for member and segment edits, active route changes and history invalidation. Sending and side questions can still advance the approval revision. The paging test reuses a cursor after both, then checks that rollback invalidates it. The CPUI test retains the old rows while requesting one fresh page after a genuine mismatch and rejects stale navigation replies. |
| P02 | Narrowing a provisional destination no longer sends a global reset. Release re-advertises the affected thread through the standard overlay and visibility path. The test subscribes before correlated proof and checks for no global resync. The cross-profile replay counts actual events. |
| P03 | Admission copies counters, the selected model and recent turn boundaries with the true next ordinal. It excludes command catalogs, unrelated tool output, queued input and attachment bodies. Final evidence still includes required user content. Synchronous Codex receipt or closed-channel cleanup joins the settlement transaction. Asynchronous ACP correlation remains independent. A single prepared lookup reads route and coverage. Triggers maintain global and per-root staged byte totals. Once a successful immediate send has a positive correlated provider receipt, the acknowledgement can return as soon as its ordered settlement owns the writer. Subsequent admissions cannot pass it. A local failure leaves a targeted repair and warning. If the process dies before that transaction commits, durable dispatch is reconciled as uncertain on restart. The before-write durable admission and SQLite FULL synchronization remain. No automatic provider retry was introduced. |
| P04 | Native-only switching uses the current identity, options, capacity and terminal usage without extracting history or earlier-source coverage. A resident cross-tool preview can supply a single-use redacted projection for up to 90 seconds. Reuse verifies the same live actor, item generation, sequence, history stamp, sample bounds, account, target, permissions and coverage. A mismatch requires refreshed review. Cold or paged sources still use the bounded fallback. Extraction and serialization for retention run outside the SQLite writer. |
| P05 | The retained projection includes a profile scope and a digest of its sequence, evidence and notes. Unknown account labels are skipped for automatic transfer. A mismatch or an old unscoped record does not supply history. The account and worktree tests check matching and mismatched scopes after reopen. Provider labels cannot establish identities when two accounts report the same value. |
| P06 | Only a recorded byte range and digest allow stripping generated context from history. A quoted envelope without proof is preserved. Mixed ACP text and literal quote tests check the distinction. |

## Validation

The user's incremental-only instruction applies. The vm2 fallback was authorized because the NAS SSH checks failed before authentication. The current remote-vm skill, checkout, toolchain and occupancy were checked. Rust 1.100.1 and Windows GNU were used remotely. The changed Core library passed Clippy with warnings denied. Initial focused Core runs passed 28 and 15 tests. Following the receipt timing change, 31 targeted tests passed, including a held-connection test for writer ordering and confirmed acknowledgement. These counts overlap. The Windows CPUI executable ran a filter of 22 tests, with 683 filtered out and no failures. The UI suite preceded the last Core-only acknowledgement timing change. Inspected rendered 220 and 256 logical pixel sidebars in dark and light modes. The independent Windows release remains unsigned.

The existing cross-profile replay and the specific same-model-family cursor pilot were repeated locally. The driver and synthetic fixtures were unchanged. Separate working directories resolved its executable path to each verified binary. Each version ran three times on the same Windows host with affinity mask 1360 checked at the beginning and end of each process. The run order was previous build then candidate. These timings include loopback RPC and synthetic streaming. They do not include real model inference or the desktop's visual frame latency. The shared host, small switch sample and lack of counterbalancing limit causal interpretation. The matched NAS comparison remains outstanding.

## Measured results

Both builds returned two members, kept the original IDs on return and used an estimated 747 handoff tokens for the initial switch. The first switch generated two global resyncs per run before and zero in every final run. The same-provider cursor pilot went from busy (revision delta +1) to success (delta 0) after one follow-up. The old and new samples are separate from the earlier review's recordings.

Milliseconds per observation, median / nearest-rank P95.

| Metric | Samples per build | Previous | Final |
| --- | ---: | ---: | ---: |
| Unbound acknowledgement | 24 | 1.93 / 2.60 | 2.17 / 4.22 |
| Unbound first text | 24 | 24.46 / 34.55 | 23.09 / 45.18 |
| B acknowledgement | 24 | 16.59 / 17.83 | 13.96 / 16.44 |
| B first text | 24 | 34.87 / 50.15 | 33.65 / 52.11 |
| B text event interval | 720 | 15.19 / 21.55 | 15.37 / 22.02 |
| Return A acknowledgement | 24 | 15.59 / 18.48 | 14.23 / 16.78 |
| Return A first text | 24 | 32.63 / 39.38 | 33.71 / 40.72 |
| Return A text event interval | 720 | 15.32 / 21.06 | 15.42 / 20.38 |
| Initial preview | 3 | 56.64 / 61.58 | 56.29 / 59.71 |
| Initial submission | 3 | 126.02 / 142.92 | 105.93 / 106.00 |
| First return preview | 3 | 3.51 / 3.83 | 4.99 / 5.14 |
| First return submission | 3 | 16.74 / 18.49 | 18.16 / 18.52 |
| Second B preview | 3 | 5.77 / 6.06 | 5.70 / 7.00 |
| Second B submission | 3 | 17.78 / 18.41 | 17.56 / 18.91 |
| Second return preview | 3 | 3.16 / 3.46 | 3.25 / 3.32 |
| Second return submission | 3 | 17.25 / 17.27 | 17.00 / 17.95 |
| 200-row native page | 12 | 1.37 / 4.02 | 1.18 / 3.80 |
| 100-thread list | 12 | 2.31 / 3.71 | 2.00 / 2.43 |

An intermediate candidate combined writes but still waited for settlement. Its median B and A acknowledgements were 16.65 and 17.37 ms. This motivated reserving the writer before returning a confirmed acknowledgement. In the final comparison B acknowledgement was 2.63 ms lower, return A acknowledgement was 1.36 ms lower, first text was mixed, and streaming intervals remained similar. The unbound median increased by 0.25 ms. First return preview was slower in this sample. The 3-sample switches do not establish a general speedup. Maximum observed desktop peak working set across the three runs was 77.70 MiB before and 77.49 MiB after. This does not cover child processes or long-running memory growth.

## Reproducibility

The local, ignored .orchestra/sidebar-refresh-1797154969958 directory holds private build logs, the rendered sidebar fixtures and replay data. The original replay drivers were used unchanged with fresh isolated user profiles and synthetic Codex sessions. The phases were A → B → A → B → A and the first warm-up send of each phase was excluded from the acknowledgement samples. The earlier performance review describes the environment and the original measurements. No live credentials or paid model calls were used.

| File | SHA-256 |
| --- | --- |
| Previous desktop | b02859334f45482db4ea5a075579550893bb58d0eb6e73a4aecf8e13a494941b |
| Final desktop | eb04d58722ad64606d937dcd9366a0459ed55456a155aefa7c6f2a9f1b276fb9 |
| Final unsigned x64 setup | 8c2119af5f83ecfd886860937dcd6b7cf78600731aa0e6920a72d369c34db3e1 |
| Before replay | aee4d4fba62854cb62f9dd643858edd97462cb9616cf4f74425b0bc2ddf4caf2 |
| Final replay | f6661b01773efac25b492bb99041ed30d31ec333cd09aa28ead9019b7e11b79d |

The final transferred binaries matched the remote hashes and all 11 icon sizes. The Windows replay process responded and exited normally. Network-disabled Wine tests checked the installed executable, shortcut icon, same-version reinstall and uninstall. This is supplemental evidence. Native Windows installer lifecycle and the live provider matrix remain separate.
