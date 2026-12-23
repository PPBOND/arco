<p align="center">
  <img src="../images/arco/arco.svg" width="100%" alt="Arco · Native Windows · Rust">
</p>

<h1 align="center">純 Rust・高速・シンプル</h1>

<p align="center">Codex、Claude Code、ACP ツールをいつものアカウントで使える Windows ネイティブの開発環境です。</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><img src="../images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&#8288;&nbsp;<strong>x64&nbsp;版を入手</strong></a>&ensp;
  <a href="#使い始める"><img src="../images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&#8288;&nbsp;使い始める</a>&ensp;
  <a href="../../README.md#性能实测"><img src="../images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;測定結果</a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> &nbsp; <a href="README.en.md">English</a> &nbsp; <a href="README.zh-Hant.md">繁體中文</a> &nbsp; <strong>日本語</strong> &nbsp; <a href="README.ko.md">한국어</a> &nbsp; <a href="README.es.md">Español</a> &nbsp; <a href="README.de.md">Deutsch</a> &nbsp; <a href="README.fr.md">Français</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/atlas-dark.png">
  <img src="../images/arco/atlas-light.png" width="100%" alt="Arco のプロジェクト一覧、Codex の回答、Rust コードとモデル選択メニュー">
</picture>

**Rust で動くデスクトップ**　Windows の UI とセッション管理は同じプロセスで動作します。CPUI がメイン画面を描画します。サイドバーの地球アイコンまたは `Ctrl+Shift+L` でブラウザーを開けます。WebView2 は最初のページを開くときに起動します。初回はサイトごとに既定または内蔵ブラウザーを選び、記憶できます。右クリックで一時的に切り替えるか設定を削除できます。

