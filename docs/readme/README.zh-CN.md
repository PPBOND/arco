<p align="center">
  <img src="../../docs/images/arco/arco.svg" width="100%" alt="Arco · Native Windows · Rust">
</p>

<h1 align="center">Windows 原生 AI 编程工作台</h1>

<p align="center">
  在同一个项目里使用 <strong>Codex</strong>、<strong>Claude Code</strong> 和 <strong>ACP</strong> 工具。沿用本机登录与配置，随时对照代码、审阅改动。
</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/download/v1.1.10/Arco-1.1.10-windows-x64-setup.exe"><img src="../../docs/images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;<strong>下载安装版</strong></a> &emsp;·&emsp; <a href="https://github.com/PPBOND/arco/releases/download/v1.1.10/Arco-1.1.10-windows-x64-portable.zip">免安装版</a> &emsp;·&emsp; <a href="https://github.com/PPBOND/arco/releases/tag/v1.1.10">v1.1.10 更新说明</a>
  &emsp;·&emsp;
  <a href="#快速上手"><img src="../../docs/images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;上手指南</a>
  &emsp;·&emsp;
  <a href="#性能实测"><img src="../../docs/images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;性能实测</a>
</p>

<p align="center">
  <sub>
    <strong>简体中文</strong> &nbsp;·&nbsp;
    <a href="../../docs/readme/README.en.md">English</a> &nbsp;·&nbsp;
    <a href="../../docs/readme/README.zh-Hant.md">繁體中文</a> &nbsp;·&nbsp;
    <a href="../../docs/readme/README.ja.md">日本語</a> &nbsp;·&nbsp;
    <a href="../../docs/readme/README.ko.md">한국어</a> &nbsp;·&nbsp;
    <a href="../../docs/readme/README.es.md">Español</a> &nbsp;·&nbsp;
    <a href="../../docs/readme/README.de.md">Deutsch</a> &nbsp;·&nbsp;
    <a href="../../docs/readme/README.fr.md">Français</a>
  </sub>
</p>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/atlas-dark.png">
  <img src="../../docs/images/arco/atlas-light.png" width="100%" alt="Arco 原生桌面按项目列出会话，右侧显示 Codex 对搜索卡顿的分析、Rust 代码和模型菜单">
</picture>

<br>

<table width="100%">
  <tr>
    <td width="50%" valign="top">
      <h3>接着上次的会话工作</h3>
      <p>打开长对话先显示最近一页，向上翻再加载早期消息。按 <kbd>Ctrl</kbd> + <kbd>K</kbd> 搜索正文，从结果跳回原文。</p>
    </td>
    <td width="50%" valign="top">
      <h3>让另一个模型复查</h3>
      <p>用 <code>@</code> 选择模型。跨工具交接前，先核对目标账户、权限和要传递的上下文。<a href="#切换模型">查看交接过程</a></p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>边读回答，边查代码</h3>
      <p>在右侧打开文件或 Git 差异，按行批注。命令按执行顺序排列，点开可查看输出、复制命令。<a href="#一次完整的代码审阅">看一次审阅</a></p>
    </td>
    <td width="50%" valign="top">
      <h3>离开电脑也能跟进</h3>
      <p>远程访问默认关闭。配对后，在手机或另一台电脑上查看进度、处理审批、继续会话。<a href="#在手机上继续">了解配对方式</a></p>
    </td>
  </tr>
</table>

<details>
<summary><strong>原生界面、内置浏览器与网页操作权限</strong></summary>

Windows 主界面由 CPUI 绘制，与 Rust 会话核心在同一进程内运行。按 <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>L</kbd> 展开或收起浏览器，首次访问网页时才启动 WebView2。打开链接时可以按网站记住浏览器选择。右键可临时切换或忘记选择，按住 <kbd>Shift</kbd> 点击可用内置浏览器打开。

