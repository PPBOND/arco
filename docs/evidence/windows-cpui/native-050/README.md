# Arco 0.5.50 Windows x64

## Review and fixes

The product revision is `a71268f34c0a4fe7d3403707d96700eadf928b63`, based on 0.5.49 (`4f48cca`).
Four reviews covered navigation, the timeline, Codex I/O and an independent
CPUI pass. Changes are grouped by subsystem.

- `a13027d` indexes normalized project keys per catalogue and borrows search
  rows. Opening an already visible file reuses both visible trees. Each tab
  keeps its own scroll position.
- `085ad7a` groups missing projection spans into one SQL query per database.
  A missing rollout stays a miss for the current inventory. A new inventory can
  discover it. Cancellation propagates through discovery and decoding, and marks
  for duplicate thread identifiers distinguish their homes.
- `6024a34` builds folded answers in source order and avoids repeated shifts of
  the remaining vector. Fence indices include short fences. Tail updates touch
  the affected message and appended rows. Out-of-order items keep their own IDs.
- `644bd55` preserves word and block selection on pointer release and ends a
  drag that leaves the viewport. Both CPUI patches replayed on upstream
  `4da1047e52188abc401ef2c61330541dffafb34a`. The final staged tree matched
  `3cabd194c0f51ae60f7a53acb7bdfeeed16062de`.
- `74c16c4` centralizes text metrics. Chinese, Japanese and Korean paragraphs
  use more leading. Script sampling stops after 128 characters. The same
  metrics apply during streaming and after completion. Plain paragraphs skip
  rich span construction. Inline code, list markers, tables, headings and
  message padding use coordinated measurements. This keeps the Windows font
  fallback and user preferences. No blur, custom font download or worker pool
  was added.
- `aad53ff` shares a worktree snapshot per repository. Normalized checkout and
  subfolder lookups avoid scanning every stored worktree during paint. Query
  IDs prevent a late result from overriding a newer refresh or reintroducing
  deleted checkout entries.

These checks cover the listed paths. They cannot establish a complexity bound
for the entire codebase.

- `bac6483` uses the renderer's writable region and each node's computed ink
  bounds to skip unrelated drawing. A clipped subtree can be skipped as a unit.
  Floating layers escape the parent clip and are painted in declaration order.
  Each layer traverses its own subtree once. The [traversal model](check_layers.py)
  matched the original order in [500 randomized scenes](layers.txt). In a
  synthetic tree of 2,000 nodes with 1,999 floating siblings the visit count
  decreased from 4,000,000 to 5,999. These are modeled loop iterations.

- `a71268f` indexes the preceding frame's scroll areas by ID.
  The old iterator scanned the list for each current area. A solid background
  on the transcript lets the renderer reuse vertically shifted lines when text
  covers enough area. The foreground controls and their old shifted footprints
  are redrawn. Large jumps, wallpaper, floating layers and unsupported custom
  content keep the conservative path.

## Windows checks

The Windows GNU x64 release binaries were cross-compiled on NAS with locked
dependencies and 16 build jobs. The web client's typecheck and production build
ran before the desktop build. The CPUI SDK emitted two documentation warnings
on existing scroll fields. The final source snapshot SHA-256 was
`7f53821aab07157045e7ca03377b7f22abb15e60db6680f5905f799ba5b9c971`.
All 27 changed build inputs matched the commit after newline normalization.
The core fixture used the first build of the same core sources, before the
final Windows-only checkout cache and rendering changes. Its input archive SHA-256 was
`955bc74efe35023c125f20c11bd6d86f88b8719b434340ed94e936589a1bc726`.

- [27 targeted core tests](core-tests.txt) and [170 targeted native tests](native-tests.txt)
  passed on Windows in isolated test directories using one test thread.
- The native conversation fixture at fractional scale covers list alignment,
  headings and inline code. The [light](chat-type-light.png),
  [dark](chat-type-dark.png) and [narrow](chat-type-narrow.png) renders matched
  the earlier typography build byte for byte.
- The first partial-redraw check compared adjacent frames and found a difference
  of 289 pixels. Its replacement feeds two contexts identical events at identical
  times. One forces a full redraw on each frame. The other retains the previous
  frame. The test compares every pixel of both images and verifies the retained
  renderer issued partial redraws. All 144 pairs passed, including scrolling
  in both directions and a jump to the latest message at 440 and 880 logical
  pixels wide, both at 125% scale.

## SQLite projection spans

[Python benchmark](compare_sql.py) runs both SQL statements extracted from
the repository on a Windows in-memory SQLite database. Each thread has four
turns, including one without a completion timestamp. The lookup set grows with
the table. Five alternating timed observations follow a correctness check on
each shape. All result spans agreed. [Query plans and timings](sql.json) include
dictionary construction and parameter binding. They exclude Rust, the disk,
the rest of indexing and the UI.

| Threads | Index on thread ID | Previous median (ms) | Grouped median (ms) |
| ---: | :--- | ---: | ---: |
| 256 | No | 10.55 | 0.89 |
| 512 | No | 54.82 | 3.41 |
| 1,024 | No | 188.18 | 3.98 |
| 1,024 | Yes | 3.62 | 2.57 |

