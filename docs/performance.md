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

### Measure the native conversation

Use the [release test executable](../apps/windows-cpui/README.md#native-tests)
with a disposable profile, a fixed CPU affinity and tracing disabled.

```powershell
$env:ARCO_PERF_SIZES = "3000"
& $testExe perf_open_and_switch --ignored --nocapture --test-threads=1
& $testExe perf_active_switch perf_file_return --ignored --nocapture --test-threads=1
& $testExe perf_inactive_items --ignored --nocapture --test-threads=1
& $testExe perf_open_loaded --ignored --nocapture --test-threads=1
& $testExe perf_native_ --ignored --nocapture --test-threads=1
& $testExe perf_scroll_cost --ignored --nocapture --test-threads=1
& $testExe perf_five_threads --ignored --nocapture --test-threads=1
& $testExe perf_reading_long_replies --ignored --nocapture --test-threads=1
& $testExe perf_mention_context --ignored --nocapture --test-threads=1
& $testExe perf_prepared_page_insert --ignored --nocapture --test-threads=1
& $testExe perf_send_in_long_thread --ignored --nocapture --test-threads=1
& $codexTestExe perf_reasoning_append --ignored --nocapture --test-threads=1
```

`perf_open_loaded` keeps the initial opening in `open_ms` and reports
`reopen_ms` for the same surface after that first draw. Compare the first
frame's phase times with the new-context and new-surface probes. With five
runs, the nearest-rank 95th percentile is the maximum.

The `perf_native_` comparisons alternate reference and current paths for
review context insertion, turn diffs, secondary history replies, raw log
segmentation and picture send preparation. They check output equality outside
the timer. These measure individual operations without transport or display latency.

The five-thread test loads 250 items in each thread before rotating back
through them once. Compare the number of cache hits as well as time to the
first drawn tail. The long-reply test separates lines, outlines and tables.
Compare frame time and build time separately from Markdown parsing. For each
reply the test records individual scroll frames in `frames_ms`. The matching
`declared_area` entries count the requested damage before rectangles merge.
They do not measure the pixels finally copied or redrawn.

For a return to a streaming conversation, `perf_active_switch` delivers a batch
of 64 text fragments while a second conversation is open. It times delivery in
microseconds and the switch back to the latest drawn text in milliseconds.
Count cache hits separately. A miss supplies a synthetic 50-item page immediately.

`perf_inactive_items` reports five batch times in milliseconds after one warm-up.
Each batch delivers 64 shared 128 KiB item replacements to an inactive thread.
The timer covers UI dispatch only. Event creation, transport, queueing and the
subsequent refresh run outside the timer.

On Windows, `perf_file_return` alternates between a Markdown preview and 3,000
lines of Rust in a 960 × 640 offscreen view. After one warm-up round it reports
five returns to each file. Compare the synchronous handler, the first frame
with content and 20 scroll inputs in each direction. Set `ARCO_PREVIEW_STEP`
to `48` for small steps or `360` for large steps (the default). Each
`passes` sample counts UI builds for that input. Set
`ARCO_PREVIEW_REVIEW=1` to use a Chinese document with tables, lists,
quotes, inline code and review controls. The preview starts at the top,
so each sample series scrolls down first and then back up. Each
`phases_us_and_damage` sample gives build, layout, preparation and drawing in
microseconds, followed by reported damage area. Damage can overlap across
passes. `first_us` gives the same four phases for the first frame with content.
`leaving_settled` describes the file being left. For the incoming file,
`pending` records whether source preparation was still needed after the reply,
and `highlighted` and `highlight_us` count rows colored on the UI thread and
the time spent coloring them before that first frame. File reads and transport
are excluded, so check slow disks and paired hosts separately.

The send test sends five messages at the end of the conversation. It times
the `send_draft` call, then the frames after it, after the agent's copy
arrives and after the receipt. It excludes keyboard handling, the agent and
transport. The desktop's wire log in `~/.arco/raw` records only the agent
protocol messages and their times. Measure input to first frame separately.

`perf_mention_context`, `perf_prepared_page_insert` and
`perf_reasoning_append` compare algorithms in one release binary in both orders.
The mention test repeats the Markdown context check on a 34 KiB draft
with an unchanged prefix. It excludes the file search and suggestion menu.
The page test inserts 200 prepared answers before 2,800 loaded ones. It
excludes parsing, rendering and disk reads. The Codex test feeds 8-byte
fragments to the old join and incremental append paths. It excludes network
and inference time. All three check the result after timing.

For cache checks, open a settled thread, page back past 600 items and switch
away and back within ten minutes. Check the newest 50 items, the retained
anchor if it belongs to that page, and the cursor for the next older read.
The local cache retains up to 16 recent conversations for ten minutes.
They share a budget of 2,400 items, 16,384 rows and 32 MiB of estimated data.
Each conversation still compacts beyond 600 items or 4,096 rows. A changed
snapshot or pending work can force a fresh read. Run `perf_revisit_after_minute`
to simulate a minute away and measure cache hits and time to the first drawn
tail, excluding disk and transport.

When collapsed tool groups leave a page shorter than the viewport, check
that the reader fills it without wheel input. It should request at most two
older pages automatically, stop once the viewport fills, and never retry a
stalled cursor automatically. A scrollable page still waits for upward input.

For stream checks, queue a page followed by one text byte and verify there
is no resync. Separately overflow the delta budget and verify one resync.
The ordered JSON-RPC reader limits admission to 512 envelopes and 8 MiB of
wire data. An oversized envelope occupies the byte budget alone. Codex
dispatch pauses above the 4 MiB event estimate and resumes at 2 MiB while
the core is listening. These estimates do not bound process memory.
Adjacent text for the same item can share a delivery up to 32 fragments
and 64 KiB. Control messages retain their position.

The switch test starts at navigation, waits for the history worker's signal
and records the completion of the first drawn frame containing the target
tail. It excludes checking the label. The page is synthetic, so measure
database reads and transport separately. External accessibility polling can
add scheduler delays to this interval.

Run `perf_scroll_changes` alongside `perf_scroll_cost` for turns with many
edits. It renders 32 turns, each with 100 completed edits across 24 files.
The `CHANGES` output uses the same fields as `WHEEL`. Set `ARCO_SNAPSHOT_DIR`
to save the initial view as `perf-scroll-changes.png`.

Each wheel test replays 120 events in each direction at two distances with a
fixed frame clock. Compare thread cycles, frame counts, frame time and P95.
The cycle counter covers the UI thread. Check process CPU separately to
include workers. Set `ARCO_PERF_COMPARE_RAIL=1` for a diagnostic run without
the right-hand tick marks. Leave it unset for the paired comparison.

For a separate native-window diagnosis, enable `CPUI_TRACE=1`. Match
`arco-ui: wheel` lines for the intended pane with the enclosing draw's
`cpui: wheel` and `cpui: frame` records. Inspect pointer presence, hit,
offset change, edge and top row. A clamped offset can result from reaching
an edge. A changed damage region alone does not establish that text moved.
CPUI's wheel total covers dispatch inside the app through drawing. It
excludes display scanout and remote desktop encoding.

## Check browser history

Run the browser history tests when changing pagination or streaming state in the web client.

```powershell
node --test apps/web/scripts/thread-history.test.mjs
```

For browser viewport changes, verify the affected page at desktop and phone widths. Check the visible result after a snapshot refresh and a reconnect. Core RPC timings stop before client layout and paint.

## Check how history is read

Synthetic histories miss what real ones contain: pictures of several megabytes, files that are gone, records in an unusual order. These ignored tests of `arco-core` read the sessions of the current user. They print sizes and times, no content.

| Variable | Test | What it does |
| --- | --- | --- |
| `ARCO_PERF_CODEX`, Codex's home | `inventory_timing` | Times one scan and its parts, and prints a digest to compare two versions with |
| `ARCO_PERF_CODEX` | `reading_timing` | Reads the 16 conversations used last, in full and continued, and compares what the index takes from both |
| `ARCO_PERF_CODEX` | `first_read_cost` | Reads every conversation once as for an empty index, and prints what each part of that takes |
| `ARCO_PERF_CODEX` | `logs_of_real_files_are_the_same` | Reads the usage from all files line by line and by the starts of the lines, and compares both |
| `ARCO_PERF_CODEX` | `real_conversations_read_alike` | Reads all conversations of several files, and `ARCO_PERF_COUNT` others, at once, page by page and from the files alone, and counts what differs |
| `ARCO_PERF_CODEX` | `large_children_timing` | Times the first and the second read of children whose files begin with a long history of their parents |
| `ARCO_BENCH_CODEX_HOME`, Codex's home | `local_page_timings` | Times the first pages of the 80 conversations used last, and prints their sizes |
| `ARCO_PERF_PI`, Pi's folder of sessions | `real_pi_sessions_grow_alike` | Copies the large sessions to a temporary folder without their newest records, adds these one by one, and compares an index that reads whole files with one that goes on |

```powershell
cargo test --locked --release -p arco-core --lib --no-run --features claude,codex,acp,antigravity-store,pi
$env:ARCO_PERF_CODEX = "$HOME/.codex"
& $coreTestExe reading_timing --ignored --nocapture --test-threads=1
```

Steps that are fast alone can still add up. For a whole round, start both versions side by side on copies of one index, with the folders of the agents spelled as in the original, and compare CPU time, bytes read and the durations in `logs/core.log`. With `CPUI_TRACE` set, the core also reports how long each read and write took. Compare the two indexes at the end.
