<p align="center">
  <img src="../images/arco/arco.svg" width="100%" alt="Arco · Native Windows · Rust">
</p>

<h1 align="center">Pure Rust. Fast. Clean.</h1>

<p align="center">A native Windows workspace for Codex, Claude Code and ACP tools, using your existing sign-ins.</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><img src="../images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;<strong>Download</strong></a>&ensp;
  <a href="#quick-start"><img src="../images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;Start</a>&ensp;
  <a href="../../README.md#性能实测"><img src="../images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;Benchmarks</a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> &nbsp; <strong>English</strong> &nbsp; <a href="README.zh-Hant.md">繁體中文</a> &nbsp; <a href="README.ja.md">日本語</a> &nbsp; <a href="README.ko.md">한국어</a> &nbsp; <a href="README.es.md">Español</a> &nbsp; <a href="README.de.md">Deutsch</a> &nbsp; <a href="README.fr.md">Français</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/atlas-dark.png">
  <img src="../images/arco/atlas-light.png" width="100%" alt="A Codex conversation in Arco with project history, a Rust snippet and the model picker">
</picture>

**Native desktop**　The Windows UI and session core run together in Rust. CPUI draws the main window. Click the globe in the sidebar or press `Ctrl+Shift+L` to open the browser. WebView2 starts on the first navigation. Choose the system or built-in browser on the first visit to a site and optionally remember it. Right-click to override or forget the choice. Shift-click selects Arco.

**Fast scrolling**　Arco loads recent messages first and fetches older pages on demand. [Benchmarks](../../README.md#性能实测)

**Your prompts stay yours**　Arco preserves your message and your agent’s configuration. It adds no hidden prompts, tools or MCP servers. You can edit and approve any context shared between tools.

## Quick start

Sign in to Codex, Claude Code or a supported ACP tool in your terminal. Add your repository in Arco and open an existing conversation. Press <kbd>Ctrl</kbd> + <kbd>K</kbd> to search its messages.

### Switch models

With the 1.1.0 development build, click the model name below the composer or type `@` to find a model. Check the tool and account, then send. Follow-ups stay with the selected model. A switch requested mid-turn waits for the current work and approvals to finish.

When changing tools, review and edit the selected history before sharing it. Your message stays separate. Cross-account transfers require explicit consent. Returning to a tool resumes its native session when available. If delivery is uncertain, check the native history before retrying.

Open **Usage** to see reported counts, estimates and reservations. Optional budgets can pause future sends in managed conversations. They cannot cap a request already in flight. See the release page for features in the public build.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/diff-dark.png">
  <img src="../images/arco/diff-light.png" width="100%" alt="Review the answer alongside the Git diff">
</picture>

## Install

Starting with 1.0.0, the Windows app checks for updates at startup and asks for confirmation before it runs a verified installer. Earlier builds require a manual upgrade.

Download the [Windows x64 release](https://github.com/PPBOND/arco/releases/latest). Use `*-setup.exe` to install Arco for the current user or `*-windows-x64.exe` to run the desktop app directly. Compare the SHA-256 digest with `SHA256SUMS.txt` before running. The binaries do not have a Windows Authenticode signature.

See the [native Windows build guide](../../apps/windows-cpui/README.md) to build the desktop executable.

## Supported agents

Arco launches each agent's official CLI interface directly with your existing configuration and sign-in:

| Agent | Protocol | What keeps working |
|---|---|---|
| **Claude Code** | `claude -p` (`stream-json`) | `CLAUDE.md`, hooks, skills, plugins, MCP, sign-in |
| **Codex** | `codex app-server` | `config.toml`, ChatGPT / API login, custom providers, MCP |
| **Pi** | `pi --mode rpc` | Your own model gateway by address and key, provider sign-ins, extensions, slash commands |
| **19 built-in ACP agents** | Official ACP (`acp` / `--acp` / `--profile acp`) and community ACP adapters (`amp-acp`) | Each agent's native tools, settings, and auth |
| **Custom ACP** | Any stdio ACP command | Added in **Settings → Harness** |

<details>
<summary><strong>19 built-in ACP agents</strong></summary>

Cursor · Antigravity · Gemini CLI · GitHub Copilot · DeepSeek Harness<br>
Grok · OpenCode · Cline · CodeBuddy / WorkBuddy · Qwen Code<br>
Kimi Code · Kiro · Devin · Goose<br>
Factory Droid · Amp · Auggie · Mistral Vibe · Kilo

</details>

- **Native Windows desktop.** CPUI draws the conversation, file previews and Git changes. The Rust core serves the web client to paired devices.
- **One sidebar across tools.** Browse local sessions from Arco, vendor desktop apps, and CLIs, search full transcripts across English and CJK, and jump straight into linked child sessions (such as Claude Code calling `codex exec`).
- **Private remote access.** Pair a phone or browser over Tailscale Serve, your own HTTPS reverse proxy, or the local network, handle approvals on the move, and steer running turns.

<details>
<summary><strong>Browser gallery</strong></summary>

**10 built-in & custom themes**

![Appearance settings showing all 10 built-in themes](../images/en/themes.webp)

#### Raw wire log & command line

![Raw wire log drawer next to a Codex thread](../images/en/raw-log.webp)

#### Approval card & Warm Paper theme

![Devin permission prompt in Warm Paper light theme](../images/en/permission.webp)

#### Linked child session

![Claude Code thread inspecting a child Codex session](../images/en/linked-child.webp)

#### Mobile & remote approval

<p align="center">
  <img src="../images/en/phone.webp" width="300" alt="Mobile layout showing interactive question choices">
</p>

</details>

### Headless server

Run the same core without a window and open the UI in any browser:

```sh
arco serve --open
```

CLI utilities: `arco agents`, `arco threads`, `arco show <thread-id>`, and `arco probe`. Make sure at least one supported agent is installed and signed in on your machine.

## Build from source

[Windows x64 · CPUI](../../apps/windows-cpui/README.md#build-from-source) · Rust 1.100+ · Node.js 24 · pnpm 10 · Git

```sh
node apps/windows-cpui/prepare-sdk.mjs
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop
```

[CLI](../../crates/arco-cli) · Rust 1.100+

```sh
cargo build --locked --release -p arco-cli --features claude,codex,acp,antigravity-store
```

<details>
<summary>CI · Build from source</summary>

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

</details>

## Documentation

- [Remote access](../remote.md) — Tailscale Serve, custom HTTPS reverse proxy, local network, device pairing boundaries
- [Architecture](../ARCHITECTURE.md) — Core design, storage layout, verifiable cleanliness tests
- [WebSocket / RPC API](../API.md) — UI wire contract
- [Desktop build and packaging](../desktop.md) · [CPUI](../../apps/windows-cpui/README.md)
- [Security policy](../../SECURITY.md) — Data boundaries, redaction rules, reporting vulnerabilities
- [Antigravity notes](../agents/antigravity.md) & [Acceptance checklist](../ACCEPTANCE.md)

## Acknowledgements

- [CPUI](https://github.com/DEEIX-AI/cpui) — The Rust UI framework that draws the native Windows desktop. [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — UI/UX baseline and MIT-licensed presentational components listed in [apps/web/THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md).
- [Agent Client Protocol](https://agentclientprotocol.com) — unified stdio client protocol across coding agents.
- [LINUX DO](https://linux.do/)

## License

[MIT](../../LICENSE)
