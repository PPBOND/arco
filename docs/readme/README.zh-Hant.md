<p align="center">
  <img src="../images/arco/arco.svg" width="100%" alt="Arco · Native Windows · Rust">
</p>

<h1 align="center">純 Rust · 極速 · 純淨</h1>

<p align="center">Windows 原生 AI 程式設計工作台，直接使用你已登入的 Codex、Claude Code 和 ACP 工具。</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><img src="../images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&#8288;&nbsp;<strong>下載&nbsp;x64</strong></a>&ensp;
  <a href="#快速上手"><img src="../images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&#8288;&nbsp;上手指南</a>&ensp;
  <a href="../../README.md#性能实测"><img src="../images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;效能實測</a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> &nbsp; <a href="README.en.md">English</a> &nbsp; <strong>繁體中文</strong> &nbsp; <a href="README.ja.md">日本語</a> &nbsp; <a href="README.ko.md">한국어</a> &nbsp; <a href="README.es.md">Español</a> &nbsp; <a href="README.de.md">Deutsch</a> &nbsp; <a href="README.fr.md">Français</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/atlas-dark.png">
  <img src="../images/arco/atlas-light.png" width="100%" alt="Arco 原生桌面中的專案、Codex 對話、Rust 程式碼和模型選單">
</picture>

**原生桌面**　Windows 介面和對話核心都以 Rust 編寫，在同一個處理程序內執行。CPUI 直接繪製主介面。按側欄的地球圖示或 `Ctrl+Shift+L` 開啟瀏覽器，首次瀏覽網頁時才啟動系統 WebView2。首次點擊對話中的網頁連結時，可選擇系統預設或內建瀏覽器，並依網站記住選擇。右鍵可臨時切換或忘記選擇。

**長對話依然流暢**　先載入最近的訊息，往上捲動才讀取更早的紀錄。 [效能實測](../../README.md#性能实测)

**原樣傳送**　沿用工具的登入、設定和專案規則。Arco 不注入隱藏提示詞，也不擅自加入工具或 MCP 伺服器。跨工具分享的內容由你預覽、編輯和確認。

## 快速上手

先在終端機登入 Codex、Claude Code 或支援的 ACP 工具。在 Arco 加入專案，開啟既有對話，或按 <kbd>Ctrl</kbd> + <kbd>K</kbd> 搜尋訊息。

### 切換模型

使用 1.1.0 開發版時，點選輸入框下方的模型名稱，或輸入 `@` 搜尋模型。核對工具和帳號後送出，後續訊息會沿用這個模型。執行中可預約切換，待當前工作與核准程序結束後生效。

跨工具時可以先預覽、編輯要分享的歷史摘要，這次的訊息會分開傳送。跨帳號傳輸需要明確授權。切回時優先恢復原生工作階段。若無法確認是否送達，請先核對原始紀錄再決定是否重送。

在「用量」查看工具回報值、估算值及預留量。預算可暫停受管理對話的後續傳送，無法硬性限制執行中的請求。公開版功能請以發行頁為準。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/diff-dark.png">
  <img src="../images/arco/diff-light.png" width="100%" alt="並排核對回答與 Git 差異">
</picture>

## 安裝

請從 [GitHub 發布頁](https://github.com/PPBOND/arco/releases/latest) 下載 Windows x64 版本。執行 `*-setup.exe` 為目前使用者安裝，或直接執行 `*-windows-x64.exe`。可用 `SHA256SUMS.txt` 核對檔案。程式尚無 Windows Authenticode 簽章。

## 支援的智慧體

Arco 直接透過各家官方協定啟動智慧體，完整保留你既有的設定、登入狀態與工具能力：

| 智慧體 | 協定 | 完整保留的本機設定 |
|---|---|---|
| **Claude Code** | `claude -p`（雙向 `stream-json`） | `CLAUDE.md`、hooks、skills、外掛、MCP、登入態 |
| **Codex** | `codex app-server` | `config.toml`、ChatGPT / API 登入、自訂供應商、MCP |
| **Pi** | `pi --mode rpc` | 用位址和金鑰接入自己的模型閘道、各模型供應商的登入、擴充功能與斜線命令 |
| **19 個內建 ACP 智慧體** | 官方 ACP（`acp` / `--acp` / `--profile acp`）與社群 ACP 轉接器（`amp-acp`） | 各智慧體自身的工具、設定與驗證狀態 |
| **自訂 ACP** | 任意 stdio ACP 命令 | 可於**設定 → Harness**新增 |

<details>
<summary><strong>19 個內建 ACP 智慧體</strong></summary>

Cursor · Antigravity · Gemini CLI · GitHub Copilot · DeepSeek Harness<br>
Grok · OpenCode · Cline · CodeBuddy / WorkBuddy · Qwen Code<br>
Kimi Code · Kiro · Devin · Goose<br>
Factory Droid · Amp · Auggie · Mistral Vibe · Kilo

</details>

- **Windows 原生介面。** 桌面視窗由 CPUI 直接繪製。透過手機或其他電腦遠端連線時，Rust 核心會向已配對的瀏覽器提供網頁介面。
- **跨智慧體共用單一側邊欄。** 統一瀏覽 Arco、各家桌面版與 CLI 的本機紀錄，支援中英文全文檢索，並能直接展開由智慧體啟動的關聯子工作階段（如 Claude Code 執行的 `codex exec`）。
- **手機與瀏覽器私密遠控。** 透過 Tailscale Serve、自建 HTTPS 反向代理或區域網路配對裝置，外出也能即時核准權限或中途插話。

<details>
<summary><strong>瀏覽器介面</strong></summary>

**10 款內建與自訂主題**

![外觀設定頁面展示全部 10 款內建主題](../images/zh-Hant/themes.webp)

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

### 無視窗模式（Headless）

不開啟桌面視窗，直接透過瀏覽器使用同一個核心：

```sh
arco serve --open
```

常用工具：`arco agents`、`arco threads`、`arco show <thread-id>` 與 `arco probe`。開始前請確保本機已安裝並登入至少一個受支援的智慧體。

## 從原始碼建置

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
<summary>CI · 從原始碼建置</summary>

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

</details>

## 文件

- [遠端存取指南](../remote.md) — Tailscale Serve、HTTPS 反向代理、區域網路與配對權限邊界
- [架構文件](../ARCHITECTURE.md) — 核心設計、資料儲存結構與可驗證測試（英文）
- [WebSocket / RPC 協定](../API.md) — 前後端通訊契約（英文）
- [桌面建置與封裝](../desktop.md) · [CPUI](../../apps/windows-cpui/README.md)
- [安全性政策](../../SECURITY.md) — 資料邊界、遮罩規則與漏洞回報（英文）
- [Antigravity 說明](../agents/antigravity.md) & [驗收清單](../ACCEPTANCE.md)（英文）

## 致謝

- [CPUI](https://github.com/DEEIX-AI/cpui) — Windows 原生桌面使用的 Rust 介面框架。 [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — 介面與互動設計基準；依其 MIT 授權移植之展示層元件清單列於 [THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md)。
- [Agent Client Protocol](https://agentclientprotocol.com) — 讓單一客戶端能一致連接各類程式設計智慧體。
- [LINUX DO](https://linux.do/)

## 授權條款

[MIT](../../LICENSE)
