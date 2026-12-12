<p align="center">
  <img src="../../apps/desktop/icon.svg" width="80" height="80" alt="Arco icon">
</p>

<h1 align="center">Arco</h1>

<p align="center">
  One fast, clean window for every coding agent on your machine.
</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><strong>Download</strong></a> ·
  <a href="../../docs/remote.md">Remote access</a> ·
  <a href="../../docs/ARCHITECTURE.md">Architecture</a> ·
  <a href="../../CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <strong>English</strong> ·
  <a href="../../docs/readme/README.zh-CN.md">简体中文</a> ·
  <a href="../../docs/readme/README.zh-Hant.md">繁體中文</a> ·
  <a href="../../docs/readme/README.ja.md">日本語</a> ·
  <a href="../../docs/readme/README.ko.md">한국어</a> ·
  <a href="../../docs/readme/README.es.md">Español</a> ·
  <a href="../../docs/readme/README.de.md">Deutsch</a> ·
  <a href="../../docs/readme/README.fr.md">Français</a>
</p>

<p align="center">
  <img src="../../docs/images/en/hero.webp" width="100%" alt="Arco with T3 Chat dark theme showing a Codex thread">
</p>

**Arco** (Italian for "arc", as in an electric arc) is a lightweight native UI for **22 built-in coding agents** — including **Claude Code**, **Codex**, **Cursor**, **Antigravity**, **Gemini CLI**, **DeepSeek Harness**, **Grok**, **GitHub Copilot**, **OpenCode**, **Cline**, **CodeBuddy / WorkBuddy**, **Kiro**, **Devin**, and **Pi** — plus any [Agent Client Protocol](https://agentclientprotocol.com) (ACP) tool, styled after [T3 Code](https://github.com/pingdotgg/t3code).

Arco uses [CPUI](../../apps/windows-cpui/README.md) for the Windows desktop and keeps the web client for remote browsers.

## Why Arco

- **Transparent.** Prompts go straight to the official agent binary untouched — no injected system instructions, wrappers, tools, or MCP servers. `CLAUDE.md`, `config.toml`, hooks, skills, custom gateways, and rate limits work just like the terminal, and any thread's raw wire log lets you inspect every frame.
- **Native Windows desktop.** CPUI draws the conversation, file previews and Git changes. The Rust core serves the web client to paired devices.
- **Zero footprint, clean exit.** Arco writes only inside `~/.arco` (`ARCO_HOME` overrides), reads other tools' stores read-only, leaves projects untouched, and terminates its managed child tree on exit. Remove the app and `~/.arco` to uninstall completely.
- **One sidebar across tools.** Browse local sessions from Arco, vendor desktop apps, and CLIs, search full transcripts across English and CJK, and jump straight into linked child sessions (such as Claude Code calling `codex exec`).
- **Private remote access.** Pair a phone or browser over Tailscale Serve, your own HTTPS reverse proxy, or the local network, handle approvals on the move, and steer running turns.

## Web interface screenshots

**10 built-in & custom themes**

![Appearance settings showing all 10 built-in themes](../../docs/images/en/themes.webp)

<details>
<summary>More screenshots — raw wire log, approvals, linked child sessions, and mobile</summary>

#### Raw wire log & command line

![Raw wire log drawer next to a Codex thread](../../docs/images/en/raw-log.webp)

#### Approval card & Warm Paper theme

![Devin permission prompt in Warm Paper light theme](../../docs/images/en/permission.webp)

#### Linked child session

![Claude Code thread inspecting a child Codex session](../../docs/images/en/linked-child.webp)

#### Mobile & remote approval

<p align="center">
  <img src="../../docs/images/en/phone.webp" width="300" alt="Mobile layout showing interactive question choices">
</p>

</details>

## Supported agents

Arco launches each agent's official CLI interface directly with your existing configuration and sign-in:

| Agent | Protocol | What keeps working |
|---|---|---|
| **Claude Code** | `claude -p` (`stream-json`) | `CLAUDE.md`, hooks, skills, plugins, MCP, sign-in |
| **Codex** | `codex app-server` | `~/.codex/config.toml`, ChatGPT / API login, custom providers, MCP |
| **20 built-in ACP agents**<br>Cursor, Antigravity, Gemini CLI, GitHub Copilot, DeepSeek Harness, Grok, OpenCode, Cline, CodeBuddy / WorkBuddy, Qwen Code, Kimi Code, Kiro, Devin, Pi, Goose, Factory Droid, Amp, Auggie, Mistral Vibe, Kilo | Official ACP (`acp` / `--acp` / `--profile acp`) and community ACP adapters (`amp-acp`, `pi-acp`) | Each agent's native tools, settings, and auth |
| **Custom ACP** | Any stdio ACP command | Added in **Settings → Agents** |

## Install

Starting with 1.0.0, the Windows app checks for updates at startup and asks for confirmation before it runs a verified installer. Earlier builds require a manual upgrade.

Download the [Windows x64 release](https://github.com/PPBOND/arco/releases/latest). Use `*-setup.exe` to install Arco for the current user or `*-windows-x64.exe` to run the desktop app directly. Compare the SHA-256 digest with `SHA256SUMS.txt` before running. The binaries do not have a Windows Authenticode signature.

See the [native Windows build guide](../../apps/windows-cpui/README.md) to build the desktop executable.

### Headless server

Run the same core without a window and open the UI in any browser:

```sh
arco serve --open
```

CLI utilities: `arco agents`, `arco threads`, `arco show <thread-id>`, and `arco probe`. Make sure at least one supported agent is installed and signed in on your machine.

## Build from source

Requires stable Rust ([rust-toolchain.toml](../../rust-toolchain.toml)), Node.js 24, and pnpm 10 (see [docs/desktop.md](../../docs/desktop.md) for Linux packages).

```sh
# 1. Web UI (embedded into Rust core at build time)
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build

# 2. Desktop installers (or headless CLI below)
cd apps/desktop
pnpm dlx @tauri-apps/cli build

# Headless CLI only
cargo build --release -p arco-cli --features claude,codex,acp,antigravity-store
./target/release/arco serve --open
```

Checks before opening a PR:

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Documentation

- [Remote access](../../docs/remote.md) — Tailscale Serve, custom HTTPS reverse proxy, local network, device pairing boundaries
- [Architecture](../../docs/ARCHITECTURE.md) — Core design, storage layout, verifiable cleanliness tests
- [WebSocket / RPC API](../../docs/API.md) — UI wire contract
- [Desktop shell](../../docs/desktop.md) — Native Windows entry, platform packaging and icons
- [Security policy](../../SECURITY.md) — Data boundaries, redaction rules, reporting vulnerabilities
- [Antigravity notes](../../docs/agents/antigravity.md) & [Acceptance checklist](../../docs/ACCEPTANCE.md)

## Acknowledgements

- [CPUI](https://github.com/DEEIX-AI/cpui) — The Rust UI framework that draws the native Windows desktop. [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — UI/UX baseline and MIT-licensed presentational components listed in [apps/web/THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md).
- [Agent Client Protocol](https://agentclientprotocol.com) — unified stdio client protocol across coding agents.
- [LINUX DO](https://linux.do/)

## License

[MIT](../../LICENSE)
