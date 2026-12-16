# Desktop entry points

The [desktop launcher](../apps/desktop/src-tauri/src/main.rs) starts `arco-desktop`. On Windows it handles SSH password requests before handing normal startup to the [native CPUI desktop](../apps/windows-cpui/README.md). The window, tray and Rust core run in one process. The default connector uses authenticated in-memory channels. The core also serves the browser client for paired devices.

On macOS and Linux, a Tauri 2 window opens the URL served by the core. On those platforms, `apps/desktop/frontend/` supplies the temporary startup page. Windows builds use the native resource compiler and package directly with NSIS.

## Run in development

Follow the [checkout instructions](../CONTRIBUTING.md#prepare-a-checkout) first. On Windows, `cargo run --locked -p arco-desktop` starts the embedded core and window. On macOS and Linux, add `--features webview-build` for the platform shell and its permission manifests. For a cross-build, transfer the [Windows executable](../apps/windows-cpui/README.md#build-from-source) to the target machine.

Run with a disposable `ARCO_HOME` for testing. Use the default connection to reproduce ordinary startup. To diagnose transport differences on Windows, `CPUI_DIAGNOSTIC_TRANSPORT=websocket` routes the embedded client through the loopback server. Unset it before measuring normal desktop behavior.

To attach to a separately running development core, set `ARCO_DESKTOP_URL` to its full local launch URL, including the `#token=…` fragment printed by `arco serve`. Keep that value private. Clear the variable to restore embedded operation.

## First message on Windows

The embedded desktop overlaps agent startup with typing a nonempty draft. The hint includes the active agent, the working directory, a saved thread ID when relevant and Claude launch choices. It contains no prompt or attachment. The desktop limits repeated hints for the same target to one per 30 seconds and bounds preparation to 10 seconds. The send button shows progress while the request is outstanding. Existing draft persistence, delivery receipts and recovery still govern submission.

- Codex starts the app server for the correct profile and prefetches a single model list for up to 30 seconds. Permission profiles, requirements and project configuration are read again at use.
- Antigravity initializes the ACP connection. This hint never requests a new session.
- Claude Code can prepare one unsent process for a new conversation in a known directory. A send can claim the pending handshake for up to 60 seconds if the working directory and all selected options match. Saved conversations, new worktrees and scratch directories wait for explicit submission. Unclaimed processes expire during maintenance.

The adapters fall back to the usual launch path if preparation is unavailable. A send failure never triggers a second send through this mechanism. Run the three adapter fixtures and the native first-send test in a disposable environment to check the handoff without live prompts.

## Codex versions on Windows

With the embedded core, open **Settings → Agents → Codex → CLI & models**. The version next to the agent comes from the running app server. The list under **Versions and advanced settings** shows paths and local package metadata. A CXPalm build number identifies its distribution, not a Codex CLI version.

- **Scan** looks for local installations. **Follow newer local versions** is opt-in. It considers the system resolver and Arco-managed installs. Other detected executables require an explicit selection. Choosing an installation or rolling back pins it for that agent.
- **Check for updates** requests the stable platform version from npm. **Install & switch** downloads the official platform package and checks its SHA-512 before extracting it into a per-version directory under `ARCO_HOME/codex-cli`. Existing versions and the system PATH are preserved.
- **Refresh models** probes a new app server and requires a native model list. If the probe fails, the old selection remains in place. Busy profiles defer activation until their turns, requests, queues and background work finish. Waiting can be cancelled and is local to the running desktop. Idle threads resume on demand after activation.
- **Additional model IDs** accepts up to 32 identifiers separated by commas. Arco stores these in the agent's `ARCO_CODEX_MODELS` override and removes the override before starting the CLI. Native choices win duplicates. Manual entries grant no access and add no synthetic reasoning or speed choices.
- The desktop checks for local changes about every two minutes. A changed binary, root `config.toml` or referenced `model_catalog_json` triggers revalidation. A catalog older than the executable is a hint, not proof of missing models. Arco leaves the original TOML and catalog files intact.

## Window and tray

With an embedded core, **Keep running when the window closes** in **Settings → General** takes effect immediately. The core saves it as `closeToTray` in `config.json`. The tray's **Open Arco** action restores the window. **Quit** stops the core and exits. On macOS, selecting Arco in the Dock also restores its window.

**Start at sign-in** registers the current user's login entry with `--autostart`. The application starts in the tray with its window hidden. The switch reads the current system entry so that a change in the OS is reflected in Settings.

| Platform | Login entry |
| --- | --- |
| Windows | `Arco` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. The uninstaller removes this entry. |
| macOS | `~/Library/LaunchAgents/Arco.plist` |
| Linux | `~/.config/autostart/Arco.desktop` |

A second launch normally focuses the existing window. Use `--new-instance`, `ARCO_MULTI_INSTANCE=1` or a distinct executable name for a separate window. Each embedded core needs a separate `ARCO_HOME` because the core holds an exclusive lock.

## Build

### Windows

Follow the [Windows build guide](../apps/windows-cpui/README.md#build-from-source) for the pinned CPUI SDK, embedded browser assets and x64 GNU product build. Run the [packaging script](../apps/windows-cpui/installer/package.ps1) with the compiled executable and stock NSIS 3. The [installer](../apps/windows-cpui/installer/Arco.nsi) includes CPUI and font licenses, preserves the per-user installation path and accepts `/P /UPDATE /R` from the native updater. Older builds without a graceful exit handler must be closed manually. Check both the standalone executable and the installed application.

During an interactive upgrade, Setup asks to close the current user's Arco.
Confirm active work in Arco itself. Setup waits for the process to exit and
reserves its single-instance mutex until file replacement is complete.
If the process stays open or the executable is locked, retry after quitting
the remaining instance or cancel to keep the existing executable. Silent
installs return a failure instead of forcing an exit.

### Other desktop platforms

Prepare the browser assets with `pnpm --dir apps/web build` from the root. Run `pnpm dlx @tauri-apps/cli build` from `apps/desktop` to bundle for the host. The bundle configuration enables `webview-build`. Use `cargo build --locked --release -p arco-desktop --features webview-build` at the root for the executable alone.

### macOS

Install the command line tools with `xcode-select --install`. Bundle outputs include `bundle/macos/Arco.app` and `bundle/dmg/Arco_*.dmg`.

### Linux

On Debian or Ubuntu, install the desktop dependencies before building.

```sh
sudo apt update
sudo apt install -y \
  build-essential curl wget file libssl-dev \
  libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev \
  libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev \
  patchelf
```

The AppImage bundler uses `patchelf`. Install `fuse` or `libfuse2` to run
the resulting AppImage on distros without FUSE 3.

The Linux release workflow launches the resulting AppImage before uploading it. This smoke test checks the window, Python ACP handshake, default file opener and listener shutdown.

```sh
APPIMAGE_EXTRACT_AND_RUN=1 xvfb-run -a node .github/scripts/smoke-appimage.mjs path/to/Arco.AppImage
```

## Release checklist

1. Confirm the destination repository, approved platforms and release revision. Choose a new version. Keep the root and native Cargo manifests, both lockfiles, `apps/web/package.json` and `apps/desktop/src-tauri/tauri.conf.json` in sync. Match the tag, binary and installer to that version.
2. Run `node scripts/check-native-options.mjs` after Codex or Claude Code updates and before a release. Review newly exposed options. Run the affected tests and compare [release performance](performance.md) under matching conditions.
3. Verify installation, upgrade and rollback on Windows, including settings, session access, tray behavior and shutdown. Keep existing data recoverable. Record the exact build, checksums and test scope.
4. Follow [signed Windows updates](../apps/windows-cpui/README.md#signed-windows-updates). Sign the final installer on the maintainer's local machine. Keep the private key off build hosts and CI. Verify the manifest, detached signature and installer together, including cancellation before restart.
5. Publish only approved artifacts. Write the release title and notes in Simplified Chinese. Check the public asset URLs and verify the downloaded bytes. Keep private logs, signing material and machine-specific paths out of public assets.

The [multi-platform workflow](../.github/workflows/release.yml) has its own build matrix and signing options. Inspect its targets and SDK setup before dispatch. The Windows signing steps above use the maintainer's local key.

## Reopening a conversation

Windows remembers the last successfully displayed main conversation in
`native-drafts-v1/last-thread` under the active Arco home. The background
writer stores only the full thread ID, including its agent profile. On the
first visible launch, Arco requests its newest history page directly.
An explicit navigation or a new chat takes priority. Deleted conversations
return to the empty view. The browser keeps its own per-client selection.

## Icons

Use a square PNG of at least 1024 px for `apps/desktop/icon.png`. From `apps/desktop`, regenerate the platform icons, browser favicon and README banner with Node.js. Sharp is only needed when updating the artwork.

```sh
npm install --no-save --no-package-lock sharp@0.34.5
node generate-icons.cjs
```

Rebuild the web client before compiling the desktop executable so paired devices receive the same icon.
