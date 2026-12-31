<p align="center">
  <img src="docs/images/arco/arco.svg" width="100%" alt="Arco · Rust 原生 AI 编程工作台">
</p>

<h1 align="center">Rust 原生 AI 编程工作台</h1>

<p align="center">
  在一个原生桌面工作台里统一使用 <strong>Codex</strong>、<strong>Claude Code</strong> 与 <strong>ACP</strong> 工具。<br>
  用可视化<strong>工作流</strong>编排多模型并行开发与人工验收，在会话旁随时 <code>/btw</code> <strong>侧聊</strong>、审阅<strong>本轮改动</strong>、逐行批注并管理 Git 工作树。
</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/download/v1.1.24/Arco-1.1.24-windows-x64-setup.exe"><img src="docs/images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;<strong>下载安装版</strong></a> &emsp;·&emsp; <a href="https://github.com/PPBOND/arco/releases/download/v1.1.24/Arco-1.1.24-windows-x64-portable.zip">免安装版</a> &emsp;·&emsp; <a href="https://github.com/PPBOND/arco/releases/tag/v1.1.24">v1.1.24 更新说明</a>
  &emsp;·&emsp;
  <a href="#工作流编排">工作流</a>
  &emsp;·&emsp;
  <a href="#快速上手"><img src="docs/images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;上手指南</a>
  &emsp;·&emsp;
  <a href="#性能实测"><img src="docs/images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;性能实测</a>
</p>

<p align="center">
  <sub>Windows x64 · v1.1.24　<a href="https://github.com/PPBOND/arco/releases/download/v1.1.24/SHA256SUMS.txt">SHA-256 校验清单</a></sub>
</p>

<p align="center">
  <sub>
    <strong>简体中文</strong> &nbsp;·&nbsp;
    <a href="docs/readme/README.en.md">English</a> &nbsp;·&nbsp;
    <a href="docs/readme/README.zh-Hant.md">繁體中文</a> &nbsp;·&nbsp;
    <a href="docs/readme/README.ja.md">日本語</a> &nbsp;·&nbsp;
    <a href="docs/readme/README.ko.md">한국어</a> &nbsp;·&nbsp;
    <a href="docs/readme/README.es.md">Español</a> &nbsp;·&nbsp;
    <a href="docs/readme/README.de.md">Deutsch</a> &nbsp;·&nbsp;
    <a href="docs/readme/README.fr.md">Français</a>
  </sub>
</p>

<br>

<img src="docs/images/arco/workflow-parallel.png" width="100%" alt="Arco 可视化工作流画布与主工作台：左侧固定工作流入口并列出多个项目和智能体会话，中间展示架构设计、并行实现、交叉评审（带回退连线）与最终人工确认画布，右侧展开所选步骤的模型、提示词和流向设置">

<p align="center">
  <sub>在原生 CPUI 工作台中编排多模型研发流：左侧管理工作流与多项目会话，画布配置并行分支与交叉评审，右侧细调每个步骤的模型和提示词。</sub>
</p>

<br>

<table width="100%">
  <tr>
    <td width="50%" valign="top">
      <h3>可视化工作流编排</h3>
      <p>侧栏常驻入口与 <strong>＋</strong> 快捷新建，支持串行、并行分支、独立 Git 工作树隔离、按点名退回和人工验收。<a href="#工作流编排">查看工作流</a></p>
    </td>
    <td width="50%" valign="top">
      <h3>多智能体会话、侧聊与跨模型切换</h3>
      <p>长对话按需分页与 <kbd>Ctrl</kbd> + <kbd>K</kbd> 全文检索；用 <code>/btw</code> 边跑任务边侧聊，用 <code>@</code> 把活派给其他智能体。<a href="#会话与侧聊">查看协作方式</a></p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>本轮改动与统一逐行批注</h3>
      <p>每轮回答汇总改动目录树，支持差异行批注、Markdown 划段批注与网页批注，本地可一键撤销或创建 PR。<a href="#审阅改动与逐行批注">查看审阅流程</a></p>
    </td>
    <td width="50%" valign="top">
      <h3>原生 Git 历史、Blame 与多工作树</h3>
      <p>基于 <code>gitoxide</code> 的只读工作区差异、多泳道提交图、文件历史与逐行追溯，可随时新建独立工作树对比实现。<a href="#git-工作区与多工作树">查看 Git 能力</a></p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>MCP 托管、多账户、语音与内置工具</h3>
      <p>内置 MCP 市场与按智能体隔离托管、Claude Code、Codex 与 Antigravity 多账号、Harness 安装与更新、离线本地语音，Windows 另含 WebView2 浏览器与 SSH 远程目录。<a href="#工具生态与效率工具">查看效率工具</a></p>
    </td>
    <td width="50%" valign="top">
      <h3>手机与另一台电脑远程跟进</h3>
      <p>远程访问默认关闭。支持自建加密中继（协议 v3）、Tailscale Serve、HTTPS 反向代理与局域网，随时查看进度和处理审批。<a href="#在手机上继续">了解配对方式</a></p>
    </td>
  </tr>
</table>

<details>
<summary><strong>平台支持与能力边界一览</strong></summary>

