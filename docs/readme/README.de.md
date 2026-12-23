<p align="center">
  <img src="../images/arco/arco.svg" width="100%" alt="Arco · Native Windows · Rust">
</p>

<h1 align="center">Reines Rust. Schnell. Klar.</h1>

<p align="center">Eine native Windows-App für Codex, Claude Code und ACP-Tools mit deinen bestehenden Anmeldungen.</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><img src="../images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;<strong>Download</strong></a>&ensp;
  <a href="#einstieg"><img src="../images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;Start</a>&ensp;
  <a href="../../README.md#性能实测"><img src="../images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;Messwerte</a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> &nbsp; <a href="README.en.md">English</a> &nbsp; <a href="README.zh-Hant.md">繁體中文</a> &nbsp; <a href="README.ja.md">日本語</a> &nbsp; <a href="README.ko.md">한국어</a> &nbsp; <a href="README.es.md">Español</a> &nbsp; <strong>Deutsch</strong> &nbsp; <a href="README.fr.md">Français</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/atlas-dark.png">
  <img src="../images/arco/atlas-light.png" width="100%" alt="Arco mit Projektliste, Codex-Chat, Rust-Code und Modellauswahl">
</picture>

**Nativ in Rust**　Windows-Oberfläche und Sitzungskern laufen in einem Prozess. CPUI zeichnet das Hauptfenster. Der Globus in der Seitenleiste oder `Ctrl+Shift+L` öffnet den Browser. WebView2 startet erst beim Aufruf einer Webseite. Beim ersten Besuch lässt sich der Standardbrowser oder der interne Browser pro Website speichern. Ein Rechtsklick ändert die Wahl einmalig oder löscht sie.

