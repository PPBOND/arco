# Native Windows desktop

The shipping [arco-desktop entry](../desktop/src-tauri/src/lib.rs) calls [`arco_windows_cpui::run`](src/lib.rs). CPUI draws the window on the CPU. The [backend](src/backend.rs) talks to the embedded Rust core through an authenticated in-process connector. Paired browsers use the separate [web client](../web). Node.js is a development dependency for preparing assets and replaying test data.

## Build from source

Run the following commands from the repository root on the build host. Use Git, Node.js 24, pnpm 10, Rust 1.100 or newer and the Windows GNU x64 toolchain. Prepare the browser bundle before Cargo embeds it for remote access.

```sh
node apps/windows-cpui/prepare-sdk.mjs
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop
```

The default product output is `target/x86_64-pc-windows-gnu/release/arco-desktop.exe`. Use this executable for startup, window, tray, SSH and installer checks. See [desktop packaging](../../docs/desktop.md#build).

### Package on Windows

Install NSIS 3 and run PowerShell 7 from the repository root. The executable must include Arco's product name and version. For a cross-build, copy the compiled executable to the packaging host first.

```powershell
./apps/windows-cpui/installer/package.ps1 -Executable target/x86_64-pc-windows-gnu/release/arco-desktop.exe -MakeNsis "${env:ProgramFiles(x86)}/NSIS/makensis.exe"
```

The script writes the standalone executable, per-user installer and SHA-256 checksums to `target/windows-bundle`. Pass `-OutputDirectory` to choose another directory. An optional `-CertificateThumbprint` enables Windows SDK Authenticode signing of the application, uninstaller and installer. The native resource build uses `windres` or the Windows SDK resource compiler.

### SDK and product assets

[prepare-sdk.mjs](prepare-sdk.mjs) pins [CPUI v0.3.0](https://github.com/DEEIX-AI/cpui/releases/tag/v0.3.0) at commit `6987c46fff839ce23111bcb3754d167e0b4d6978`. It applies the [upstream performance fixes](../../third_party/cpui/upstream-0.3.patch), [Arco integration](../../third_party/cpui/arco-0.3.patch) and [caret painting](../../third_party/cpui/caret-0.3.patch) in order. The expected tree under `.orchestra/cpui-sdk` is `c4553d616bd8330bcefd899ddf03a72be4f7dae1`. The SDK includes the CPUI 0.3 test harness for integration tests. The app tests retain their [direct frame driver](src/test_driver.rs) for precise input control.

A clean, recognized 0.1.4 SDK is moved to a sibling directory ending in `-previous` only after the replacement is verified. Keep this backup for rollback. On a mismatch, preserve the entire modified SDK before preparing a fresh one. To build an older release use a separate checkout with its own preparation script. The [notices](../../third_party/cpui/README.md) describe the patches and licenses.

Use `CPUI_TRACE=1` to diagnose frame timing and the source of Windows redraws. An application frame may skip presentation only when the window is valid and undamaged. Native paint, restore and DPI transitions still need a valid frame. Leave tracing off for ordinary timing comparisons.

Normal builds consume the checked-in [product assets](assets/product.json). Changes to shared themes, translations or icons may require regeneration with [sync-assets.mjs](sync-assets.mjs). That script also expects unpacked icon and theme packages under `.orchestra/native-assets/`. Check its input paths before running it and review the resulting diff.

## Native tests

This directory has its own Cargo workspace and lockfile. Build the native library test harness separately from root workspace tests.

```sh
cargo test --locked --release --no-run --target x86_64-pc-windows-gnu --manifest-path apps/windows-cpui/Cargo.toml --lib
```

Use the test executable path printed by Cargo. On Windows, set `$testExe` to the path of that executable and use PowerShell 7 to list or filter cases.

```powershell
& $testExe --list
& $testExe history_worker_limit_changes_at_six_available_cpus --test-threads=1
& $testExe late_history_success_and_failure_cannot_replace_the_new_thread_state --test-threads=1
```

Check the number of tests that actually ran. For tests that export frames, set `ARCO_SNAPSHOT_DIR` to a fresh output directory. Inspect the images at the tested size. The [recorded native checks](../../docs/evidence/windows-cpui/native-050/README.md) apply only to their stated revision and fixtures.

## Run the replay fixture

Build the standalone executable on the build host using the native manifest.

```sh
cargo build --locked --release --target x86_64-pc-windows-gnu --manifest-path apps/windows-cpui/Cargo.toml
```

On Windows x64, pass the resulting executable to [start-demo.ps1](start-demo.ps1) from the repository root. Adjust the path if you copied it from another machine.

```powershell
./apps/windows-cpui/start-demo.ps1 -Executable ./apps/windows-cpui/target/x86_64-pc-windows-gnu/release/arco-windows-cpui.exe
```

The script creates a disposable Codex profile, workspace and Arco home in a fresh temporary directory. Launching the executable directly uses the ordinary home unless you supply your own environment.

1. Open **Benchmark text** with 3,000 messages. Check the animated GIF, open it at **100%** and close it.
2. Send `selection replay`. Scroll up and select an earlier sentence during the reply. Check that the selection stays anchored. Use **跳到最新** to reach the end marker.
3. Open **Benchmark heavy** with 30,000 messages. Scroll to the beginning of the loaded page and choose **加载更早的消息**. Verify that the reading position survives the prepend.

## Signed Windows updates

The desktop checks the latest GitHub release for `latest.json`. The installer URL must match the repository, tag and x64 filename. The desktop verifies the signed version and installer bytes against [the public key](updater.pub) before displaying the final restart confirmation. Dismissing the dialog cancels installation. Windows Authenticode signing is a separate operation.

Use [sign.ps1](installer/sign.ps1) with Minisign and the maintainer’s Ed25519 key to sign the finished installer locally. The script verifies the signature against the public key and writes a base64-encoded `.sig` file. The trusted comment binds both the installer name and version.

```powershell
./apps/windows-cpui/installer/sign.ps1 -Installer target/windows-bundle/Arco-1.1.0-windows-x64-setup.exe -KeyFile $HOME/.minisign/minisign.key
```

Use the version being released in the installer path. Publish the installer, detached signature and manifest together. The manifest uses the `windows-x86_64` platform with the absolute GitHub release asset URL and detached signature string. Keep the private key on the maintainer's local machine. Forks need their own updater key and repository URL.

The ignored `signed_windows_release_matches_the_embedded_key_and_rejects_tampering` test reads downloaded assets from `ARCO_SIGNED_RELEASE_DIR`. It checks the signature, version and rejection of a one-byte change in memory without executing the installer.
