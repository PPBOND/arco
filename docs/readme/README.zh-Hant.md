<p align="center">
  <img src="../../apps/desktop/icon.svg" width="80" height="80" alt="Arco 圖示">
</p>

<h1 align="center">Arco</h1>

<p align="center">
  用一個輕量、乾淨的視窗，操作你電腦上已經裝好的程式設計代理。
</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><strong>下載安裝</strong></a> ·
  <a href="../remote.md">遠端存取</a> ·
  <a href="../ARCHITECTURE.md">架構說明</a> ·
  <a href="../../CONTRIBUTING.md">參與貢獻</a>
</p>

<p align="center">
  <a href="README.en.md">English</a> ·
  <a href="../../README.md">简体中文</a> ·
  <strong>繁體中文</strong> ·
  <a href="README.ja.md">日本語</a> ·
  <a href="README.ko.md">한국어</a> ·
  <a href="README.es.md">Español</a> ·
  <a href="README.de.md">Deutsch</a> ·
  <a href="README.fr.md">Français</a>
</p>

<p align="center">
  <img src="../images/zh-Hant/hero.webp" width="100%" alt="T3 Chat 深色主題下的 Arco，顯示 Codex 對話與工具日誌">
</p>

**Arco**（義大利文「弧」，取自電弧）是一款輕量原生介面，預設支援 **22 個內建程式設計代理**——涵蓋 **Claude Code**、**Codex**、**Cursor**、**Antigravity**、**Gemini CLI**、**DeepSeek Harness**、**Grok**、**GitHub Copilot**、**OpenCode**、**Cline**、**CodeBuddy / WorkBuddy**、**Kiro**、**Devin**、**Pi** 等工具，以及任何支援 [Agent Client Protocol](https://agentclientprotocol.com)（ACP）的代理，介面參照 [T3 Code](https://github.com/pingdotgg/t3code) 設計。

## 為什麼叫 Arco

- **透明直達。** 你的輸入一字不改送往官方原生程式——不注入系統提示詞、不加包裝，也不安插額外工具或 MCP。`CLAUDE.md`、`config.toml`、hooks、skills、自訂閘道與訂閱額度皆與終端機相同，且可隨時開啟原始日誌面板核對每一筆通訊。
- **Windows 原生介面。** 桌面視窗由 CPUI 直接繪製。透過手機或其他電腦遠端連線時，Rust 核心會向已配對的瀏覽器提供網頁介面。
- **零痕跡，退出即淨。** 自身資料只存放在 `~/.arco`（可用 `ARCO_HOME` 更改），其他工具的資料庫一律唯讀開啟，絕不往專案資料夾寫入隱藏設定；結束時自動清理所有子程序樹，刪除程式與 `~/.arco` 即完全移除。
- **跨代理共用單一側邊欄。** 統一瀏覽 Arco、各家桌面版與 CLI 的本機紀錄，支援中英文全文檢索，並能直接展開由代理啟動的關聯子工作階段（如 Claude Code 執行的 `codex exec`）。
- **手機與瀏覽器私密遠控。** 透過 Tailscale Serve、自建 HTTPS 反向代理或區域網路配對裝置，外出也能即時核准權限或中途插話。

## 介面一覽

**10 款內建與自訂主題**

![外觀設定頁面展示全部 10 款內建主題](../images/zh-Hant/themes.webp)

<details>
<summary>展開更多截圖：原始通訊日誌、權限核准、關聯子工作階段與手機版</summary>

#### 原始通訊日誌與啟動命令列

![Codex 對話旁展開的原始通訊日誌面板](../images/zh-Hant/raw-log.webp)

#### 權限核准卡片與暖白紙感主題

![Devin 權限請求與暖白紙感淺色主題](../images/zh-Hant/permission.webp)

#### Claude Code 發起的關聯子工作階段

![Claude Code 對話右側展開的 Codex 子工作階段](../images/zh-Hant/linked-child.webp)

#### 手機與瀏覽器遠端核准

<p align="center">
  <img src="../images/zh-Hant/phone.webp" width="300" alt="手機版面中的互動式選項卡片">
</p>

</details>

## 支援的代理

Arco 直接透過各家官方協定啟動代理，完整保留你既有的設定、登入狀態與工具能力：

| 代理 | 協定 | 完整保留的本機設定 |
|---|---|---|
| **Claude Code** | `claude -p`（雙向 `stream-json`） | `CLAUDE.md`、hooks、skills、外掛、MCP、登入態 |
| **Codex** | `codex app-server` | `~/.codex/config.toml`、ChatGPT / API 登入、自訂供應商、MCP |
| **20 個內建 ACP 代理**<br>Cursor、Antigravity、Gemini CLI、GitHub Copilot、DeepSeek Harness、Grok、OpenCode、Cline、CodeBuddy / WorkBuddy、Qwen Code、Kimi Code、Kiro、Devin、Pi、Goose、Factory Droid、Amp、Auggie、Mistral Vibe、Kilo | 官方 ACP（`acp` / `--acp` / `--profile acp`）與社群 ACP 轉接器（`amp-acp`、`pi-acp`） | 各代理自身的工具、設定與驗證狀態 |
| **自訂 ACP** | 任意 stdio ACP 命令 | 可於**設定 → 代理**新增 |

## 安裝

請從 [GitHub 發布頁](https://github.com/PPBOND/arco/releases/latest) 下載 Windows x64 版本。執行 `*-setup.exe` 為目前使用者安裝，或直接執行 `*-windows-x64.exe`。可用 `SHA256SUMS.txt` 核對檔案。程式尚無 Windows Authenticode 簽章。

### 無視窗模式（Headless）

不開啟桌面視窗，直接透過瀏覽器使用同一個核心：

```sh
arco serve --open
```

常用工具：`arco agents`、`arco threads`、`arco show <thread-id>` 與 `arco probe`。開始前請確保本機已安裝並登入至少一個受支援的代理。

## 從原始碼建置

需要穩定版 Rust（見 [rust-toolchain.toml](../../rust-toolchain.toml)）、Node.js 24 與 pnpm 10（Linux 系統套件需求見 [docs/desktop.md](../desktop.md)）。

```sh
# 1. 建置 Web 介面（編譯時會自動嵌入 Rust 核心）
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build

# 2. 打包桌面安裝程式（或僅建置下方的無視窗 CLI）
cd apps/desktop
pnpm dlx @tauri-apps/cli build

# 僅建置無視窗 CLI
cargo build --release -p arco-cli --features claude,codex,acp,antigravity-store
./target/release/arco serve --open
```

提交 PR 前請確認下列檢查全部通過：

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## 文件

- [遠端存取指南](../remote.md) — Tailscale Serve、HTTPS 反向代理、區域網路與配對權限邊界
- [架構文件](../ARCHITECTURE.md) — 核心設計、資料儲存結構與可驗證測試（英文）
- [WebSocket / RPC 協定](../API.md) — 前後端通訊契約（英文）
- [桌面殼層文件](../desktop.md) — Tauri 2 建置、各平台打包與圖示產生（英文）
- [安全性政策](../../SECURITY.md) — 資料邊界、遮罩規則與漏洞回報（英文）
- [Antigravity 說明](../agents/antigravity.md) & [驗收清單](../ACCEPTANCE.md)（英文）

## 致謝

- [CPUI](https://github.com/DEEIX-AI/cpui) — Windows 原生桌面使用的 Rust 介面框架。 [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — 介面與互動設計基準；依其 MIT 授權移植之展示層元件清單列於 [THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md)。
- [Agent Client Protocol](https://agentclientprotocol.com) — 讓單一客戶端能一致連接各類程式設計代理。
- [LINUX DO](https://linux.do/)

## 授權條款

[MIT](../../LICENSE)
