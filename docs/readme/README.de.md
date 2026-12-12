<p align="center">
  <img src="../../apps/desktop/icon.svg" width="80" height="80" alt="Arco-Icon">
</p>

<h1 align="center">Arco</h1>

<p align="center">
  Ein schnelles, aufgeräumtes Fenster für alle Coding-Agenten auf deinem Rechner.
</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><strong>Download</strong></a> ·
  <a href="../remote.md">Fernzugriff</a> ·
  <a href="../ARCHITECTURE.md">Architektur</a> ·
  <a href="../../CONTRIBUTING.md">Mitwirken</a>
</p>

<p align="center">
  <a href="README.en.md">English</a> ·
  <a href="../../README.md">简体中文</a> ·
  <a href="README.zh-Hant.md">繁體中文</a> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.es.md">Español</a> ·
  <strong>Deutsch</strong> ·
  <a href="README.fr.md">Français</a>
</p>

<p align="center">
  <img src="../images/de/hero.webp" width="100%" alt="Arco im dunklen T3-Chat-Theme mit einem Codex-Thread">
</p>

**Arco** (italienisch für „Bogen“, wie im Lichtbogen) ist eine schlanke native Oberfläche für **22 integrierte Coding-Agenten** – darunter **Claude Code**, **Codex**, **Cursor**, **Antigravity**, **Gemini CLI**, **DeepSeek Harness**, **Grok**, **GitHub Copilot**, **OpenCode**, **Cline**, **CodeBuddy / WorkBuddy**, **Kiro**, **Devin** und **Pi** – sowie jedes [Agent Client Protocol](https://agentclientprotocol.com) (ACP)-Tool, angelehnt an [T3 Code](https://github.com/pingdotgg/t3code).

## Warum Arco

- **Durchsichtig.** Eingaben gehen unverändert an das offizielle Binary – keine System-Prompts, keine Wrapper, keine extra MCP-Server. `CLAUDE.md`, `config.toml`, Hooks, Skills, eigene Gateways und Limits verhalten sich exakt wie im Terminal, und jedes Rohprotokoll zeigt jeden Frame live.
- **Native Windows-Oberfläche.** CPUI zeichnet das Desktopfenster direkt. Der Rust-Kern stellt die Weboberfläche für gekoppelte Browser bereit.
- **Keine Spuren, sauberes Ende.** Arco schreibt nur nach `~/.arco` (`ARCO_HOME` überschreibt den Pfad), liest fremde Stores strikt schreibgeschützt, lässt Projekte unberührt und beendet beim Schließen seine komplette Kindprozess-Hierarchie. App und `~/.arco` löschen genügt zum Deinstallieren.
- **Eine Seitenleiste für alle Tools.** Durchsuche lokale Sitzungen aus Arco, offiziellen Desktop-Apps und CLIs in Englisch und CJK und springe direkt in verknüpfte Subsitzungen (etwa wenn Claude Code `codex exec` startet).
- **Privater Fernzugriff.** Kopple Smartphone oder Browser per Tailscale Serve, eigenem HTTPS-Reverse-Proxy oder im lokalen Netzwerk, gib Befehle unterwegs frei und steuere laufende Züge nach.

## Screenshots

**10 integrierte & eigene Themes**

![Darstellungseinstellungen mit allen 10 integrierten Themes](../images/de/themes.webp)

<details>
<summary>Weitere Screenshots — Rohprotokoll, Freigaben, Subsitzungen und Mobilansicht</summary>

#### Rohprotokoll & Startbefehl

![Rohprotokoll-Panel neben einem Codex-Thread](../images/de/raw-log.webp)

#### Freigabekarte & Warmes-Papier-Theme

![Devin-Berechtigungsabfrage im hellen Theme Warmes Papier](../images/de/permission.webp)

#### Verknüpfte Subsitzung

![Claude-Code-Thread mit geöffneter Codex-Subsitzung](../images/de/linked-child.webp)

#### Mobile Fernfreigabe

<p align="center">
  <img src="../images/de/phone.webp" width="300" alt="Mobile Ansicht mit interaktiven Auswahloptionen">
</p>

</details>

## Unterstützte Agenten

Arco startet direkt das offizielle CLI-Protokoll des jeweiligen Agenten mit deiner vorhandenen Konfiguration und Anmeldung:

| Agent | Protokoll | Was erhalten bleibt |
|---|---|---|
| **Claude Code** | `claude -p` (`stream-json`) | `CLAUDE.md`, Hooks, Skills, Plugins, MCP, Anmeldung |
| **Codex** | `codex app-server` | `~/.codex/config.toml`, ChatGPT-/API-Login, eigene Provider, MCP |
| **20 integrierte ACP-Agenten**<br>Cursor, Antigravity, Gemini CLI, GitHub Copilot, DeepSeek Harness, Grok, OpenCode, Cline, CodeBuddy / WorkBuddy, Qwen Code, Kimi Code, Kiro, Devin, Pi, Goose, Factory Droid, Amp, Auggie, Mistral Vibe, Kilo | Offizielles ACP (`acp` / `--acp` / `--profile acp`) und Community-ACP-Adapter (`amp-acp`, `pi-acp`) | Eigene Tools, Einstellungen und Anmeldung des Agenten |
| **Eigenes ACP** | Beliebiger stdio-ACP-Befehl | Unter **Einstellungen → Agenten** hinzufügen |

## Installation

Laden Sie die [Windows-x64-Version](https://github.com/PPBOND/arco/releases/latest) herunter. Installieren Sie Arco mit `*-setup.exe` für das aktuelle Benutzerkonto oder starten Sie `*-windows-x64.exe` direkt. Prüfen Sie die Datei mit `SHA256SUMS.txt`. Die Programme haben keine Windows-Authenticode-Signatur.

### Server ohne Fenster (Headless)

Denselben Core ohne Desktop-Fenster starten und im Browser öffnen:

```sh
arco serve --open
```

Nützliche Befehle: `arco agents`, `arco threads`, `arco show <thread-id>` und `arco probe`. Vorher sicherstellen, dass mindestens ein unterstützter Agent installiert und angemeldet ist.

## Aus dem Quellcode bauen

Erfordert stabiles Rust ([rust-toolchain.toml](../../rust-toolchain.toml)), Node.js 24 und pnpm 10 (Linux-Systempakete siehe [docs/desktop.md](../desktop.md)).

```sh
# 1. Web-UI bauen (wird in den Rust-Core eingebettet)
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build

# 2. Desktop-Pakete bauen (oder unten nur das Headless-CLI)
cd apps/desktop
pnpm dlx @tauri-apps/cli build

# Nur Headless-CLI
cargo build --release -p arco-cli --features claude,codex,acp,antigravity-store
./target/release/arco serve --open
```

Prüfungen vor einem PR:

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Dokumentation

- [Fernzugriff](../remote.md) — Tailscale Serve, eigener HTTPS-Reverse-Proxy, lokales Netzwerk, Geräte-Kopplung
- [Architektur](../ARCHITECTURE.md) — Core-Design, Speicherstruktur, Tests (Englisch)
- [WebSocket- / RPC-API](../API.md) — UI-Protokollvertrag (Englisch)
- [Desktop-Shell](../desktop.md) — Tauri-2-Build, Plattformpakete, Icons (Englisch)
- [Sicherheitsrichtlinie](../../SECURITY.md) — Datengrenzen, Maskierung, Schwachstellen melden (Englisch)
- [Hinweise zu Antigravity](../agents/antigravity.md) & [Abnahme-Checkliste](../ACCEPTANCE.md) (Englisch)

## Danksagung

- [CPUI](https://github.com/DEEIX-AI/cpui) — Rust-Bibliothek für die Darstellung der nativen Windows-Oberfläche. [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — UI/UX-Referenz; unter der MIT-Lizenz übernommene Präsentationskomponenten sind in [THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md) aufgeführt.
- [Agent Client Protocol](https://agentclientprotocol.com) — einheitliches stdio-Client-Protokoll für Coding-Agenten.
- [LINUX DO](https://linux.do/)

## Lizenz

[MIT](../../LICENSE)
