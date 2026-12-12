# Desktop shell (`apps/desktop`)

The Windows entry point runs the [native CPUI desktop](../apps/windows-cpui/README.md)
and the Rust core in one process. The desktop talks to the core over the local
authenticated connection. Paired browsers load the separate web client.
Tauri tooling packages the Windows executable in an NSIS installer.

The macOS and Linux shells use a Tauri 2 window that opens the URL served by
the core. On those platforms, `frontend/` supplies the temporary startup page.

## Run in development

Run `cargo run -p arco-desktop` from the workspace root to start the
embedded core and the desktop window. To point the shell at an existing
development server, set `ARCO_DESKTOP_URL`:

```sh
ARCO_DESKTOP_URL=http://127.0.0.1:8080 cargo run -p arco-desktop
```

With the embedded core, turn on **Keep running when the window closes** under
**Settings → General → Running in the background**. The setting takes effect immediately and is saved
as `closeToTray` in the Arco data directory's `config.json`. **Start at sign-in**
next to it registers a login entry for the current user that launches the binary
with `--autostart` (Windows `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`,
macOS `~/Library/LaunchAgents/Arco.plist`, Linux `~/.config/autostart/Arco.desktop`;
the entry is named `Arco`, which the Windows uninstaller also removes). Such a launch
creates the window hidden, so Arco waits in the tray. The switch reads the system's
entry each time, so removing it in Task Manager or System Settings shows up as off.
The tray's **Open Arco** action restores the window, and **Quit** stops the core
and exits the application. On macOS, opening Arco again from the Dock also
restores its window while the core continues running. The window closes
normally in development URL mode.

Useful knobs while developing:

- `CARGO_TARGET_DIR=target/desktop` keeps this heavy dependency tree out of
  the default `target/` dir.
- Second launch of the binary focuses the existing window (single instance).
- `--new-instance`, `ARCO_MULTI_INSTANCE=1`, or a different executable name
  allows a separate window. Use a different `ARCO_HOME` for each embedded core.
- Links outside the core's origin open in the system browser.

## Build

From `apps/desktop` (the Tauri CLI finds `src-tauri/` automatically):

```sh
pnpm dlx @tauri-apps/cli build
```

or `cargo build --release -p arco-desktop` for just the binary without
bundling. Bundle targets come from the per-platform config files
(`tauri.windows.conf.json`, `tauri.macos.conf.json`, `tauri.linux.conf.json`):
NSIS on Windows, `.app` + `.dmg` on macOS, AppImage + deb on Linux.

### Windows

Prepare the pinned CPUI SDK and the remote web assets as described in the
[Windows build guide](../apps/windows-cpui/README.md). The Windows installer
skips WebView2 setup. Run the installer for the current user or run the x64
desktop executable directly.

### macOS

- `xcode-select --install` for the toolchain; nothing else is needed.
- Output: `bundle/macos/Arco.app` and `bundle/dmg/Arco_*.dmg`.

### Linux

Debian/Ubuntu packages needed before building:

```sh
sudo apt update
sudo apt install -y \
  build-essential curl wget file libssl-dev \
  libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev \
  libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev \
  patchelf
```

`patchelf` is used by the AppImage bundler; `fuse`/`libfuse2` is needed to run
the resulting AppImage on distros without FUSE 3.

The Linux release workflow builds on Ubuntu 24.04 and launches the resulting AppImage before uploading it. To check the native window, Python ACP handshake, default file opener, and listener shutdown, run:

```sh
APPIMAGE_EXTRACT_AND_RUN=1 xvfb-run -a node .github/scripts/smoke-appimage.mjs path/to/Arco.AppImage
```

## GitHub release

After pushing a version tag, start the release workflow from `main` with
`gh workflow run release.yml --ref main -f tag=<tag>`. It checks out that tag
for verification and packaging. The platform jobs reuse dependency caches
across releases. The workflow attaches the installers only after verification
and every package job pass, then leaves the release as a draft for publication.
Before publishing, fill in the draft's **What's changed** section: Settings →
About shows it, without the download table, when the update is offered.

## Icons

`apps/desktop/icon.svg` is the source. Regenerate the set after changing it:

```sh
pnpm dlx @resvg/resvg-js-cli --fit-width 1024 icon.svg icon.png
pnpm dlx @tauri-apps/cli icon icon.png -o src-tauri/icons
```
