# Compare release performance

Run the core benchmark with the previous release and the candidate on the same machine. Prefer a quiet target VM when Windows desktop performance matters. Use the same CPU allowance and release build settings for both binaries.

From the repo root, pass the two Arco CLI executables and an optional path for the JSON report. Use Node.js 24 or later. On Windows, run from PowerShell 7.

```powershell
node scripts/bench/core.mjs 'C:/builds/baseline/arco.exe' 'C:/builds/candidate/arco.exe' 'performance.json'
```

For an index-only change, append `--index-only`. This retains both reversed
rounds and measures initial indexing, restart, catalog pages, and title/body
search without rerunning stream or history-page scenarios. It also records
database/WAL size, index row counts, and stored fingerprint lengths after the
timed work. Body hits must retain their message target. The metadata reader's
SQLite version is recorded separately from the measured product.

The benchmark uses each executable's loopback server and a synthetic Codex agent. Each run creates an isolated home with a fresh index. The fixed corpus contains 512 sessions, including a 3,000-message text session and a 30,000-message session with large terminal outputs.

## Read the results

The script runs baseline then candidate, followed by candidate then baseline. It validates returned messages, search hits, page order, complete terminal output, and stream completion. Setup and assertions sit outside each RPC measurement.

| Scenario | Measurement |
| --- | --- |
| Cold startup and restart | Time to HTTP health and to a usable session catalog. The cold run also measures time to complete the initial history index. Restart uses the persisted index. |
| Session reads | Time to open short, long text, and tool-heavy sessions. The benchmark measures tool-heavy opens with deferred and full outputs. |
| Pagination and output | Time to read pages of 200 and 1,000 items, the sum of eight consecutive page reads, and time to fetch one complete tool output. |
| Search | Time to find an early match or confirm a miss in a long session. Global search checks both titles and message bodies. |
| Contention | Time to open a session while an index writer waits for a SQLite write lock. |
| Streaming | Send acknowledgement, first and last text, and gaps between text events. The burst runs alongside repeated opens and pings. |
| Idle on Windows | Core CPU use and working set sampled over an idle interval. |

The report records each sample, each round, the executable hashes, and the machine details. RPC times end after JSON decoding. The JSON report also records UTF-8 response sizes and JSON parse times. Compare the median, P95, and maximum within each scenario. Treat the two cold-start samples as paired observations. Look at both rounds before attributing a small difference to the code.

## Measure Windows interactions

Launch both versions through the [shipping desktop entry](../apps/windows-cpui/README.md#build-from-source). Keep the CPU allowance, display scale, window size, font, theme, profile contents and scroll position comparable. Use separate disposable data roots. Record cold and warm runs separately.

| Path | Record | Verify visually |
| --- | --- | --- |
| Launch and switch | Launch to usable window, click to first visible message and time until input responds | Correct title, latest page, no stale content after rapid switches |
| Scroll and stream | Input to first movement, frame times and longest stall | Anchors survive older pages, selection and new text |
| Window and workspace | Minimize, maximize, restore, open a large diff, resize a pane and stream terminal output | Stable clipping, readable text and correct focus |
| Resources | CPU, working set, child processes and thread count across the process tree in matched idle and active intervals | Closing the app leaves no managed child running |

The [history preparation pool](../apps/windows-cpui/src/history_load.rs) uses two workers below six available logical processors and three otherwise. Record process affinity on constrained Windows hosts. A pool size alone cannot establish the total number of threads.

Keep raw samples and screenshots with the measured revision and scenario. Label offscreen frame timings, replay fixtures, core RPC samples and real window measurements separately. Repeat the affected cases and reuse prior evidence for unchanged paths.

## Check browser history

Run the browser history tests when changing pagination or streaming state in the web client.

```powershell
node --test apps/web/scripts/thread-history.test.mjs
```

For browser viewport changes, verify the affected page at desktop and phone widths. Check the visible result after a snapshot refresh and a reconnect. Core RPC timings stop before client layout and paint.