Without the index SQLite reports one scan in the grouped statement with a
temporary B-tree for grouping. The previous statement required a scan per ID.
With the index it uses indexed searches. The new path does not require changing
the user's database.

## Frame measurements

Both versions use locked release test binaries built on NAS and the Windows
offscreen conversation fixture on an i7-11800H. Affinity is restricted to the
same four logical processors (mask 15). This tests 3,000 messages in a
1,440 by 900 viewport. Only streaming and wheel scrolling were rerun.
Each trial reports 1,000 frames per scenario across five runs.
The test includes build, layout, preparation and drawing. It does not include
a monitor refresh, provider latency, input hardware or process startup.

Early observations are preserved in [0.5.49](perf-initial-049.txt),
[the typography build](perf-intermediate.txt) and
[the first candidate](perf-initial-050.txt). An [interleaved comparison](intermediate.json)
showed slower wheel scrolling on the first candidate. This prompted the
additional renderer changes. A second comparison
[after damage culling](culling.json) still showed a scrolling regression. The
final comparison after scroll reuse uses a separate set of
trials in order A B B A B A A B with A = 0.5.49 and B = 0.5.50.
Each table entry is the median of four per-trial statistics for that version.
See [raw summaries](frames.json), [runner](compare_frames.ps1) and
[aggregation](summarize_frames.py). All trials are retained.

| Scenario | 0.5.49 median (ms) | 0.5.50 median (ms) | 0.5.49 P95 (ms) | 0.5.50 P95 (ms) | P95 change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Stream | 1.127 | 0.7235 | 4.458 | 3.0845 | -30.8% |
| Wheel up | 2.836 | 2.2355 | 5.4405 | 4.3505 | -20.0% |
| Wheel down | 2.6055 | 1.955 | 4.5825 | 3.8935 | -15.0% |

The [phase medians](phases.json) use the [same four trials](summarize_phases.py).
The file prefixes `pair`, `final` and `release` refer to the first candidate,
the culling-only candidate, and the shipped binary's sources, respectively.
For downward scrolling, the first candidate's draw phase took 1.665 ms
against its control's 1.2905 ms. The corresponding layout times were 0.2805
and 0.261 ms. After culling alone, draw still took 1.610 vs 1.3355 ms.
After scroll reuse, it took 1.0225 vs 1.452 ms. Cost varies between trials,
so the comparison uses paired versions from the same block. At least one
individual scroll trial remained slower than its neighboring control.
The benchmark loads its conversation before timing. Codex SQL, actual network
speed and disk access cannot explain these frame-time differences.

The comparison is scoped to the Windows fixture. The original Verre 0.5.33
prototype results, a live VM, full application latency, memory and process-tree
thread counts were outside this targeted comparison.

## Isolating typography costs

A [test-only source transformation](isolate.py) used the first 0.5.50 candidate
(`18b81b1`, before damage culling or scroll reuse). It changed no shipping code.
It switches paths inside a single process with fixed affinity, a fresh 3,000
message fixture per setting and a forward/reverse order. The [raw output](paths.txt)
combines 500 upward and 500 downward frames per path. All paths use the same
fixture generator as the product tests.

| Mode | Setting changed from the first candidate | Median frame (ms) | Draw median (ms) | P95 frame (ms) |
| ---: | --- | ---: | ---: | ---: |
| 0 | None | 2.385 | 1.358 | 4.724 |
| 1 | Use rich spans even for plain paragraphs | 2.402 | 1.320 | 4.601 |
| 2 | Previous inline code scale | 2.262 | 1.265 | 4.428 |
| 4 | Previous heading ratios, CJK leading, bubble leading and corner radius | 2.195 | 1.225 | 4.368 |
| 7 | Modes 1, 2 and 4 together | 2.474 | 1.368 | 4.773 |

Bigger inline code and the new text metrics can add work in this fixture.
Switching all three paths together did not reproduce the baseline advantage.
These effects are sensitive to wrapping, the visible items and background load.
They cannot be summed or used to assign a single cause. Mode 7 keeps other
0.5.50 changes, including the table measurement fix and bounded script sample.
The final build keeps the new type metrics and reduces repeated rasterization.

## Installer and routing

The current-user x64 NSIS package was assembled separately on NAS from the
verified product binary. The [generated settings](nsis.json) retain the Arco
bundle ID, skip WebView2 installation and permit downgrades. The executable
extracted from the installer was byte-identical to the standalone executable.
The [Windows fixture](profiles.txt) used a fresh home and a local mock Codex
app-server. Each profile opened its own history and routed both resume and
turn start to its own home. The host responded and closed on request.
No real account was sent a message.

- Installer SHA-256 `0677d6143b1c10b3a60c519b90c47bd39cd7e5ca20c15f520b145f5a6fa80b3e`
- Executable SHA-256 `fc1b673322a2f777b40281a2ca179cf8132d30838788bb5178a67fbf2ade9f5a`

Both files are unsigned. This run left the live 0.5.49 installation running.
No public release or in-place upgrade is claimed.