**Flüssiges Scrollen**　Arco lädt die neuesten Nachrichten zuerst und ältere Seiten bei Bedarf. [Messwerte](../../README.md#性能实测)

**Unveränderte Eingaben**　Deine Einstellungen bleiben erhalten. Arco ergänzt keine versteckten Anweisungen, Tools oder MCP-Server. Den Kontext für ein anderes Tool kannst du vor der Übergabe bearbeiten und freigeben.

## Einstieg

Melde dich im Terminal bei Codex, Claude Code oder einem unterstützten ACP-Tool an. Füge dein Repository in Arco hinzu und öffne einen vorhandenen Chat. Mit <kbd>Strg</kbd> + <kbd>K</kbd> durchsuchst du die Nachrichten.

### Modellwechsel

In der Entwicklungsversion 1.1.0 klickst du unter dem Eingabefeld auf den Modellnamen oder suchst mit `@`. Prüfe Tool und Konto vor dem Senden. Folgefragen gehen an das ausgewählte Modell. Während einer Aufgabe wartet der Wechsel, bis die Arbeit und offene Freigaben abgeschlossen sind.

Vor einem Toolwechsel kannst du den ausgewählten Verlauf prüfen und bearbeiten. Deine Nachricht bleibt separat. Für die Weitergabe an ein anderes Konto ist deine ausdrückliche Zustimmung erforderlich. Beim Zurückwechseln setzt Arco nach Möglichkeit die ursprüngliche Sitzung fort. Prüfe bei unklarer Zustellung vor dem erneuten Senden den Verlauf.

Die Verbrauchsansicht zeigt gemeldete, geschätzte und reservierte Token. Budgets können weitere Nachrichten in verwalteten Chats anhalten. Für laufende Anfragen gilt keine feste Obergrenze. Die Funktionen der veröffentlichten Version stehen auf der Release-Seite.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/diff-dark.png">
  <img src="../images/arco/diff-light.png" width="100%" alt="Antwort und Git-Diff nebeneinander">
</picture>

## Installation

Laden Sie die [Windows-x64-Version](https://github.com/PPBOND/arco/releases/latest) herunter. Installieren Sie Arco mit `*-setup.exe` für das aktuelle Benutzerkonto oder starten Sie `*-windows-x64.exe` direkt. Prüfen Sie die Datei mit `SHA256SUMS.txt`. Die Programme haben keine Windows-Authenticode-Signatur.

## Unterstützte Agenten

Arco startet direkt das offizielle CLI-Protokoll des jeweiligen Agenten mit deiner vorhandenen Konfiguration und Anmeldung:

| Agent | Protokoll | Was erhalten bleibt |
|---|---|---|
| **Claude Code** | `claude -p` (`stream-json`) | `CLAUDE.md`, Hooks, Skills, Plugins, MCP, Anmeldung |
| **Codex** | `codex app-server` | `config.toml`, ChatGPT-/API-Login, eigene Provider, MCP |
| **Pi** | `pi --mode rpc` | Eigenes Modell-Gateway mit Adresse und Schlüssel, Anmeldungen bei Anbietern, Erweiterungen, Slash-Befehle |
| **19 integrierte ACP-Agenten** | Offizielles ACP (`acp` / `--acp` / `--profile acp`) und Community-ACP-Adapter (`amp-acp`) | Eigene Tools, Einstellungen und Anmeldung des Agenten |
| **Eigenes ACP** | Beliebiger stdio-ACP-Befehl | Unter **Einstellungen → Harness** hinzufügen |

<details>
<summary><strong>19 integrierte ACP-Agenten</strong></summary>

Cursor · Antigravity · Gemini CLI · GitHub Copilot · DeepSeek Harness<br>
Grok · OpenCode · Cline · CodeBuddy / WorkBuddy · Qwen Code<br>
Kimi Code · Kiro · Devin · Goose<br>
Factory Droid · Amp · Auggie · Mistral Vibe · Kilo

</details>

- **Native Windows-Oberfläche.** CPUI zeichnet das Desktopfenster direkt. Der Rust-Kern stellt die Weboberfläche für gekoppelte Browser bereit.
- **Eine Seitenleiste für alle Tools.** Durchsuche lokale Sitzungen aus Arco, offiziellen Desktop-Apps und CLIs in Englisch und CJK und springe direkt in verknüpfte Subsitzungen (etwa wenn Claude Code `codex exec` startet).
- **Privater Fernzugriff.** Kopple Smartphone oder Browser per Tailscale Serve, eigenem HTTPS-Reverse-Proxy oder im lokalen Netzwerk, gib Befehle unterwegs frei und steuere laufende Züge nach.

<details>
<summary><strong>Browseransicht</strong></summary>

**10 integrierte & eigene Themes**

![Darstellungseinstellungen mit allen 10 integrierten Themes](../images/de/themes.webp)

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

### Server ohne Fenster (Headless)

Denselben Core ohne Desktop-Fenster starten und im Browser öffnen:

```sh
arco serve --open
```

Nützliche Befehle: `arco agents`, `arco threads`, `arco show <thread-id>` und `arco probe`. Vorher sicherstellen, dass mindestens ein unterstützter Agent installiert und angemeldet ist.

## Aus dem Quellcode bauen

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
<summary>CI · Aus dem Quellcode bauen</summary>

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

</details>

## Dokumentation

- [Fernzugriff](../remote.md) — Tailscale Serve, eigener HTTPS-Reverse-Proxy, lokales Netzwerk, Geräte-Kopplung
- [Architektur](../ARCHITECTURE.md) — Core-Design, Speicherstruktur, Tests (Englisch)
- [WebSocket- / RPC-API](../API.md) — UI-Protokollvertrag (Englisch)
- [Desktop-Build und Pakete](../desktop.md) · [CPUI](../../apps/windows-cpui/README.md)
- [Sicherheitsrichtlinie](../../SECURITY.md) — Datengrenzen, Maskierung, Schwachstellen melden (Englisch)
- [Hinweise zu Antigravity](../agents/antigravity.md) & [Abnahme-Checkliste](../ACCEPTANCE.md) (Englisch)

## Danksagung

- [CPUI](https://github.com/DEEIX-AI/cpui) — Rust-Bibliothek für die Darstellung der nativen Windows-Oberfläche. [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — UI/UX-Referenz; unter der MIT-Lizenz übernommene Präsentationskomponenten sind in [THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md) aufgeführt.
- [Agent Client Protocol](https://agentclientprotocol.com) — einheitliches stdio-Client-Protokoll für Coding-Agenten.
- [LINUX DO](https://linux.do/)

## Lizenz

[MIT](../../LICENSE)
