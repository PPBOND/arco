<p align="center">
  <img src="../images/arco/arco.svg" width="100%" alt="Arco · Native Windows · Rust">
</p>

<h1 align="center">순수 Rust · 빠르고 깔끔하게</h1>

<p align="center">기존 계정으로 Codex, Claude Code, ACP 도구를 사용하는 Windows 네이티브 개발 환경입니다.</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><img src="../images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;<strong>다운로드</strong></a>&ensp;
  <a href="#시작하기"><img src="../images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;시작</a>&ensp;
  <a href="../../README.md#性能实测"><img src="../images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;성능 측정</a>
</p>

<p align="center">
  <a href="../../README.md">简体中文</a> &nbsp; <a href="README.en.md">English</a> &nbsp; <a href="README.zh-Hant.md">繁體中文</a> &nbsp; <a href="README.ja.md">日本語</a> &nbsp; <strong>한국어</strong> &nbsp; <a href="README.es.md">Español</a> &nbsp; <a href="README.de.md">Deutsch</a> &nbsp; <a href="README.fr.md">Français</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/atlas-dark.png">
  <img src="../images/arco/atlas-light.png" width="100%" alt="Arco의 프로젝트 목록, Codex 대화, Rust 코드와 모델 선택 메뉴">
</picture>

**네이티브 데스크톱**　Windows UI와 세션 코어 모두 Rust로 작성되어 같은 프로세스에서 작동합니다. CPUI가 기본 창을 그립니다. 사이드바의 지구본 아이콘을 누르거나 `Ctrl+Shift+L`로 브라우저를 여세요. 처음 웹 페이지를 열 때 WebView2가 시작됩니다. 사이트를 처음 열 때 기본 브라우저와 내장 브라우저 중 선택하고 저장할 수 있습니다. 우클릭으로 이번에만 변경하거나 선택을 지울 수 있습니다.