| 平台 | 运行方式 | 能力说明 |
| :--- | :--- | :--- |
| **Windows x64** | Rust 原生 **CPUI** 桌面（提供 GitHub Releases 安装版与免安装版） | 完整功能，另内置按需加载 **WebView2 浏览器**、**ConPTY SSH 终端**、**远程 Linux 项目目录**、**Codex CLI 版本管理**、系统托盘与开机静默启动。 |
| **macOS / Linux** | 共用同一套 Rust 原生 **CPUI** 桌面源码 | 通过仓库构建脚本打包为 DMG、DEB 或 AppImage（见[桌面构建指南](docs/desktop.md#build)）。核心会话、工作流、侧聊、代码审阅、Git 与远程访问与桌面端一致。 |
| **配对浏览器 / 移动端** | React Web 客户端（由运行中的 Rust 核心提供） | 通过自建中继、Tailscale、HTTPS 反向代理或局域网连接主机，支持查看会话、处理审批、发消息、发起侧聊和只读浏览授权项目内的文件与 Git 差异。 |

</details>

---

## 工作流编排

适合把定位、实现、评审、验证等可复用的多步任务固化成模板：模型在独立子会话中分头执行，关键环节暂停等你做决定。

### 从会话运行工作流

在桌面端新建或已有的会话里，点击输入框工具栏中的工作流图标（窄窗口在「＋」菜单中），或输入 `@工作流`、`@模板名`、`/` 搜索已保存的模板。选择模板会沿用当前目录，聊天记录不会自动加入工作流。选中后可以预览步骤、切换模板和确认项目路径。填写本次要求后，按 Enter 或点击「运行」，Shift+Enter 换行。切换回普通会话时，原来的草稿和附件仍在，工作流不会自动带入它们。

### 一句话启动团队

先在「工作流」中创建动态团队，为各角色选择代理、模型和职责并保存。以后在桌面聊天框的工作流菜单或浏览器聊天框的「协作方式」中选择快捷方式。菜单上方显示快捷方式使用的团队。要用另一支团队，先点团队名，再选协作方式。普通聊天照常发送。

| 想做的事 | 选择 | 执行过程 |
| --- | --- | --- |
| 对比不同看法 | 多模型会诊 | 全部专员独立分析，再汇总共识和分歧。可为不同专员指定不同模型。 |
| 检查已有改动 | 并行评审 | 全部专员并行检查代码和测试，合并评审意见。 |
| 按模块拆解复杂任务 | 自动分工 | 协调者可提议最多 6 项任务，同一角色可多次参与。你核对每项内容后点击「确认并派发」，每项在独立会话中运行。 |
| 已经知道怎么改 | 实现与评审 | 跳过协调和专员，直接由作者实现、验证者检查、评审者复核，最后由你验收。 |

保留「自动选人」时，协调者只从保存的专员中挑选成员。选「分析」只要求报告，文件访问以启动预览列出的权限为准。选「实现」才会进入开发流程。「使用当前草稿文字」只复制文字，不带附件和聊天历史。运行前可以改本次模型和补充说明，原模板不变。

实现时可选单次评审、直到通过、固定轮数或分项评审。固定 14 轮要求当前版本在同一评审会话中连续通过 14 次，**自动退回上限**单独计算。分项评审每行写一个重点，最多 12 项，每项都用独立会话，依次运行，共享退回上限。修改后从第一轮重新检查。单次评审发现问题时等你决定，不自动返工。运行页保留最近 100 条评审摘要，完整记录见评审会话。人工验收不会自动提交、推送或打包。

**如何确认改动真的通过了检查**

1. 在「实现」中展开「执行设置」，填写本次宿主验证命令，例如 `cargo test --locked`。网页端直接展开「宿主验证命令」或「验证命令与并行工作树」。勾选授权后，每次验证都会在宿主项目目录执行这条命令。命令以当前用户权限运行，请确认项目可信，参数里不要填密钥。
2. 选择「按变更类型评审」可根据本次工作区改动依次检查实现、界面、测试等类别。固定轮数、分项和按变更类型评审都要求有效裁决。命令失败可重验或退回修改。评审期间或验收前发现工作区快照变化，需要重新验证并从头评审。没有配置命令时，验收按钮会写明「仅凭报告验收」。
3. 自动分工后，专员仍在执行时可追加任务，整次最多 12 项。直接实现时也可以填 2–6 行任务，让同一作者分开在独立 Git 工作树中执行。每棵树从同一份已提交的 HEAD 开始，不含尚未提交的本地修改。请检查各目录、手动集成改动，再确认继续。Arco 保留工作树。

**跨项目复用**　打开团队编辑器的「共享团队 JSON」，检查职责里是否包含私密信息，再复制到项目自选位置，例如 `docs/team.json`。其他人可在新建团队里粘贴 JSON，点击「替换当前草稿」，检查后保存。共享内容包括角色、职责和退回上限。模型和权限使用本机设置，每次运行重新填写任务和命令。Arco 不自动读写仓库里的配置文件。

### 桌面端的团队协作和固定工作流

桌面侧栏和会话输入框分别提供 **「团队协作」** 与 **「固定工作流」** 入口。选择团队时可以直接指定分工方式，也可以在输入框键入 `/team` 查找保存的团队。运行前填写本次任务，核对成员、权限和模型，确认后才会派发。固定工作流仍使用原来的步骤画布。两类运行在侧栏共用「需要你处理 / 运行中 / 最近」列表。

在桌面团队编辑器里选择「自定义」，即可添加模型步骤和人工决策，连接并行分支，并为各步骤设置退回目标和次数。保存后，桌面端和配对浏览器都可以按这张图运行。切回「分析」或「实现」时，仍使用原有团队角色。

在角色「设置」里选择账号、模型和代理支持的推理强度。启动时可以在「本次设置」里临时调整模型或推理强度，模板保留原值。切换模型后会重新获取可选强度。协调者直接答复时，流程会跳过专员和汇总。阶段用时来自已结束的轮次，多个并行任务的累计用时可能超过实际经过的时间。

新建工作流会先打开**「选择第一步」**的四个选项——无论从空白步骤搭起，还是从内置模板开始，都只生成**可编辑草稿**，在你确认运行前不会向任何模型发送消息：

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/arco/workflow-create-dark.png">
  <img src="docs/images/arco/workflow-create-light.png" width="100%" alt="Arco 新建工作流的「选择第一步」界面，包含模型步骤、人工决策以及从模板开始的修复并验证和并行评审四个选项">
</picture>

<p align="center">
  <sub>点击侧栏「工作流」旁的 <strong>＋</strong> 即可从空白步骤或两种内置模板开始，所有节点和提示词均可自由编辑。</sub>
</p>

| 起步方式 | 流程结构与适用场景 |
| :--- | :--- |
| **模型步骤** | 填写「步骤提示词」，单独选择 Agent、模型与推理强度。运行时为该步骤创建带标签的独立子会话。 |
| **人工决策** | 填写「决策问题」。流程走到此处自动暂停，等你批准放行，或附带修改意见退回指定上游步骤。 |
| **修复并验证**（可编辑模板） | `定位问题` → `修复并测试` → `人工验收`。验收不通过时，把意见退回修复步骤继续迭代。 |
| **并行评审**（可编辑模板） | `代码评审` 与 `测试评审` 并行执行，汇总到 `人工验收`，支持只退回其中一路。模板里的只读要求写在步骤提示词中，实际文件权限仍由对应步骤的智能体配置决定。 |

### 画布编排、工作树隔离与运行控制

在画布中串联步骤或添加**并行分支**。点击节点直接编辑提示词、模型与流向。短提示词从 3 行开始，长文本可展开编辑。窄窗口中使用面板顶部的步骤选择器切换节点。切换步骤保留编辑内容，点击「保存」才会写入模板。

- **按步骤填写补充要求**。启动时默认选中第一个模型步骤。点击步骤名可以查看和填写各自的补充要求，切换时保留草稿。只有在「全部模型步骤」中填写的内容才会附加到每个模型步骤。各步补充只加入对应步骤的第一条消息，不改写模板。下游仍按流程接收上游执行结果。
- **并行工作树隔离与人工验收**：包含并行模型步骤时，桌面端可开启**「并行步骤各用独立 worktree」**。Arco 会为并行分支创建独立的游离 Git 工作树，同一分支内的串行后续步骤共享文件，互不干扰。**Arco 不会自动合并或删除这些工作树**，由你在人工验收步骤确认后再决定合并或清理。
- **直接查看步骤会话**。顶部将并行步骤分组展示，点击步骤查看对应会话，输入框标明当前接收步骤。返回画布后点击节点可临时查看会话，用 × 或 Esc 关闭预览后继续浏览画布。运行中沿用普通会话的发送偏好，支持引导的智能体可用 Ctrl+Enter 临时切换引导与排队。打断并发送需要从发送菜单明确选择。追问已完成的步骤不会重跑工作流。
- **人工验收与退回**。在验收卡片中查看上游结果，选择批准或附上修改意见。配置了多个退回目标时，可选其中一个或全部。用尽退回次数后，仍可在画布上调整上限。
- **标识与智能体策略边界**：工作流自动发往子会话的指令和退回意见统一标注工作流与步骤名，你在子会话里自行输入的消息则原样发送。工作流模板与运行状态存于 `~/.arco/workflows`（或 `ARCO_HOME/workflows`）。按 Google 对消费者登录编排器的政策要求，**Antigravity 不可选作工作流步骤**（见 [Antigravity 说明](docs/agents/antigravity.md)），仍可正常用于常规交互会话。

---

## 会话与侧聊

### 多项目主工作台与长对话阅读

Arco 按代码目录统一管理本机所有已接入工具的会话，保留原始来源与账户上下文。打开长会话先读取最近一页，向上翻阅再按需加载早期记录；阅读中可随时跨段选字，追随流式输出时点击「跳到最新」。按 <kbd>Ctrl</kbd> + <kbd>K</kbd> 可对全部已索引会话做标题与正文全文搜索，直接跳回原文。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/arco/atlas-dark.png">
  <img src="docs/images/arco/atlas-light.png" width="100%" alt="Arco 原生桌面主界面：左侧固定工作流入口与加号并按项目列出 Codex、Claude Code 和 Gemini 会话，右侧显示带 Rust 代码块的回答、GPT-6.3 Astra 模型选择栏与用量入口">
</picture>

<p align="center">
  <sub>按项目统一聚合 Codex、Claude Code 与 ACP 会话；底部可切换模型、推理强度、启动语音输入与查看用量。</sub>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/arco/review-dark.png">
  <img src="docs/images/arco/review-light.png" width="100%" alt="Atlas 审阅会话展示结构化表格与 Rust 代码片段，列出清空、重命名、连续输入三种边界情形及防覆盖判断">
</picture>

<p align="center">
  <sub>原生渲染 Markdown 表格、代码块、数学公式、Mermaid 图表、文件链接与工具执行记录；可展开关联子会话继续对照。</sub>
</p>

- **图表与媒体**：完成的回复中闭合的 ```` ```mermaid ```` 代码块会在后台按当前列宽原生绘制成图（支持一键复制源码）；支持 <kbd>Ctrl</kbd> + <kbd>V</kbd> 粘贴图片、跨目录预览本机 PNG / JPEG / GIF / WebP（网络图片默认不自动加载），工具生成的图片以紧凑缩略图条展示，放大后可用左右方向键翻看整个会话的图片，并支持原尺寸复制。
- **输入预热、队列与引导**：输入草稿时桌面端会按需预热对应运行时（不发送草稿内容）；任务运行期间可将后续指令加入发送队列（支持编辑、取消或提前插入，停止任务后仍会保留，接在你的下一条消息之后发出），并在支持的工具（Codex、Claude Code、Kiro）中直接**引导当前轮次（Steer）**。
- **智能体互相派活**：Codex、Claude Code、Pi 和支持 HTTP MCP 的 ACP 智能体可以互相派子会话，Arco 能识别主会话权限时会据此限制子会话。识别不了时，子会话默认「从不询问」，可以直接执行命令和修改文件。在消息里 `@` 智能体即可点名，一条消息可以点多个，也可以点输入框里的标签；名字后面能选模型和推理强度，例如 `@Codex (GPT-6.3-Astra, High)`，不选就用平时的设置。没说怎么分工时，由主会话拆分，各做各的一份。每个智能体在自己的子会话里工作，主会话用一张卡片显示它的状态和回答开头，过程点开再看。你随时可以在子会话里补充说明或叫停，它结束后主会话会收到通知。默认开启，可在 **设置 → 会话** 或单个会话里关闭。
- **子会话关联与历史检查点**：自动识别并关联父会话通过 CLI 或工具派生的子会话，点开即可在抽屉中跟进进度；支持原生检查点的工具可在任意用户消息处**从这里编辑（Rollback）**，或在预览影响范围后**恢复文件至此检查点（Rewind）**。

### 用 `/btw` 侧聊，边跑任务边追问

想顺手核对一个实现细节、概念或排查假设，又不想把插曲写进主对话上下文？按 <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>B</kbd>、从右上角面板菜单选择「侧聊」，或直接在主输入框键入 `/btw 问题` 即可展开独立侧聊面板。

- **不写入主会话，不阻塞主任务**：主会话正在运行工具或生成回复时，侧聊仍可随时提问，回答不会污染主时间线。
- **上下文模式与独立档位**：Codex 侧聊支持**「提问时更新」**（每次提问同步主会话最新进展）与**「固定快照」**两种模式，对提供多档位的模型还可单独覆写推理强度与速度（Standard / Fast）而不影响主会话；Claude Code 使用实时上下文原生侧问。
- **侧聊排队与打断**。回答期间沿用主会话发送偏好，支持引导的侧聊可用 <kbd>Ctrl</kbd> + <kbd>Enter</kbd> 临时切换引导或排队。队列最多 8 条。停止、失败或断线后队列暂停，点「发送」继续。Codex 支持直接引导当前侧问。Magpie 可用「停止并发送」换一个问题，主任务继续运行。
- **切换会话时保留侧聊**。桌面端切换主会话后，侧问继续执行，切回来可查看回答并追问。每条连接最多同时保留 12 个侧聊，包括当前侧聊。达到上限时优先释放最早闲置的侧聊。如果 12 个侧聊都在回答，请等其中一个完成后再提问。
- **一键引用回主线**。点**「引用到主输入框」**即可将回答带入主草稿供核对发送。主动关闭侧聊会释放临时上下文，本次运行期间保留最近记录供对照。

### 切换模型

假设 Codex 刚把目录扫描移到后台，你想请 Claude Code 检查并发边界，再交回 Codex 补齐测试——三步都能留在**同一条时间线**上。

| 你想做什么 | 在已有会话里怎么做 |
| :--- | :--- |
| **请另一个模型复查** | 点击输入框里的模型名称。打开菜单时后台会自动刷新可用模型列表；选定目标模型后直接发送问题。 |
| **沿用上下文与权限边界** | 同工具支持原生换模型时直接沿用原会话；跨工具时携带当前来源的相关历史并映射兼容权限，发送前核对目标权限与上下文容量（容量偏紧时可精简历史）。取消切换会保留草稿。 |
| **继续追问或切回** | 发送成功后，后续消息默认发给新模型。切回原工具时优先恢复原生会话，按需补充中间进展。 |

<details>
<summary><strong>运行中预约切换、异常恢复与用量预算</strong></summary>

- **预约切换与不重发保证**：运行中可以预约切换，待本轮和待处理审批结束后再交接。写入前取消成功不会发出消息；已经开始写入时只能请求中断。若工具未返回可靠回执，Arco 不会在断线重连时自动重发，请先核对原生历史并在桌面端「用量」中确认去向。
- **用量统计与预算闸控**：点击输入框下方的「用量」可查看受管会话及各模型的输入、缓存、输出与推理用量（工具实测值、估算与预留分开呈现），并可按会话或模型配置预警及超限暂停。因服务商上报可能存在延迟且已发请求会继续消耗额度，预算用于提醒与闸控，不保证账单硬封顶。

</details>

---

## 审阅改动与逐行批注

### 本轮改动：目录树、差异与行批注

每轮回答结束且有工具文件改动时，消息下方会自动出现**「N 个文件有改动」**摘要卡片。点击**「查看」**或任一文件，右侧立即展开**本轮改动**面板——只聚焦该轮工具记录的补丁，不受工作区其他未提交修改干扰。

<img src="docs/images/arco/turn-comment.png" width="100%" alt="Arco 本轮改动审阅视图：会话下方汇总三个改动文件，右侧展示本轮改动目录树、src/search.rs 增删差异以及新侧第 45 行的行内批注输入框">

<p align="center">
  <sub>在会话旁展开本轮改动目录树与代码差异；同一文件在一轮内多次修改可用箭头逐步翻看，点击或拖选行号即可添加批注。按 Enter 保存批注，Shift + Enter 换行。</sub>
</p>

- **统一批注，集中确认再发**：在本轮改动、Git 工作区差异、源码/Markdown 实时预览（划段批注）以及内置浏览器网页（划词或右键图片批注）中写下的所有意见，都会带上文件路径、行号或来源引用暂存为草稿标签放入主输入框，等你看完所有内容后再统一发送。
- **安全撤销与提交创建 PR**：本地会话在本轮改动卡片上提供**「撤销更改」**与**「提交并创建 PR」**（也可选「仅本地提交」）。执行前 Arco 会用临时 Git 索引校验 `HEAD` 与当前磁盘文件，若同一路径已被暂存或存在额外手改会自动拦截，防止误覆盖；创建 PR 需本机已登录 GitHub CLI (`gh`) 且位于默认分支顶端。

### 桌面端选中复制与版本提醒

在会话正文、代码块、源码、Markdown 预览和差异视图里，拖选一个字或一段文字后，在选区内右键选择「复制」，也可以按 `Ctrl+C`。双击可选词，三击可选中当前文本块。拖过多行源码时，复制结果不含行号。评审摘要默认显示最近 6 条，可以点击「显示更多」。

Windows 桌面版会在启动后和运行期间定期检查新版本。点击侧栏底部的版本提示，可以查看更新内容并决定是否安装。点「×」可忽略当前版本。要关闭自动检查和提醒，在「设置 → 关于」关闭「新版本提醒」，仍可手动「检查更新」。

### Git 工作区与多工作树

需要核对整个工作区的未提交变动、提交历史或代码归属时，可切换到右侧 **Git 面板**（基于 `gitoxide` 原生只读查询，不拉取远端、不修改仓库配置）。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/arco/diff-dark.png">
  <img src="docs/images/arco/diff-light.png" width="100%" alt="Atlas 项目的 Git 分栏审阅：左侧显示会话与回归测试表，中间查看 src/search.rs 工作区增删行，右侧列出工作区变更文件树">
</picture>

<p align="center">
  <sub>对照回答查看整个 Git 工作区的变更文件与具体差异行。</sub>
</p>

| 开发与审阅场景 | 在 Arco 里怎么做 |
| :--- | :--- |
| **查看分支状态与 PR** | 点击底部状态栏分支名，按需展开本地未提交计数、与上游差异和近期提交；需要时可调用本机 `gh` / `glab` 查看关联 PR / MR。 |
| **追查一行代码的来历** | 在文件视图开启**「逐行追溯（Blame）」**或查看**「文件历史」**（跟踪重命名），一键跳转到对应提交及多泳道**提交图（Commit Graph）**。 |
| **并行对比两种实现** | 新建会话时选择**「新工作树」**，从指定基准分支检出独立游离 Git 工作树，两份目录各自保留未提交修改。 |

<details>
<summary><strong>展开一份可以直接发给编程助手的审阅清单</strong></summary>

> 请按这三步验证搜索改动，先展示失败，再展示修复。
>
> 1. 让旧请求晚于新请求返回，确认结果不会回退。
> 2. 在请求返回之前清空输入，确认旧结果不会重新出现。
> 3. 搜索期间重命名文件，确认列表中只剩新路径。
>
> 只运行相关测试。最后列出改动文件、实际执行的命令、测试结果，以及还没有覆盖的情况。

</details>

---

## 工具生态与效率工具

### 支持的编程工具

如果你已在终端中使用这些工具，通常只需让 Arco 找到对应程序。模型、上下文长度、权限模式、配额与历史恢复能力均由各工具及其账户决定。**Arco 不附带模型订阅。**

| 工具 | 连接方式 | 你可以继续使用 |
| :--- | :--- | :--- |
| [**Codex**](docs/agents/codex-notes.md) | `codex app-server` | 原有登录、多账号隔离、`config.toml`、MCP、Skills、本地可恢复会话与官方限额 |
| [**Claude Code**](docs/agents/claude-notes.md) | `claude -p` 与流式 JSON | 原有登录、多账号隔离、`CLAUDE.md`、Hooks、技能、插件、MCP 与运行中引导 |
| [**Pi**](docs/agents/pi.md) | `pi --mode rpc` | 用地址和密钥接入自己的模型网关（无需登录）、各模型厂商的原有登录、扩展、斜杠命令与运行中引导 |
| [**Antigravity**](docs/agents/antigravity.md) | `agy acp` | 本机登录、多账号隔离、项目工具、CLI 配置与只读配额查询（仅交互会话，不可作工作流步骤） |
| [**其他 ACP 工具**](docs/agents/acp-notes.md) | 内置预设或社区适配器 | 由各自实现提供的模型选择、工具调用与审批请求 |
| **自定义工具** | 「设置 → Harness → 添加 Harness」 | 任意通过标准输入输出通信的 [ACP](https://agentclientprotocol.com) 命令与参数 |

<details>
<summary><strong>查看全部 19 种 ACP 预设</strong></summary>

| A – C | C – G | G – K | K – Q |
| :--- | :--- | :--- | :--- |
| Amp | Cursor | GitHub Copilot | Kiro |
| Antigravity | DeepSeek Harness | Goose | Mistral Vibe |
| Auggie | Devin | Grok | OpenCode |
| Cline | Factory Droid | Kilo | Qwen Code |
| CodeBuddy / WorkBuddy | Gemini CLI | Kimi Code | |

Amp 需要另装 ACP 适配器：`npm install -g amp-acp`。只装 `amp` 本体时，Arco 会提示缺少适配器。工具提供登录方式时，可以直接在「设置 → 智能体」中登录；其余工具请先在终端完成登录与配置，再回到 Arco 重新检测。

</details>

### 内置生态与桌面效率工具

<table width="100%">
  <tr>
    <td width="50%" valign="top">
      <strong>MCP 市场与按智能体独立托管</strong><br><br>
      「设置 → MCP → 市场」内置 80 多个常用服务。开启「联网搜索」后，输入至少 3 个字符并稍作停顿即可查询公共 MCP Registry，短词可按回车搜索。普通 MCP 服务支持 Codex 和 Claude Code。已安装 DevSessionArchive 时，Hindsight · VM 也可以按账号分配给 Pi 和 ACP 智能体，包括 Magpie、Goose 和 Antigravity。给停用的智能体配置连接不会将它启用。Arco 不修改智能体原有的配置文件。
    </td>
    <td width="50%" valign="top">
      <strong>多账号与 Harness 管理</strong><br><br>
      在「设置 → 智能体」中登录、切换和退出账号，全程由工具自己的程序完成。Claude Code、Codex 与 Antigravity 可以添加多个智能体，各用自己的账号目录，会话历史与限额互不影响。Pi 可以用地址和密钥接入自己的模型网关，不需要登录。「设置 → Harness」列出这些程序的版本与安装方式，按需检查更新、安装或更新。Windows 上的 Codex 还可扫描本地安装、SHA-512 校验并切换或回滚版本，支持刷新原生模型目录与补充模型 ID。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <strong>离线本地语音输入</strong><br><br>
      「设置 → 语音输入」按需下载本地模型（SenseVoice-Small、Qwen3-ASR 0.6B、Fun-ASR-Nano），全程在本机离线转写；支持开发术语优化、去语气词与可选自定义转写 / 整理接口。转写结果先填入输入框供修改，绝不未经确认自动发送。
    </td>
    <td width="50%" valign="top">
      <strong>内置浏览器、SSH 终端与远程 Linux 目录（Windows）</strong><br><br>
      WebView2 是可选组件。当前电脑支持时，按 <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>L</kbd> 可打开内置浏览器，支持划词和图片批注。缺少 WebView2 时，仍可使用会话、文件、Git 和代码批注，HTML 文件可查看源码。内置多连接 ConPTY SSH 终端，密码仅存于 Windows 凭据管理器。通过「添加项目 → 远程文件夹」可经 SSH 直接浏览远端 Linux 项目，无需映射磁盘或端口转发。
    </td>
  </tr>
</table>

<details>
<summary><strong>Windows 浏览器、设备模拟与可选的 AI 控制</strong></summary>

每个会话保留自己的标签页和选中位置。一个窗口最多同时保留 8 个活动网页，超过时会释放最久没看的可回收页面。再次查看会重新加载网址。内置网页共用登录状态。

打开网页后，点「浏览器工具」切换手机、平板或桌面尺寸，也可选择 Chrome 或 Edge，用临时配置在独立窗口打开网页。独立窗口不使用日常浏览器的标签页和登录状态。将 Arco 收到托盘会撤销 AI 控制，保留标签页和独立窗口。退出 Arco 会关闭这些临时窗口，请先保存工作。

Arco 默认不向任何智能体注入浏览器工具。请按 [Arco Browser MCP 文档](apps/windows-cpui/README.md#optional-ai-control-over-mcp) 手动配置 `arco-desktop.exe --browser-mcp`。点目标旁的星光图标配对，核对页面后授权。可用工具切换模拟尺寸，或按需查看网络状态和控制台事件摘要。

**仅对可信客户端允许脚本。** AI 可读取授权网页、执行 JavaScript 并以登录身份提交表单。在同一会话切换内置标签时，AI 仍操作原先授权的页面。底部状态栏可查看目标、接管、交还或撤销。离开会话、跳转页面、收起面板、关闭目标或超时会撤销授权。已经发出的请求或启动的脚本可能继续运行。

</details>

> [!NOTE]
> 项目规则与技能由所选工具自行加载。打开模型菜单和输入 `/` 时优先读取本地缓存；首次获取某个工具的模型或命令列表时，可能需要启动对应程序。

---

## 外观与阅读体验

在「设置 → 外观」中内置 **10 套主题**（含暖白纸感、羊皮暖黄、Solarized、Rosé Pine 等），支持**主题编辑器**、**JSON 导入导出**与可选**纸张纹理**。支持浅色 / 深色 / 跟随系统切换、自定义界面与等宽代码字体、字号、界面缩放（Windows 版默认 **110%**）以及「标准 / 宽」两档列宽（拖动边缘微调，双击把手复原）。同时支持系统弹窗、提示音与任务栏角标提醒（可设仅后台会话提醒），并在退出或安装更新前检查运行中任务与后台子进程，避免误中断。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/arco/appearance-dark.png">
  <img src="docs/images/arco/appearance-light.png" width="100%" alt="Arco「设置 → 外观」页面，展示浅色、深色、跟随系统切换、SSH 终端背景色、十套内置主题预览、导入新建主题入口与纸张纹理开关">
</picture>

<p align="center">
  <sub>「设置 → 外观」内置 10 套主题、导入与自定义主题、纸张纹理、字体及界面缩放选项。</sub>
</p>

<details>
<summary><strong>消息旁的 tok/s 是怎么计算的？</strong></summary>

Arco 采用工具上报的输出 Token 数。若同一条回复提供多次累计计数，则用计数差除以两次观测的时间差；若仅提供整轮用量与可靠起始值，则显示整轮平均速率。缺乏足够数据时，不会用字符数推算。

工具执行、等待与计数上报时机都会影响读数，不同统计口径不宜直接用于比较模型推理速度。详见[输出速率的计算与边界](docs/output-speed.md)。

</details>

---

## 快速上手

1. **安装 Arco**
   从 [GitHub Releases](https://github.com/PPBOND/arco/releases/latest) 下载 `*-windows-x64-setup.exe` 为当前 Windows 账户安装，或下载免安装版 `*-windows-x64-portable.zip` 解压运行。运行前建议先[核对 SHA-256 摘要](#常见问题)。macOS 与 Linux 用户可参考[桌面构建指南](docs/desktop.md#build)。

2. **接入你在用的编程工具**
   已在终端登录的 `codex`、`claude` 或[其他支持工具](#支持的编程工具)可以直接使用。尚未登录时，在「设置 → 智能体」中登录即可。若工具安装在自定义路径，可在「设置 → Harness」中手动指定。

3. **打开项目，开启会话或工作流**
   在侧栏添加本地或远程代码目录，直接打开已有会话、新建对话，或点击侧栏「工作流」旁的 **＋** 编排多步任务。下次启动时，Arco 会自动恢复上次打开的主会话。

> [!NOTE]
> 从 **0.5.50 或更早版本** 升级时，请先保存工作、退出旧版，再手动安装 1.0.0 或更新版本。

---

## 在手机上继续

所有智能体进程与项目文件始终运行在你的工作电脑上。手机、浏览器或其他 Windows 电脑配对后，可以做主机窗口能做的所有事：查看输出、回答追问、处理审批、发起侧聊、浏览文件与代码差异，也能修改设置、登录智能体、撤销或提交改动。只配对你信任的设备。

**自建加密中继**　[Arco Relay](https://github.com/PPBOND/arco-relay) 支持独立部署，采用 X25519 + Noise 端到端加密与完整指纹核对。在主机填写中继地址与访问密钥并点击「添加设备」生成单次邀请后，远程电脑的项目与会话会直接挂载到主窗口侧栏中。使用中继时，请将中继服务、反向代理路由、主机和访问端同步更新至**通信协议 v3**。网页端需同时更新 Worker 和 WASM。

<table width="100%">
  <tr>
    <td width="30%" align="center" valign="middle">
      <img src="docs/images/arco/phone.png" alt="远程网页在手机上显示 Claude Code 的多选问题与操作按钮" width="245">
    </td>
    <td valign="middle">
      <h3>配对一台设备</h3>
      <p><strong>1. 选择连接方式</strong><br>打开「设置 → 远程访问」。跨网络可选自建中继、Tailscale Serve 或自有 HTTPS 反向代理；同一可信网络可选局域网。</p>
      <p><strong>2. 扫码并核对指纹</strong><br>使用中继时，在访问端扫描邀请、核对两端完整指纹并在主机确认；浏览器访问请选择「浏览器」生成单次配对码。</p>
      <p><strong>3. 回到原来的工作</strong><br>展开项目即可查看或继续运行中的会话。添加项目、工具登录、修改设置与管理配对也都能在这里完成。</p>
      <p><a href="docs/remote.md">远程连接指南</a> &nbsp;·&nbsp; <a href="SECURITY.md">权限与数据边界</a></p>
    </td>
  </tr>
</table>

> [!IMPORTANT]
> 远程访问默认关闭。局域网模式仅绑定私有 IPv4 地址并使用明文 HTTP，只适合可信内网。离开电脑前请保持主机在线；如需关闭窗口后继续在托盘运行，请在「设置 → 通用」中启用「关闭窗口后继续运行」（也可按需开启开机静默启动）。

<details>
<summary><strong>查看电脑端的远程访问设置</strong></summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/arco/remote-dark.png">
  <img src="docs/images/arco/remote-light.png" width="100%" alt="电脑端「设置 → 远程访问」界面，展示自建中继地址与访问密钥配置、局域网/Tailscale/反向代理折叠入口、已配对设备和启动时恢复选项">
</picture>

停止服务会立即断开当前所有远程连接；任意已配对设备也可单独撤销。

</details>

---

## 性能实测

以下数据来自 **Arco 1.1.0 开发版**。测试版本、硬件与采样方式见各表说明。

### Arco 与 Codex 桌面端首次启动

在同一台 Windows 10 电脑上，两端分别以全新配置启动 4 次。Arco 采用滚动优化后的复测数据，Codex 沿用此前的实测数据。窗口出现后第 15–30 秒，Arco 进程树的**私有提交内存比 Codex 少 79.0%**。此时两端仍可能在检测工具或解包，数据仅代表首次启动阶段。

| 指标 | Arco 1.1.0 开发版 | Codex 桌面端 26.1209.2770.0 |
| :--- | ---: | ---: |
| 从启动到首个可见窗口 | **75.5 ms** | 4,268.5 ms |
| 私有提交内存 | **195.7 MiB** | **930.6 MiB** |
| 工作集总和 | 347.8 MiB | 1,140.1 MiB |
| 前 30 秒观测到的最高私有提交内存 | 416.9 MiB | 1,000.6 MiB |
| 前 30 秒观测到的最高工作集总和 | 578.8 MiB | 1,236.7 MiB |
| CPU 占整机比例（估算） | 0.02% | 5.00% |
| 进程数 | 5 | 14 |
| 线程数 | 144 | 298 |
| 句柄数 | 1,399 | 5,110 |
| 应用文件大小 | **46.7 MiB** | 1,697.6 MiB |

> [!NOTE]
> **怎么看内存？** 私有提交量是进程独占的已提交内存，其中一部分可能已换出。工作集反映当前驻留在物理内存中的页面，跨进程求和会重复计算共享页。两项不可相加。

<details>
<summary><strong>测试环境、统计方法与限制</strong></summary>

- **硬件与环境**　2026 年 12 月 13 日，Windows 10 x64，i7-11800H，16 个逻辑处理器，窗口 1536 × 824。每次从空目录启动，不登录、不开项目、不发送消息。窗口可见时仍可能在后台加载。
- **进程树口径**　每秒统计新实例及其子进程，包含 Arco 启动的本机工具和 Codex 调用的本机 CXPalm 适配器，已有实例不计入。Codex 使用本机安装的 `OpenAI.Codex` 包，桌面入口为 `ChatGPT.exe`。
- **聚合方式**　每轮取窗口出现后第 15–30 秒的中位数，CPU 按该时间段增量估算（短命进程可能漏计）。最高值取窗口出现后 0–30 秒内的最大采样值。表中各项再取 4 轮中位数。文件大小单独统计一次，包含随应用分发的工具，另装的 CLI 与用户数据除外。
- **适用边界**　首次启动结果不能代表长期待机或会话阅读时的资源占用。

[复测方法与版本校验](docs/performance/windows-desktop-2026-12-13.md) · [逐秒采样数据](docs/performance/windows-desktop-2026-12-13.csv)

</details>

### 会话切换、滚动与 Markdown 实测

两端加载完全相同的回复内容，分批在真实窗口中采样。**向上滚动一格时**，Markdown 正文首次变化的中位耗时为 Arco **16.7 ms**、Codex **51.6 ms**。屏幕响应时间包含应用处理、系统合成与采样等待。

| 操作（中位数 / P95，单位 ms） | Arco 1.1.0 开发版 | Codex 桌面端 26.1209.5187.0 |
| :--- | ---: | ---: |
| 普通文本 · 切换到该会话 | **16.6 / 29.2** | 168.6 / 202.0 |
| 普通文本 · 向上滚动一格 | **17.5 / 19.4** | 50.4 / 67.9 |
| 普通文本 · 向下滚动一格 | **16.2 / 18.2** | 50.7 / 67.7 |
| 普通文本 · 连续滚动时画面变化间隔 | 16.7 / 20.5 | 17.0 / 31.8 |
| Markdown · 切换到该会话 | **17.1 / 38.4** | 220.2 / 267.9 |
| Markdown · 向上滚动一格 | **16.7 / 18.6** | 51.6 / 83.7 |
| Markdown · 向下滚动一格 | **16.6 / 17.6** | 51.4 / 70.2 |
| Markdown · 连续滚动时画面变化间隔 | 16.6 / 21.1 | 16.9 / 34.5 |

每格为**中位数 / P95**，单位为毫秒。切换和单次滚动从松开鼠标或发出滚轮事件计到正文区域首次变化，完整内容可能仍在加载。连续滚动一项统计相邻两次画面变化的时间差。屏幕采样可能漏帧，几毫秒的差异不足以判断哪端更流畅。

#### 连续滚动时占用多少资源？

| 场景 | Arco 1.1.0 开发版 | Codex 桌面端 26.1209.5187.0 |
| :--- | ---: | ---: |
| 普通文本 · CPU 占整机比例 | **1.01%** | 3.78% |
| 普通文本 · 私有提交内存 | **50.91 MiB** | 1,431.74 MiB |
| 普通文本 · 工作集总和 | **100.24 MiB** | 1,742.78 MiB |
| Markdown · CPU 占整机比例 | **1.14%** | 5.68% |
| Markdown · 私有提交内存 | **50.89 MiB** | 1,501.56 MiB |
| Markdown · 工作集总和 | **100.25 MiB** | 1,809.48 MiB |

每轮连续向上、向下各滚动 30 格。CPU 取 3.5 秒内的平均占比，内存取结束时的进程树总量，表中列出 4 轮中位数。阅读已有回复时，Arco 可以释放智能体进程，Codex 进程树包含本机 CXPalm 适配器等辅助程序。两端的后台任务和工具配置均会影响结果。

<details>
<summary><strong>两端如何使用相同的测试内容？</strong></summary>

在同一台 60 Hz 显示器上将两个窗口均设为 1440 × 900 并轮流置于前台。通过本机回放服务生成两条独立会话，分别包含 144 段中英文和 24 节 Markdown（每节含标题、嵌套列表、行内代码、表格、Rust 代码块与引用）。两端保存的回复正文逐字一致，同时保留各自默认的排版与滚动动画。

每端每种内容各测 12 次会话切换、向上和向下各 20 次单格滚动、4 轮连续滚动。本次仅复测 Arco，每轮重新启动，恢复会话后预热两份内容。Codex 沿用此前保持应用打开时的结果，后台进程的存活时间可能影响资源占用。Codex 的启动与交互测试使用不同版本（详见表头）。两端均未测量模型推理时间。

[采样方法与内容模板](docs/performance/windows-interaction-2026-12-13.md) · [逐次响应和画面变化记录](docs/performance/windows-interaction-2026-12-13.json)

</details>

### 两个桌面端分别适合什么任务？

| 任务场景 | Arco | Codex 桌面端 |
| :--- | :--- | :--- |
| **跨工具与多步编排** | 在同一时间线切换 Codex、Claude Code 和 ACP 工具，并用可视化工作流串联多模型步骤与人工验收 | 按[项目和对话](https://learn.chatgpt.com/docs/projects)组织 Codex 任务，可调用[插件和内置工具](https://learn.chatgpt.com/docs/features) |
| **审阅与并行开发** | 本轮改动目录树、逐行批注、`/btw` 侧聊、Blame 与提交图，并用独立 Git 工作树隔离并行改动 | [审阅面板](https://learn.chatgpt.com/docs/projects)支持查看项目内多个仓库的改动，也可使用独立工作树 |
| **后台任务** | 在会话列表和工作流侧栏跟踪多个工具的运行状态、审批与未读结果 | 可将[定时任务](https://learn.chatgpt.com/docs/automations)安排在本地项目或独立工作树中运行 |
| **离开电脑后继续** | 通过自建中继、Tailscale 或反向代理配对自己的电脑，在手机或另一台电脑上继续处理 | 通过 [ChatGPT 移动端](https://learn.chatgpt.com/docs/mobile)连接电脑或使用云端，具体取决于账户和工作区设置 |

---

## 隐私、安全与常见问题

- **不提取或转发智能体凭证**：各工具自行管理登录与配置；Arco 只读访问它们的原生历史数据库，不修改也不做 SQLite WAL checkpoint。Windows 上选择记住的 SSH 密码仅保存在 Windows 凭据管理器中，不写入配置文件或日志。你填写的模型服务密钥和 MCP 服务器密钥单独存放在 Arco 数据目录，Windows 上由系统加密，设置页只显示是否填过，不显示密钥。
- **本机数据边界**：Arco 的设置、搜索索引、草稿、工作流模板/运行记录、差异批注与原始通信环缓冲默认存放在 `~/.arco`（可通过 `ARCO_HOME` 更改）。配对设备与本机窗口权限相同，能打开你的账户可读的任何文件，包括智能体登录凭证和 `~/.ssh`；设备丢失后请立即撤销，并更换这些凭证。预览网页时，页面里的脚本读不到这些文件（详见 [SECURITY.md](SECURITY.md)）。
- **明确的用户授权**：普通会话不注入隐藏提示词，工作流写入子会话的指令带清晰步骤标识；智能体互相派子会话的工具默认提供，可随时关闭；远程访问与内置浏览器 AI 脚本控制均默认关闭、按需授权；应用内更新通过内置 Ed25519 公钥校验签名与版本。

「电脑操作」默认开启。正在执行任务的智能体可以查看主机屏幕、操作前台应用和已登录的浏览器，Arco 不会在首次操作前另行弹窗。截图可能包含其他窗口的内容。完全访问模式可启用无人值守操作。你可以在控制条上接管、交还或停止，或在「设置 → 会话」中关闭此功能。详见 [权限说明](SECURITY.md)。

### 常见问题

<details>
<summary><strong>终端能用的工具，为什么在桌面里找不到？</strong></summary>

桌面快捷方式与终端可能读取不同的环境变量。请先在 PowerShell 中运行 `Get-Command codex` 或 `Get-Command claude` 确认实际程序路径，再到「设置 → Harness」核对。若命令仅在某个终端配置中生效，请直接指定可执行文件。

</details>

<details>
<summary><strong>原来的会话在哪里？多个账户会用错吗？</strong></summary>

请先核对项目目录与工具使用的账户。以 Codex 为例，不同的 `CODEX_HOME` 各自保存历史；添加多个账号时，Arco 会按来源目录区分会话并在恢复时沿用原目录。请勿通过删除原始会话来重建列表。部分工具只提供历史查看，能否续聊取决于工具本身。

</details>

<details>
<summary><strong>哪些数据留在本机？语音输入会上传音频吗？</strong></summary>

设置、搜索索引、草稿、工作流记录与受管会话本地账本默认位于 `~/.arco`（或 `ARCO_HOME`）。本地语音模型全部在本机离线运行，只有当你在「设置 → 语音输入」中显式配置了自定义转写或整理接口时，录音或转写文本才会发往该地址。

</details>

<details>
<summary><strong>如何核对下载文件？为什么 Windows 仍会提示发布者未知？</strong></summary>

在下载目录打开 PowerShell，运行以下命令并与[对应版本发布页](https://github.com/PPBOND/arco/releases)的 `SHA256SUMS.txt` 对照：

```powershell
Get-FileHash -Algorithm SHA256 .\Arco-*-windows-x64-setup.exe
```

Arco 使用内置公钥验证应用内更新的签名与版本。Windows 验证发布者采用另一套机制，当前安装包尚无 Authenticode 代码签名。发布页上的 `latest.json` 和 `.sig` 供应用内更新使用，手动安装无需下载。

</details>

---

## 开发者指南

| 组件 | 职责 |
| :--- | :--- |
| [**CPUI 桌面**](apps/windows-cpui/README.md) | Windows / macOS / Linux 共用的 CPUI 界面，绘制会话、工作流画布、侧聊与代码审阅视图 |
| [**Rust 核心**](crates/arco-core) | 调度编程工具、工作流引擎、会话生命周期、只读历史索引、Git 查询与权限校验 |
| [**通信协议**](docs/API.md) | 定义桌面、浏览器与核心之间的 JSON-RPC 方法和事件契约（`crates/arco-proto`） |
| [**远程 Web 客户端**](apps/web) | 为配对浏览器提供 React 界面，构建产物嵌入核心提供静态资源 |
| [**命令行工具**](crates/arco-cli) | 独立启动服务、检索会话、查看智能体与关联状态 |

<details>
<summary><strong>从源码构建桌面端与命令行工具</strong></summary>

工作区要求 **Rust 1.100** 或更新版本，以及 **Git**、**Node.js 24** 和 **pnpm 10**。Windows 产品构建使用 **Windows MSVC x64** 工具链（在 Windows 上请使用 PowerShell 7）。在仓库根目录执行：

```sh
node apps/windows-cpui/prepare-sdk.mjs
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
cargo build --locked --release --target x86_64-pc-windows-msvc -p arco-desktop
```

`prepare-sdk.mjs` 会检出固定版本的 CPUI 并应用本仓库补丁与校验。Web 构建产物供远程浏览器使用。Windows 桌面可执行文件位于 `target/x86_64-pc-windows-msvc/release/arco-desktop.exe`。

制作 Windows 安装包与便携 ZIP 时，安装 **NSIS 3** 并在 PowerShell 7 中运行（产物输出到 `target/windows-bundle`）：

```powershell
./apps/windows-cpui/installer/package.ps1 -Executable target/x86_64-pc-windows-msvc/release/arco-desktop.exe -MakeNsis "${env:ProgramFiles(x86)}/NSIS/makensis.exe"
```

macOS 与 Linux 的系统依赖和 DMG / DEB / AppImage 打包步骤见[桌面构建指南](docs/desktop.md#build)。如果只需要命令行工具，准备好 Web 资源后单独构建即可：

```sh
cargo build --locked --release -p arco-cli --features claude,codex,acp,antigravity-store
```

将生成的 `arco` 加入 `PATH` 后，即可运行 `arco agents` 检查工具、`arco threads` 查看会话，或运行 `arco serve --open` 启动本地浏览器界面。

</details>

<p>
  <a href="docs/ARCHITECTURE.md">架构说明</a> &nbsp;·&nbsp;
  <a href="docs/API.md">协议文档</a> &nbsp;·&nbsp;
  <a href="docs/desktop.md">桌面构建与打包</a> &nbsp;·&nbsp;
  <a href="docs/ACCEPTANCE.md">验收清单</a> &nbsp;·&nbsp;
  <a href="CONTRIBUTING.md">贡献指南</a> &nbsp;·&nbsp;
  <a href="SECURITY.md">安全报告</a>
</p>

遇到问题时，请在 [Issues](https://github.com/PPBOND/arco/issues) 中写明 Arco 版本、操作系统版本、所用编程工具及最短复现步骤。附上截图或日志前，请务必遮蔽密钥、账户与私有代码。

---

## 致谢

- **[CPUI](https://github.com/DEEIX-AI/cpui)** — 感谢 [Chenyme](https://github.com/chenyme) 和 [DEEIX AI](https://deeix.com) 提供 Rust 原生界面框架。Arco 使用 CPUI 绘制桌面界面，并为动态 GIF、长文档排版与选区交互维护了[配套补丁](third_party/cpui/README.md)。
- **[Winc](https://github.com/DEEIX-AI/Winc)** — CPUI 的渲染层源自 Winc。感谢作者开放这部分实现，相关版权信息见 [CPUI NOTICE](third_party/cpui/NOTICE)。
- **[T3 Code](https://github.com/pingdotgg/t3code)** — 感谢其会话交互设计与开放的界面组件。Web 客户端使用的组件与许可列在[第三方声明](apps/web/THIRD_PARTY_NOTICES.md)中。
- **[Agent Client Protocol](https://agentclientprotocol.com)** — 感谢协议作者与各工具适配器维护者，让不同的编程助手可以通过统一接口协作。

也感谢每一位提交复现步骤、对照截图和性能记录的用户——一次能稳定复现的卡顿，往往就是下一次改进的起点。

---

<p align="center">
  <sub>
    Arco 采用 <a href="LICENSE">MIT 许可证</a>。CPUI 及相关渲染组件遵循 <a href="third_party/cpui/LICENSE">Apache License 2.0</a> 及相应的 <a href="third_party/cpui/NOTICE">版权声明</a>。
  </sub>
</p>
