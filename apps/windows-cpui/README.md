# Windows CPUI desktop

The Windows `arco-desktop` entry uses this native CPU-rendered UI and the existing Rust core's authenticated WebSocket. The remote browser keeps the original web client. See the [Windows review and test results](../../docs/evidence/windows-cpui/native-050/README.md) for the scope of the native checks.

## Run the fixture

On Windows x64, extract the prototype ZIP. From PowerShell 7 run `./apps/windows-cpui/start-demo.ps1`. Creating the disposable Codex fixture and running its deterministic replay agent requires Node 24 or newer. The native UI has no Node or WebView2 runtime dependency. The fixture creates its own home beneath the Windows temporary directory. A new launch of the script creates a fresh history.

Open **Benchmark text** (3,000 messages), inspect the historical animated GIF, click through to **100%**, then close the image. Send `selection replay` to the fixture. Scroll up and select a previous sentence during the reply. **跳到最新** returns to the end marker. **Benchmark heavy** contains 30,000 messages; scroll to the beginning of the loaded page and choose **加载更早的消息** to load another page. A bare launch of the executable uses the ordinary Arco home, subject to the core's existing lock, settings and agent permissions.

## Build from source

Run `node apps/windows-cpui/prepare-sdk.mjs` from the repository. It checks out DEEIX-AI/cpui at `4da1047e52188abc401ef2c61330541dffafb34a` and applies [the GIF patch](../../third_party/cpui/animated-gif.patch) and [the native-document patch](../../third_party/cpui/native-document.patch). It verifies the upstream commit and resulting tree `240fad0f6c120542864592b7369cedd52473f8d1`. Preserve local SDK edits when verification fails.

Use the existing NAS Windows GNU toolchain with Rust 1.99 or newer. Prepare the original remote browser assets in `apps/web/dist` before compiling. Build the standalone fixture executable with `cargo build --locked --release --target x86_64-pc-windows-gnu --manifest-path apps/windows-cpui/Cargo.toml`, and the product entry with `cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop`. Build Windows test executables with `cargo test --locked --release --no-run --target x86_64-pc-windows-gnu --manifest-path apps/windows-cpui/Cargo.toml`, then run the affected cases on Windows. The native lockfile also pins the dependencies of the reused SDK combobox checks.

## Scope

The original UI and screenshot index supply the visual reference. The reader uses native rich runs, inline raster math, syntax spans, table cells and bounded GIF playback. Unsupported math retains its source. The product surfaces and their focused tests are under active migration; only checked entries in the migration record establish accepted behavior. Measurements in `prototype/` describe the earlier conversation prototype, rather than the complete desktop application.