**부드러운 스크롤**　최근 메시지를 먼저 표시하고 이전 기록은 필요할 때 불러옵니다. [성능 측정](../../README.md#性能实测)

**입력한 메시지 그대로**　도구의 기존 설정을 유지하며 숨겨진 지시문이나 도구, MCP 서버를 추가하지 않습니다. 다른 도구와 공유할 내용은 직접 편집하고 승인합니다.

## 시작하기

터미널에서 Codex, Claude Code 또는 지원되는 ACP 도구에 로그인하세요. Arco에 저장소를 추가하고 기존 대화를 엽니다. <kbd>Ctrl</kbd> + <kbd>K</kbd>로 메시지를 검색할 수 있습니다.

### 모델 전환

1.1.0 개발 버전에서는 입력란 아래의 모델 이름을 클릭하거나 `@`를 입력해 모델을 찾습니다. 도구와 계정을 확인한 뒤 보내면 다음 질문도 선택한 모델이 받습니다. 작업 중에 전환을 예약하면 현재 작업과 승인이 끝날 때까지 기다립니다.

도구를 바꿀 때 공유할 기록을 미리 보고 편집할 수 있습니다. 현재 메시지와는 별도로 전송하며 계정 간 공유에는 명시적 승인이 필요합니다. 이전 도구로 돌아가면 가능한 경우 원래 세션을 복원합니다. 전송 여부가 불확실하면 다시 보내기 전에 기록을 확인하세요.

사용량 화면에서 보고된 수치, 추정치, 예약량을 확인하세요. 예산으로 관리 대상 대화의 다음 전송을 일시 중지할 수 있습니다. 이미 진행 중인 요청은 제한할 수 없습니다. 공개 버전의 기능은 릴리스 페이지에서 확인하세요.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/arco/diff-dark.png">
  <img src="../images/arco/diff-light.png" width="100%" alt="답변과 Git 변경 사항 나란히 보기">
</picture>

## 설치

[릴리스 페이지](https://github.com/PPBOND/arco/releases/latest)에서 Windows x64 버전을 내려받으세요. `*-setup.exe`로 현재 사용자 계정에 설치하거나 `*-windows-x64.exe`를 바로 실행하세요. `SHA256SUMS.txt`로 파일을 확인할 수 있습니다. Windows Authenticode 서명은 없습니다.

## 지원 에이전트

Arco는 각 에이전트의 공식 CLI 인터페이스를 기존 설정과 로그인 상태 그대로 직접 실행합니다:

| 에이전트 | 프로토콜 | 유지되는 로컬 설정 |
|---|---|---|
| **Claude Code** | `claude -p` (양방향 `stream-json`) | `CLAUDE.md`, hooks, skills, 플러그인, MCP, 로그인 상태 |
| **Codex** | `codex app-server` | `config.toml`, ChatGPT / API 로그인, 사용자 지정 공급자, MCP |
| **Pi** | `pi --mode rpc` | 주소와 키로 연결하는 자체 모델 게이트웨이, 모델 공급자 로그인, 확장, 슬래시 명령 |
| **19개 기본 내장 ACP 에이전트** | 공식 ACP (`acp` / `--acp` / `--profile acp`) 및 커뮤니티 ACP 어댑터 (`amp-acp`) | 각 에이전트 고유의 도구·설정·인증 |
| **사용자 지정 ACP** | 모든 stdio ACP 명령 | **설정 → Harness**에서 추가 |

<details>
<summary><strong>19개 기본 내장 ACP 에이전트</strong></summary>

Cursor · Antigravity · Gemini CLI · GitHub Copilot · DeepSeek Harness<br>
Grok · OpenCode · Cline · CodeBuddy / WorkBuddy · Qwen Code<br>
Kimi Code · Kiro · Devin · Goose<br>
Factory Droid · Amp · Auggie · Mistral Vibe · Kilo

</details>

- **Windows 네이티브 화면.** CPUI가 데스크톱 창을 직접 그립니다. Rust 코어는 페어링된 브라우저에 웹 화면을 제공합니다.
- **도구를 아우르는 하나의 사이드바.** Arco, 공식 데스크톱 앱, CLI의 로컬 기록을 한곳에서 탐색하고 영어·한중일 전체 검색과 에이전트 간 하위 세션(예: Claude Code가 실행한 `codex exec`) 이동을 지원합니다.
- **비공개 원격 액세스.** Tailscale Serve, 직접 구성한 HTTPS 리버스 프록시 또는 로컬 네트워크로 스마트폰이나 브라우저를 페어링해 이동 중에도 승인 요청을 처리하고 실행 중인 턴에 개입할 수 있습니다.

<details>
<summary><strong>브라우저 화면</strong></summary>

**10가지 기본 및 사용자 지정 테마**

![10가지 기본 테마 전체를 보여 주는 화면 스타일 설정](../images/ko/themes.webp)

#### 원본 통신 로그 및 실행 명령

![Codex 스레드 옆에 열린 원본 로그 패널](../images/ko/raw-log.webp)

#### 승인 카드 및 웜 페이퍼 테마

![웜 페이퍼 라이트 테마의 Devin 권한 요청 카드](../images/ko/permission.webp)

#### 연결된 하위 세션

![Claude Code 스레드에서 확인하는 Codex 하위 세션](../images/ko/linked-child.webp)

#### 모바일 원격 승인

<p align="center">
  <img src="../images/ko/phone.webp" width="300" alt="모바일 레이아웃의 대화형 질문 선택지">
</p>

</details>

### 헤드리스 서버

데스크톱 창 없이 동일한 코어를 실행하고 브라우저에서 UI를 엽니다:

```sh
arco serve --open
```

주요 명령: `arco agents`, `arco threads`, `arco show <thread-id>`, `arco probe`. 실행 전 컴퓨터에 지원하는 에이전트가 하나 이상 설치되고 로그인되어 있어야 합니다.

## 소스에서 빌드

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
<summary>CI · 소스에서 빌드</summary>

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

</details>

## 문서

- [원격 액세스](../remote.md) — Tailscale Serve, 사용자 지정 HTTPS 리버스 프록시, 로컬 네트워크, 기기 페어링 경계
- [아키텍처](../ARCHITECTURE.md) — 코어 구조, 저장소 구성, 클린니스 검증 테스트(영문)
- [WebSocket / RPC API](../API.md) — UI 유선 계약(영문)
- [데스크톱 빌드 및 패키징](../desktop.md) · [CPUI](../../apps/windows-cpui/README.md)
- [보안 정책](../../SECURITY.md) — 데이터 경계, 마스킹 규칙, 취약점 제보(영문)
- [Antigravity 참고](../agents/antigravity.md) 및 [인수 체크리스트](../ACCEPTANCE.md)(영문)

## 감사의 말

- [CPUI](https://github.com/DEEIX-AI/cpui) — Windows 네이티브 화면을 그리는 Rust UI 프레임워크입니다. [Chenyme](https://github.com/chenyme) · [DEEIX AI](https://deeix.com) · [NOTICE](../../third_party/cpui/NOTICE)
- [T3 Code](https://github.com/pingdotgg/t3code) — UI/UX 기준 모델이며 MIT 라이선스로 이식한 프레젠테이션 컴포넌트 목록은 [THIRD_PARTY_NOTICES.md](../../apps/web/THIRD_PARTY_NOTICES.md)에 있습니다.
- [Agent Client Protocol](https://agentclientprotocol.com) — 하나의 클라이언트가 여러 코딩 에이전트와 통신하는 표준 프로토콜을 제공합니다.
- [LINUX DO](https://linux.do/)

## 라이선스

[MIT](../../LICENSE)
