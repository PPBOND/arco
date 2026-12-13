# Windows desktop startup and resource use

[Per-second samples](windows-desktop-2026-12-13.csv) · [README](../../README.md#性能实测)

On 13 December 2026, we launched each desktop app four times with a new profile. This measures initial setup with no user input. The clients can show different onboarding screens and do different work, including agent discovery, downloads and unpacking. The measurements cannot predict steady-state usage, time to a usable composer, model latency or the cost of the same active conversation.

## Test environment

- Windows 10 Pro x64 build 19045, Core i7-11800H, 16 logical processors available, 23.7 GiB visible RAM. One shared desktop, normal background activity, no cache flush. An existing OpenAI desktop instance stayed running outside the test trees.
- Arco 1.1.0 development build (CPUI tree `f5e1349b346f4f8811269198d0f7938f3a2d07e6`), standalone `arco-desktop.exe` SHA-256 `a0d8965b3558f0537b6791718b6af1643568a6bf7ad2d236da1259827c375997`.
- OpenAI.Codex 26.1209.2770.0 x64, launched via its `chatgpt-desktop.exe` app execution alias. The package manifest names `app/ChatGPT.exe` as its desktop entry point. Its SHA-256 was `8a058c401098c4c0300f2b9b35d43052038c39ede51071517f78b16984f14624`.
- File sizes sum logical lengths. Arco includes the standalone executable and licenses from the [installer](../../apps/windows-cpui/installer/Arco.nsi) (49,001,554 bytes). The OpenAI package's `app` directory includes its bundled tools (1,780,011,495 bytes). Both exclude user data, caches and separately installed tools. These packaging choices affect how much must be installed separately.

## Sampling procedure

1. The table uses four fresh Arco launches and retains the four original Codex launches. Run IDs group samples and preserve the original Codex rows. The two clients were measured in separate batches. Use a fresh temporary working directory for every launch. Redirect `HOME`, `USERPROFILE`, `ARCO_HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `APPDATA`, `LOCALAPPDATA`, `TEMP` and `TMP` to fresh directories. Create the standard AppData directories under the test profile. Pass a fresh `--user-data-dir` to the OpenAI client. Leave installed tools on PATH. Do not sign in, open a project or submit a prompt.
2. Start a monotonic timer immediately before spawning the app. Poll Win32 top-level windows every 25 ms. Record the first visible window owned by the new root PID wider than 300 and taller than 250 pixels. A splash or blank window can qualify. Request a 1536 × 824 outer window at detection and at seconds 5, 10 and 14 for Arco (second 10 for the original Codex runs).
3. With Python 3.12 and psutil 7.2.2, sample the root and its recursive descendants once per second from tick 0 through 30. Record observed dimensions and elapsed seconds after sampling. Include helpers such as Codex CLI, Antigravity and console hosts when present. The OpenAI tree also included a local CXPalm adapter. Exclude unrelated processes, external services and children that exited before inspection. Close only the test tree between runs.

## Recalculate the table

- Each CSV row aggregates one tree. Within each run take the median of ticks 15–30 inclusive for private bytes, working set, process count, threads and handles. Divide bytes by 1,048,576 for MiB. Private bytes measure private committed memory. Working sets include resident shared pages that can count more than once across processes.
- For observed maxima use the highest tree total at ticks 0–30 per run. Sampling misses shorter spikes and work before the window appears.
- For CPU, sum `interval_cpu_ms` at ticks 16–30 and divide by the difference in `elapsed_s` between ticks 30 and 15, then divide by 160 to get percent of the 16-processor machine. Each interval includes user and kernel time for PIDs present at both ends. Process churn can undercount CPU.
- Take the median across the four runs for each metric, including each run's single `window_ms` value. Calculate relative differences before rounding. File sizes were measured once.