**軽快なスクロール**　最新のメッセージを先に表示し、過去の履歴は必要に応じて読み込みます。 [測定結果](../../README.md#性能实测)

**入力をそのまま送信**　エージェントの設定を引き継ぎ、隠れた指示やツール、MCP サーバーを追加しません。別のツールに渡す内容は事前に編集、確認できます。

## 使い始める

まずターミナルで Codex、Claude Code または対応する ACP ツールにログインします。Arco にリポジトリを追加し、既存の会話を開きます。<kbd>Ctrl</kbd> + <kbd>K</kbd> で本文を検索できます。

### モデルの切り替え

開発版 1.1.0 では入力欄の下にあるモデル名をクリックするか、`@` を入力してモデルを検索できます。ツールとアカウントを確認して送信すると、次の質問にも同じモデルが答えます。実行中の切り替えは処理と承認が終わるまで待機します。

別のツールに渡す履歴は送信前に確認・編集できます。今回の入力とは別に扱われ、アカウント間の共有には明示的な許可が必要です。元のツールに戻ると、可能な場合は元のセッションを再開します。送達が不明な場合は再送前に履歴を確認してください。

使用量パネルでは報告値、推定値、予約分を確認できます。予算に応じて管理対象の会話の次回送信を停止できますが、実行中の消費量には上限を設定できません。公開版の機能はリリースページでご確認ください。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/diff-dark.png">
  <img src="../images/arco/diff-light.png" width="100%" alt="回答と Git の差分を並べて確認">
</picture>

## インストール

[リリースページ](https://github.com/PPBOND/arco/releases/latest)から Windows x64 版をダウンロードします。`*-setup.exe` で現在のユーザー向けにインストールするか、`*-windows-x64.exe` を直接実行します。`SHA256SUMS.txt` でファイルを確認できます。Windows Authenticode 署名はありません。

## 対応エージェント

Arco は各エージェントの公式プロトコルを既存の設定・認証のまま直接起動します：

| エージェント | プロトコル | 維持されるローカル設定 |
|---|---|---|
| **Claude Code** | `claude -p`（双方向 `stream-json`） | `CLAUDE.md`、hooks、skills、プラグイン、MCP、サインイン |
| **Codex** | `codex app-server` | `config.toml`、ChatGPT / API ログイン、独自プロバイダー、MCP |
| **Pi** | `pi --mode rpc` | アドレスとキーで接続する自分のモデルゲートウェイ、モデル提供元へのサインイン、拡張機能、スラッシュコマンド |
| **19 の組み込み ACP エージェント** | 公式 ACP（`acp` / `--acp` / `--profile acp`）およびコミュニティ ACP アダプター（`amp-acp`） | 各エージェントのネイティブツール・設定・認証 |
| **カスタム ACP** | 任意の stdio ACP コマンド | **設定 → Harness**から追加 |

<details>
<summary><strong>19 の組み込み ACP エージェント</strong></summary>

Cursor · Antigravity · Gemini CLI · GitHub Copilot · DeepSeek Harness<br>
Grok · OpenCode · Cline · CodeBuddy / WorkBuddy · Qwen Code<br>
Kimi Code · Kiro · Devin · Goose<br>
Factory Droid · Amp · Auggie · Mistral Vibe · Kilo

</details>

- **Windows ネイティブ画面。** デスクトップ画面は CPUI が直接描画します。ペアリングしたブラウザーには Rust コアが Web 画面を提供します。
- **ツール横断の単一サイドバー。** Arco や各社公式アプリ・CLI のローカル履歴をまとめて表示し、英語・CJK の全文検索や、Claude Code が起動した `codex exec` のような子セッションへのジャンプも行えます。
- **プライベートなリモート操作。** Tailscale Serve、自前の HTTPS リバースプロキシ、またはローカルネットワーク経由でスマートフォンやブラウザーをペアリング可能。移動中でも承認や割り込み送信ができます。

<details>
<summary><strong>ブラウザー画面</strong></summary>

**10 種類の組み込み・カスタムテーマ**

![全 10 種類の組み込みテーマを表示した外観設定画面](../images/ja/themes.webp)

#### 生プロトコルログと起動コマンド

![Codex スレッド横に開いた生ログパネル](../images/ja/raw-log.webp)

#### 承認カードとウォームペーパーテーマ

![ウォームペーパーテーマ上の Devin 権限リクエスト](../images/ja/permission.webp)

#### リンクされた子セッション

![Claude Code スレッド内で展開した Codex 子セッション](../images/ja/linked-child.webp)

#### モバイルからのリモート承認

<p align="center">
  <img src="../images/ja/phone.webp" width="300" alt="モバイルレイアウトの対話式質問カード">
</p>

</details>

### ヘッドレスモード

ウィンドウを開かず同じコアを起動し、ブラウザーから利用します：

```sh
arco serve --open
```

主なサブコマンド：`arco agents`、`arco threads`、`arco show <thread-id>`、`arco probe`。利用前に少なくとも 1 つの対応エージェントをインストールしてサインインしておいてください。

## ソースからのビルド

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
<summary>CI · ソースからのビルド</summary>

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

</details>

## ドキュメント

- [リモートアクセス](../remote.md) — Tailscale Serve、HTTPS リバースプロキシ、ローカルネットワーク、ペアリング権限制御
- [アーキテクチャ](../ARCHITECTURE.md) — コア構造、ストレージ設計、テスト構成（英語）
- [WebSocket / RPC API](../API.md) — UI 通信仕様（英語）
- [デスクトップのビルドとパッケージ化](../desktop.md) · [CPUI](../../apps/windows-cpui/README.md)
- [セキュリティポリシー](../../SECURITY.md) — データ境界、マスキング規則、脆弱性報告（英語）
- [Antigravity ノート](../agents/antigravity.md) & [受け入れテスト項目](../ACCEPTANCE.md)（英語）

## 謝辞

- [CPUI](https://github.com/DEEIX-AI/cpui) — Windows のネイティブ画面を描画する Rust 製 UI フレームワーク。 [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — UI/UX の基準であり、MIT ライセンスで移植したプレゼンテーションコンポーネントは [THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md) に記載しています。
- [Agent Client Protocol](https://agentclientprotocol.com) — エージェント間を共通プロトコルで接続する仕組みを提供しています。
- [LINUX DO](https://linux.do/)

## ライセンス

[MIT](../../LICENSE)
