# Conversation interaction on Windows

[Input and display samples](windows-interaction-2026-12-13.json) · [README](../../README.md#性能实测)

This test measures the two desktop applications using the same Windows input and screen sampling path. The [startup test](windows-desktop-2026-12-13.md) used an earlier OpenAI package. The package updated before interaction sampling.

## Setup

- Windows 10 Pro x64 build 19045, Core i7-11800H, 16 logical processors, system scaling 125%, 60 Hz refresh. Both builds of Arco used the same disposable profile in separate launches. The original Codex sample came from a separate measurement with both clients open. Each measured window was in front at (50, 50), outer size 1440 × 900 physical pixels. The sampler checked the foreground window at every poll.
- A is Arco 1.1.0 development build (CPUI tree `f5e1349b346f4f8811269198d0f7938f3a2d07e6`), SHA-256 of the standalone executable `a0d8965b3558f0537b6791718b6af1643568a6bf7ad2d236da1259827c375997`.
- C is OpenAI.Codex 26.1209.5187.0, SHA-256 of the desktop entry point `ChatGPT.exe` `ada453372ca46d25fb296970b793fd2d0b76870c1cfc7591a208161858171b55`.
- Use disposable home, agent and workspace directories as in the startup test. Create two local conversations per app with Codex CLI 0.177.1 via app-server. Use a loopback Responses provider to replay a single fixed assistant message per conversation. Check the saved UTF-8 text against the two hashes in the JSON. No live inference is timed.

Generate each message by joining these paragraphs or sections with two LF characters. No trailing newline. The plain case repeats the following Python format string with `i` from 1 through 144.

```text
{i:03}  Long conversation sample. Each line has a unique index. 会话窗口滚动测试，比较向上和向下浏览时的响应。
```

The Markdown case repeats this format string with `i` from 1 through 24. Double braces produce literal braces.

~~~~text
## Section {i:02} · Markdown 阅读

- **Review** the changes and check `item_{i}`.
- Nested list example
  - Verify the rendered result.

| Step | Value | Status |
| --- | ---: | --- |
| Read | {i} | Ready |
| Write | {i*2} | Done |

```rust
fn section_{i}() -> usize {{
    {i} * 2
}}
```

> 第 {i} 节。滚动阅读，核对表格和代码。
~~~~

## Procedure and aggregation

1. The updated Arco rows use a separate batch from the original Codex measurements. The current Arco samples are trials 2, 3, 6 and 7 of an eight-trial alternating build comparison. Start a fresh process for each Arco trial, restore the saved conversation, wait five seconds and bring the window to the front. JSON run numbers identify rows across the two batches and do not indicate chronological order. Warm both conversations at the start of each run. Test plain text first, then Markdown. Select each target three times from the other conversation, then scroll five notches up and five down individually. Use Windows mouse events with wheel delta ±120 at window-relative (804, 343). Default font sizes, line wrapping, scroll distance and easing differ.
2. Compare CRC32 values of a 640 × 370 screen rectangle starting at desktop coordinates (510, 205), inside the message column. Use GDI BitBlt and GetBitmapBits in a polling loop. Start the high-resolution timer immediately before mouse release for a sidebar click or injection for a wheel event. The first observed pixel change can include a transition or loading state. It does not guarantee the full document is ready. End after at least 260 ms and 145 ms without further change, or after 1.3 seconds.
3. Each switch, up or down tuple follows the JSON metadata column order. Pool first-change times by application, content and action. Report the median and nearest-rank P95. There are 12 switches and 20 individual wheel samples per direction for each application and content pair. Display refresh, sampling cost and scheduler jitter limit precision. Small differences within a refresh interval are inconclusive.
4. For continuous scrolling, issue 30 up and 30 down events at target intervals of 50 ms. Record event and screen-change times for 3.5 seconds. Pool differences between adjacent change timestamps ending within the first 3 seconds for each application and content pair. Screen polling can skip frames and count other visual changes. These gaps measure observed motion, not renderer frame times or FPS.
5. Use psutil to measure the whole process tree at each end of the continuous trial. Divide CPU time growth of processes present at both ends by elapsed time and 16, then multiply by 100. Sum private committed bytes and working sets at the end and convert to MiB. Report the median of four trials. Shared pages can count more than once. The OpenAI tree included the local CXPalm adapter, Codex and Node helpers. Arco could release its agent process while reading saved replies. Background work and different helper lifetimes affect these totals.