Arco 原样发送你输入的消息，不注入隐藏提示词，也不会擅自添加工具或 MCP 服务。若要让 AI 操作网页，请手动配置 [Arco Browser MCP](../../apps/windows-cpui/README.md#optional-ai-control-over-mcp)，点击地址栏的星光图标并用配对码连接。

**只对可信客户端允许脚本。** 授权后，AI 可在当前页面运行任意 JavaScript、读取页面内容并以登录身份提交表单。页面下方会显示当前操作者。点击「接管」暂停 AI，点击「交还」恢复。切换标签、跳转页面、收起面板或关闭网页会撤销授权，已发出的请求和已启动的脚本仍可能继续运行。

</details>

---

## 快速上手

1. **安装 Arco**
   从 [GitHub Releases](https://github.com/PPBOND/arco/releases/latest) 下载 `*-setup.exe` 为当前 Windows 账户安装。若希望直接运行，选择便携版 `*-windows-x64.exe`。运行前请先[核对文件摘要](#常见问题)。

2. **接入你在用的工具**
   已在终端登录的 `codex`、`claude` 或[其他支持工具](#支持的编程工具)可以直接使用。尚未登录时，在「设置 → 智能体」中登录即可。若工具安装在自定义路径，可在「设置 → Harness」中手动指定。

3. **打开一个项目**
   在侧栏选择代码目录，打开已有会话或新建对话。按 <kbd>Ctrl</kbd> + <kbd>K</kbd> 搜索消息正文。下次启动时，Arco 会尝试恢复上次打开的会话。

> [!NOTE]
> 从 **0.5.50 或更早版本** 升级时，请先保存工作、退出旧版，再手动安装 1.0.0 或更新版本。

### 切换模型

假设 Codex 刚把目录扫描移到后台，你想请 Claude Code 检查并发问题，再交回 Codex 补齐测试——三步都可以留在**同一条时间线**上。

| 你想做什么 | 在已有会话里怎么做 |
| :--- | :--- |
| **请另一个模型复查** | 点击输入框下方的模型名称，或输入 `@` 搜索。选中具体模型、核对工具和账户后，写下这次的问题。 |
| **决定哪些内容交给它** | 跨工具时先预览交接内容，删改需要分享的目标、失败证据和近期原文，并核对目标权限。跨账户传输需要明确授权。 |
| **继续追问或切回** | 发送成功后，后续消息默认交给选中的模型，无需重复输入 `@`。切回时优先恢复原生会话，按需补充中间进展。 |

> [!TIP]
> **可以这样问**　如果先搜 `main`，紧接着搜 `main.rs`，第一次搜索最后才返回，界面会显示哪一份结果？

**交接会保留多少？** 同一工具支持原生换模型时直接沿用原会话。跨工具时会选取与任务相关的历史，为目标模型留出回复与工作空间。交接内容与本次输入分开组织，正文保持原样，原始历史继续保留在各自的工具中。不同工具的能力与上下文容量各异，关键约束可在预览中补充。

<details>
<summary><strong>正在运行、等待审批或发送失败时怎么办？</strong></summary>

运行中可以预约切换，待当前轮次和待处理审批结束后再交接。写入前取消成功，该消息不会被发出。已经开始写入时只能请求中断，消息可能已经送达。

如果工具没有返回可靠回执，请先在原生历史中核对，并打开桌面端「用量」确认接下来由哪个会话继续。确认去向不会重发原消息。若恢复目标模型失败，Arco 会拦住发送，保留草稿供你检查。

</details>

<details>
<summary><strong>怎样看用量、设置预警和暂停额度？</strong></summary>

点击输入框下方的「用量」，可查看受管会话及各模型的输入、缓存、输出与推理用量。工具报告值、估算与预留会分别展示。你可以仅查看统计，也可以设置预警或在超限时暂停后续发送。

模型预算仅覆盖受管会话。启用会话管理后，清空预算不会退出管理。服务商可能延迟上报，已经运行的请求仍可能继续消耗额度，因此预算不能保证账单硬封顶。

</details>

---

## 一次完整的代码审阅

以下以虚构的文件搜索项目 **Atlas** 为例演示。截图由 [Windows 原生渲染测试](../../apps/windows-cpui/src/render_tests.rs) 自动生成，随页面明暗模式切换。

### 先找出容易漏掉的情况

除了连续输入，还要验证在结果返回前清空搜索框、搜索期间重命名文件等边界情形。把每种操作与预期结果整理成表，方便逐条核对。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/review-dark.png">
  <img src="../../docs/images/arco/review-light.png" width="100%" alt="审阅会话以表格列出清空、重命名、连续输入三种情形，并给出防止旧查询覆盖新结果的代码">
</picture>

<p align="center">
  <sub>审阅会话中的结构化表格与代码片段保留各自排版，便于逐条核对边界条件。</sub>
</p>

**边读边核对。** 回答中的代码、表格、公式与列表各自保持清晰排版。展开工具记录即可查看执行过的命令与输出。当工具提供子会话关联时，还能直接打开该次独立调查，再回到主会话继续讨论。

### 把回答和实际改动放在一起

打开右侧的 Git 视图。既然回答说“只接受最新一次查询”，就对照源码确认这条判断落在哪里——下图里，旧结果会在修改 `self.results` 之前被拦住。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/diff-dark.png">
  <img src="../../docs/images/arco/diff-light.png" width="100%" alt="Atlas 的 Git 分栏审阅。左侧显示会话，中间查看 src/search.rs 的增删行，右侧列出工作树中的三个文件">
</picture>

<p align="center">
  <sub>在 Atlas 的审阅会话旁直接核对 <code>src/search.rs</code> 的改动。</sub>
</p>

| 下一步 | 在 Arco 里怎么做 |
| :--- | :--- |
| **让修改意见落到具体代码上** | 在文件或差异视图中按行添加批注，将问题与相关代码一并带回会话。 |
| **追查一行代码的来历** | 从文件历史或 Blame 定位对应提交，再到提交图查看前后改动。 |
| **对比两种实现** | 新建会话时选择另一个 Git 工作树，两份工作目录各自保留未提交的修改。 |
| **核对远端运行结果** | 在内置 SSH 终端中同时打开多个连接，分别查看不同环境的日志和命令输出。 |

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

## 支持的编程工具

如果你已经在终端里使用这些工具，通常只需让 Arco 找到对应的程序。模型、上下文长度、权限模式、配额与历史恢复能力由各工具及其账户决定。**Arco 不附带模型订阅。**

| 工具 | 连接方式 | 你可以继续使用 |
| :--- | :--- | :--- |
| [**Codex**](../../docs/agents/codex-notes.md) | `codex app-server` | 原有登录、模型提供方、`config.toml`、MCP 和可恢复的本地会话 |
| [**Claude Code**](../../docs/agents/claude-notes.md) | `claude -p` 与流式 JSON | `CLAUDE.md`、Hooks、技能、插件和 MCP |
| [**Pi**](../../docs/agents/pi.md) | `pi --mode rpc` | 用地址和密钥接入自己的模型网关、各模型厂商的原有登录、扩展和斜杠命令 |
| [**Antigravity**](../../docs/agents/antigravity.md) | `agy acp` | 本机登录、项目工具和 CLI 提供的配置项 |
| [**其他 ACP 工具**](../../docs/agents/acp-notes.md) | 内置启动命令或社区适配器 | 由各自实现提供的模型选择、工具调用和审批请求 |
| **自定义工具** | 「设置 → Harness → 添加 Harness」 | 通过标准输入输出通信的 [ACP](https://agentclientprotocol.com) 命令及其启动参数 |

<details>
<summary><strong>查看全部 19 种 ACP 预设</strong></summary>

| A – C | C – G | G – K | K – Q |
| :--- | :--- | :--- | :--- |
| Amp | Cursor | GitHub Copilot | Kiro |
| Antigravity | DeepSeek Harness | Goose | Mistral Vibe |
| Auggie | Devin | Grok | OpenCode |
| Cline | Factory Droid | Kilo | Qwen Code |
| CodeBuddy / WorkBuddy | Gemini CLI | Kimi Code | |

部分工具需要额外安装适配器，例如 `amp-acp`。工具提供登录方式时，可以直接在「设置 → 智能体」中登录；其余工具请先在终端完成登录与配置，再回到 Arco 重新检测。

</details>

### 一次会话里，哪些事由你决定

<table width="100%">
  <tr>
    <td width="33%" valign="top">
      <strong>发送前</strong><br><br>
      选择运行目录、模型和可用的权限模式。语音转写会先填充到输入框，修改确认后再发送。
    </td>
    <td width="33%" valign="top">
      <strong>执行中</strong><br><br>
      展开工具记录看清命令与输出。遇到审批先核对目标文件与操作再决定。可将下一条要求加入发送队列。
    </td>
    <td width="34%" valign="top">
      <strong>完成后</strong><br><br>
      检查代码差异与用量，或检索历史讨论的函数。排查协议问题时可查看原始通信记录（分享前请隐去敏感信息）。
    </td>
  </tr>
</table>

> [!NOTE]
> 项目规则与技能由所选工具加载。打开模型菜单和输入 `/` 时优先读取本地缓存。首次获取某个工具的模型或命令列表时，可能需要启动对应程序。

---

## 为长时间阅读设计

一轮调查往往包含几百行输出。打开长会话时，Arco 先读取最近一页，向上翻阅再按需加载早期消息。阅读中途可以随时停下跨段选择文字，需要继续追踪流式输出时再点击「跳到最新」。

在「设置 → 外观」可选择 **10 套内置主题**、调整字号或切换明暗模式。Windows 版默认界面缩放为 **110%**。正文和输入框共用「标准」或「宽」两档列宽，拖动任一侧边缘可调整宽度，双击把手恢复当前档位。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/appearance-dark.png">
  <img src="../../docs/images/arco/appearance-light.png" width="100%" alt="Windows 外观设置中的浅色、深色、跟随系统选项以及十套主题预览">
</picture>

<p align="center">
  <sub>「设置 → 外观」内置 10 套主题、明暗切换与界面缩放选项。</sub>
</p>

<details>
<summary><strong>消息旁的 tok/s 是怎么计算的？</strong></summary>

Arco 采用工具上报的输出 Token 数。若同一条回复提供多次累计计数，则用计数差除以两次观测的时间差。若仅提供整轮用量与可靠起始值，则显示整轮平均速率。缺乏足够数据时，不会用字符数推算。

工具执行、等待与计数上报时机都会影响读数，不同统计口径不宜直接用于比较模型的推理速度。详见 [输出速率的计算与边界](../../docs/output-speed.md)。

</details>

---

## 在手机上继续

所有任务始终运行在你的工作电脑上。手机、浏览器或其他 Windows 电脑完成配对后，可以做主机窗口能做的所有事：查看输出、回答追问、处理审批、浏览文件与代码改动，也能修改设置、登录智能体。只配对你信任的设备。

**自建中继**　[Arco Relay](https://github.com/PPBOND/arco-relay) 支持独立部署。工作电脑只需填写中继地址与访问密钥，点击「添加设备」即可生成邀请，远程电脑的项目与会话会直接呈现在主窗口侧栏中。使用中继时，请将服务端、主机和访问端同步更新至**通信协议 v2**。

<table width="100%">
  <tr>
    <td width="30%" align="center" valign="middle">
      <img src="../../docs/images/zh/phone.webp" alt="远程网页在手机上显示 Claude Code 的多选问题" width="245">
    </td>
    <td valign="middle">
      <h3>配对一台设备</h3>
      <p><strong>1. 选择连接方式</strong><br>打开「设置 → 远程访问」。跨网络可选自建中继、Tailscale Serve 或自有 HTTPS 反向代理。同一可信网络可使用局域网。</p>
      <p><strong>2. 用手机扫码</strong><br>使用中继时，在手机 Arco 中扫描邀请，核对两端配对码并在主机确认。浏览器访问请选择「浏览器」生成网页邀请。</p>
      <p><strong>3. 回到原来的工作</strong><br>展开项目即可打开运行中的会话。添加项目、工具登录、修改设置与管理配对也都能在这里完成。</p>
      <p><a href="../../docs/remote.md">远程连接指南</a> &nbsp;·&nbsp; <a href="../../SECURITY.md">权限与数据边界</a></p>
    </td>
  </tr>
</table>

> [!IMPORTANT]
> 远程访问默认关闭。局域网模式使用明文 HTTP，仅适合可信网络。离开电脑前请保持主机在线。如需关闭窗口后继续在后台运行，请在「设置 → 通用」中启用「关闭窗口后继续运行」。

<details>
<summary><strong>查看电脑端的远程访问设置</strong></summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/remote-dark.png">
  <img src="../../docs/images/arco/remote-light.png" width="100%" alt="电脑端远程访问设置，包括 Tailscale、局域网、HTTPS 反向代理和已配对设备">
</picture>

停止服务会立即断开当前连接。若某台手机不再使用，可以单独撤销它的配对。

</details>

---

## 性能实测

以下数据来自 **Arco 1.1.0 开发版**。测试版本与采样方式见各表说明。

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

[复测方法与版本校验](../../docs/performance/windows-desktop-2026-12-13.md) · [逐秒采样数据](../../docs/performance/windows-desktop-2026-12-13.csv)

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

[采样方法与内容模板](../../docs/performance/windows-interaction-2026-12-13.md) · [逐次响应和画面变化记录](../../docs/performance/windows-interaction-2026-12-13.json)

</details>

### 两个桌面端分别适合什么任务？

| 任务场景 | Arco | Codex 桌面端 |
| :--- | :--- | :--- |
| **跨工具协作** | 在同一时间线切换 Codex、Claude Code 和 ACP 工具，交接前可编辑上下文 | 按[项目和对话](https://learn.chatgpt.com/docs/projects)组织 Codex 任务，可调用[插件和内置工具](https://learn.chatgpt.com/docs/features) |
| **审阅与并行开发** | 对照回答查看差异、逐行批注、追溯提交，用 Git 工作树隔离改动 | [审阅面板](https://learn.chatgpt.com/docs/projects)支持查看项目内多个仓库的改动，也可使用独立工作树 |
| **后台任务** | 在会话列表跟踪多个工具的运行状态、审批和未读结果 | 可将[定时任务](https://learn.chatgpt.com/docs/automations)安排在本地项目或独立工作树中运行 |
| **离开电脑后继续** | 用手机浏览器配对自己的电脑，查看输出、文件和审批 | 通过 [ChatGPT 移动端](https://learn.chatgpt.com/docs/mobile)连接电脑或使用云端，具体取决于账户和工作区设置 |

---

## 常见问题

<details>
<summary><strong>终端能用的工具，为什么在桌面里找不到？</strong></summary>

桌面快捷方式与终端可能读取不同的环境变量。请先在 PowerShell 中运行 `Get-Command codex` 或 `Get-Command claude` 确认实际运行的程序路径，再到「设置 → Harness」核对。若命令仅在某个终端配置中生效，请直接指定可执行文件。

</details>

<details>
<summary><strong>原来的会话在哪里？多个账户会用错吗？</strong></summary>

请先核对项目目录与工具使用的账户。以 Codex 为例，不同的 `CODEX_HOME` 可能各自保存一组历史。配置多个目录时，Arco 会按来源区分会话并在恢复时沿用对应目录。请勿通过删除原始会话来重建列表。部分工具只提供历史查看，能否续聊取决于工具本身。

</details>

<details>
<summary><strong>哪些数据留在本机？</strong></summary>

Arco 默认将设置、索引、草稿与受管会话的本地账本存放在 `~/.arco`，也可通过 `ARCO_HOME` 指定其他目录。读取历史时，Arco 以只读方式访问工具的原生数据库。发送消息后，所选工具会按自身配置连接模型服务并记录会话。开启远程访问后，已配对设备也能浏览授权范围内的内容。

</details>

<details>
<summary><strong>如何核对下载文件？为什么 Windows 仍会提示发布者未知？</strong></summary>

在下载目录打开 PowerShell，运行以下命令并与[对应版本发布页](https://github.com/PPBOND/arco/releases)的 `SHA256SUMS.txt` 对照。

```powershell
Get-FileHash -Algorithm SHA256 .\Arco-*-windows-x64-setup.exe
```

Arco 会使用内置公钥验证应用内更新的签名与版本。Windows 验证发布者采用另一套机制，当前安装包尚无 Authenticode 代码签名。发布页上的 `latest.json` 和 `.sig` 供更新程序使用，手动安装时无需下载。

</details>

---

## 开发者指南

| 组件 | 职责 |
| :--- | :--- |
| [**Windows 桌面**](../../apps/windows-cpui/README.md) | CPUI 绘制会话、编辑框与文件视图，处理窗口、输入法与桌面交互 |
| [**Rust 核心**](../../crates/arco-core) | 调用编程工具，管理会话生命周期，读取历史并维护索引 |
| [**通信协议**](../../docs/API.md) | 定义桌面、浏览器与核心之间的请求和事件 |
| [**远程 Web 客户端**](../../apps/web) | 为配对设备提供浏览器界面，由核心提供静态资源 |
| [**命令行工具**](../../crates/arco-cli) | 独立启动服务、查询会话、检查工具状态 |

<details>
<summary><strong>从源码构建 Windows 桌面和命令行工具</strong></summary>

工作区要求 **Rust 1.100** 或更新版本。构建 Windows 桌面另需 **Git**、**Node.js 24**、**pnpm 10** 及 **Windows GNU x64** 工具链。在仓库根目录执行以下命令。

```sh
node apps/windows-cpui/prepare-sdk.mjs
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop
```

准备脚本会检出固定版本的 CPUI，应用本仓库补丁并校验结果。Web 构建产物供远程浏览器使用。Windows 桌面入口位于 `target/x86_64-pc-windows-gnu/release/arco-desktop.exe`。

制作 Windows 安装包时，在 Windows 上安装 **NSIS 3**，使用 **PowerShell 7** 直接打包。安装包、免安装版与校验文件会生成在 `target/windows-bundle`。

```powershell
./apps/windows-cpui/installer/package.ps1 -Executable target/x86_64-pc-windows-gnu/release/arco-desktop.exe -MakeNsis "${env:ProgramFiles(x86)}/NSIS/makensis.exe"
```

只需命令行工具时，准备好 Web 资源后单独构建即可。

```sh
cargo build --locked --release -p arco-cli --features claude,codex,acp,antigravity-store
```

将生成的 `arco` 加入 `PATH` 后，即可运行 `arco agents` 查看工具、`arco threads` 查看会话，或通过 `arco serve --open` 启动本地浏览器界面。

</details>

<p>
  <a href="../../docs/ARCHITECTURE.md">架构说明</a> &nbsp;·&nbsp;
  <a href="../../docs/desktop.md">桌面构建与打包</a> &nbsp;·&nbsp;
  <a href="../../docs/ACCEPTANCE.md">验收清单</a> &nbsp;·&nbsp;
  <a href="../../CONTRIBUTING.md">贡献指南</a> &nbsp;·&nbsp;
  <a href="../../SECURITY.md">安全报告</a>
</p>

遇到问题时，请在 [Issues](https://github.com/PPBOND/arco/issues) 中写明 Arco 版本、Windows 版本、所用编程工具及最短复现步骤。附上截图或日志前，请务必遮蔽密钥、账户与私有代码。

---

## 致谢

- **[CPUI](https://github.com/DEEIX-AI/cpui)** — 感谢 [Chenyme](https://github.com/chenyme) 和 [DEEIX AI](https://deeix.com) 提供 Rust 原生界面框架。Arco 使用 CPUI 绘制 Windows 桌面，并为动态 GIF、长文档排版与选区交互维护了[配套补丁](../../third_party/cpui/README.md)。
- **[Winc](https://github.com/DEEIX-AI/Winc)** — CPUI 的渲染层源自 Winc。感谢作者开放这部分实现，相关版权信息见 [CPUI NOTICE](../../third_party/cpui/NOTICE)。
- **[T3 Code](https://github.com/pingdotgg/t3code)** — 感谢其会话交互设计与开放的界面组件。Web 客户端使用的组件与许可列在[第三方声明](../../apps/web/THIRD_PARTY_NOTICES.md)中。
- **[Agent Client Protocol](https://agentclientprotocol.com)** — 感谢协议作者与各工具适配器维护者，让不同的编程助手可以通过统一接口协作。

也感谢每一位提交复现步骤、对照截图和性能记录的用户——一次能稳定复现的卡顿，往往就是下一次改进的起点。

---

<p align="center">
  <sub>
    Arco 采用 <a href="../../LICENSE">MIT 许可证</a>。CPUI 及相关渲染组件遵循 <a href="../../third_party/cpui/LICENSE">Apache License 2.0</a> 及相应的 <a href="../../third_party/cpui/NOTICE">版权声明</a>。
  </sub>
</p>
