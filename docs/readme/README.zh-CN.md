<p align="center">
  <img src="../../docs/images/arco/arco.svg" width="100%" alt="Arco · Native Windows · Rust">
</p>

<h1 align="center">纯 Rust · 极速 · 纯净</h1>

<p align="center">Windows 原生 AI 编程工作台，直接调用你已登录的 Codex、Claude Code 和 ACP 工具。</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><img src="../../docs/images/arco/download.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;<strong>下载&nbsp;x64</strong></a>&ensp;
  <a href="#快速上手"><img src="../../docs/images/arco/book.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;上手指南</a>&ensp;
  <a href="#性能实测"><img src="../../docs/images/arco/meter.svg" width="17" height="17" alt="" align="absmiddle">&nbsp;性能实测</a>
</p>

<p align="center">
  <strong>简体中文</strong> &nbsp; <a href="../../docs/readme/README.en.md">English</a> &nbsp; <a href="../../docs/readme/README.zh-Hant.md">繁體中文</a> &nbsp; <a href="../../docs/readme/README.ja.md">日本語</a> &nbsp; <a href="../../docs/readme/README.ko.md">한국어</a> &nbsp; <a href="../../docs/readme/README.es.md">Español</a> &nbsp; <a href="../../docs/readme/README.de.md">Deutsch</a> &nbsp; <a href="../../docs/readme/README.fr.md">Français</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/atlas-dark.png">
  <img src="../../docs/images/arco/atlas-light.png" width="100%" alt="Arco 原生桌面按项目列出会话，右侧显示 Codex 对搜索卡顿的分析、Rust 代码和模型菜单">
</picture>

**原生桌面**　Windows 界面和会话核心都用 Rust 编写，在同一进程内运行。CPUI 直接绘制窗口，桌面无需 WebView。

**长对话也流畅**　打开会话先读最近一页，向上滚动再加载历史。1.1 开发版实测，在 3 万条记录的会话中向上滚动，离屏绘制每帧耗时中位数为 **2.66 ms**。 [性能实测](#性能实测)

**原样发送**　沿用工具自己的登录、配置和项目规则。Arco 不注入隐藏提示词，不私自添加工具或 MCP 服务。跨工具交接的内容由你预览、编辑和确认。

## 快速上手

1. **安装 Arco。** 从 [GitHub Releases](https://github.com/PPBOND/arco/releases/latest) 下载 `*-setup.exe`，为当前 Windows 账户安装。想直接运行，选 `*-windows-x64.exe`。运行前请[核对文件摘要](#常见问题)。
2. **接入你在用的工具。** 在终端完成 `codex`、`claude` 或[其他支持工具](#支持的编程工具)的登录。自定义安装路径可在「设置 → 代理」指定。
3. **打开一个项目。** 在侧栏选择代码目录，打开已有会话或新建对话。按 <kbd>Ctrl</kbd> + <kbd>K</kbd> 搜索消息正文。下次启动，Arco 会尝试恢复上次打开的会话。

> [!NOTE]
> 下文介绍 **1.1.0 开发版**。公开下载以发布页标注的版本为准。从 0.5.50 或更早版本升级，请先保存工作、退出旧版，再手动安装 1.0.0 或更新版本。

### 切换模型

假设 Codex 刚把目录扫描移到后台。你想让 Claude Code 检查并发问题，再让 Codex 补测试。三步都可以留在同一条时间线上。

| 你想做什么 | 在已有会话里怎么做 |
| --- | --- |
| **请另一个模型复查** | 点击输入框下方的模型名称，或输入 `@` 搜索。选中具体模型，核对工具和账户，写下这次的问题。 |
| **决定哪些内容交给它** | 跨工具时先预览交接内容，删改需要分享的目标、失败证据和近期原文。核对目标权限。跨账户传输需要明确授权。 |
| **继续追问或切回** | 发送成功后，后续消息默认交给选中的模型，无需重复输入 `@`。切回时优先恢复原生会话，按需补充中间的进展。 |

> **可以这样问**　如果先搜 `main`，紧接着搜 `main.rs`，第一次搜索最后才返回，界面会显示哪一份结果？

**交接会保留多少？** 同一工具支持原生换模型时沿用原会话。跨工具会选取与任务有关的历史，给目标模型留出回复和工作空间。交接内容和这次输入分开组织，正文保持原样。原始历史保留在各自的工具里。不同工具的能力和上下文容量各异，重要约束可以在预览中补充。

<details>
<summary><strong>正在运行、等待审批或发送失败时怎么办？</strong></summary>

运行中可以预约切换，当前轮次和待处理审批结束后再交接。写入前取消成功，这条消息就不会发出。已经开始写入时只能请求中断，消息可能已送达。

如果工具没有返回可靠回执，先在原生历史中核对。打开桌面端「用量」，确认接下来由哪个会话继续。确认去向不会重发原消息。若恢复目标模型失败，Arco 会拦住发送，保留草稿供你检查。

</details>

<details>
<summary><strong>怎样看用量、设置预警和暂停额度？</strong></summary>

点击输入框下方的「用量」，查看受管会话及各模型的输入、缓存、输出与推理用量。工具报告值、估算和预留分别显示。可以只看统计，也可以设置预警或暂停后续发送。

模型预算只覆盖受管会话。启用会话管理后，清空预算不会退出管理。服务商可能延迟上报，已经运行的请求仍可能继续消耗额度。预算不能保证账单硬封顶。

</details>

## 一次完整的代码审阅

下面用虚构的文件搜索项目 **Atlas** 演示。截图由 [Windows 原生渲染测试](../../apps/windows-cpui/src/render_tests.rs) 生成，随页面明暗模式切换。

### 先找出容易漏掉的情况

除了连续输入，还要试试在结果返回前清空搜索框、重命名文件。把每种操作和预期结果列在一起，方便逐条核对。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/review-dark.png">
  <img src="../../docs/images/arco/review-light.png" width="100%" alt="审阅会话以表格列出清空、重命名、连续输入三种情形，并给出防止旧查询覆盖新结果的代码">
</picture>

**边读边核对。** 回答里的代码、表格、公式和列表保留各自的排版。展开工具记录可以看执行过的命令与输出。工具提供子会话关联时，还能打开那次独立调查，回到主会话继续讨论。

### 把回答和实际改动放在一起

打开右侧的 Git 视图。回答说“只接受最新一次查询”，就去看这条判断究竟放在了哪里。下图里，旧结果会在修改 `self.results` 之前被拦住。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/diff-dark.png">
  <img src="../../docs/images/arco/diff-light.png" width="100%" alt="Atlas 的 Git 分栏审阅。左侧显示会话，中间查看 src/search.rs 的增删行，右侧列出工作树中的三个文件">
</picture>

| 下一步 | 在 Arco 里怎么做 |
| --- | --- |
| 让修改意见落到具体代码上 | 在文件或差异视图里按行添加批注，把问题和相关代码一起带回会话。 |
| 追查一行代码的来历 | 从文件历史或 Blame 找到对应提交，再到提交图查看前后改动。 |
| 对比两种实现 | 新建会话时选择另一个 Git 工作树。两份工作目录各自保留未提交的修改。 |
| 核对远端运行结果 | 在内置 SSH 终端中打开多个连接，分别查看不同环境的日志和命令输出。 |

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

## 支持的编程工具

如果你已经在终端里用它们工作，通常只需让 Arco 找到对应的程序。模型、上下文长度、权限模式、配额和历史恢复能力由工具及账户决定。**Arco 不附带模型订阅。**

| 工具 | 连接方式 | 你可以继续使用 |
| --- | --- | --- |
| [Codex](../../docs/agents/codex-notes.md) | `codex app-server` | 原有登录、模型提供方、`config.toml`、MCP 和可恢复的本地会话 |
| [Claude Code](../../docs/agents/claude-notes.md) | `claude -p` 与流式 JSON | `CLAUDE.md`、Hooks、技能、插件和 MCP |
| [Antigravity](../../docs/agents/antigravity.md) | `agy acp` | 本机登录、项目工具和 CLI 提供的配置项 |
| [其他 ACP 工具](../../docs/agents/acp-notes.md) | 内置启动命令或社区适配器 | 由各自实现提供的模型选择、工具调用和审批请求 |
| 自定义工具 | 「设置 → 代理 → 添加代理」 | 通过标准输入输出通信的 [ACP](https://agentclientprotocol.com) 命令及其启动参数 |

<details>
<summary><strong>查看全部 20 种 ACP 预设</strong></summary>

| A – C | C – G | G – K | K – Q |
| --- | --- | --- | --- |
| Amp | Cursor | GitHub Copilot | Kiro |
| Antigravity | DeepSeek Harness | Goose | Mistral Vibe |
| Auggie | Devin | Grok | OpenCode |
| Cline | Factory Droid | Kilo | Pi |
| CodeBuddy / WorkBuddy | Gemini CLI | Kimi Code | Qwen Code |

部分工具需要额外安装适配器，例如 `amp-acp` 和 `pi-acp`。先在终端完成该工具的登录与配置，再回到 Arco 检查连接。

</details>

### 一次会话里，哪些事由你决定

- **发送前**，选择运行目录、模型和可用的权限模式。语音转写会先出现在输入框里，你可以修改后再发送。
- **执行中**，展开工具记录，看清命令和输出。遇到审批请求，先核对目标文件与操作，再决定是否允许。可以把下一条要求放进发送队列。
- **完成后**，检查差异和用量，或搜索曾经讨论过的函数。需要排查协议问题时，可以查看原始通信记录，分享前请隐去敏感信息。

项目规则和技能由所选工具加载。打开模型菜单和输入 `/` 时优先使用本地缓存。首次获取某个工具的模型或命令时，可能需要启动对应程序。

## 为长时间阅读设计

一轮调查往往包含几百行输出。打开长会话时，Arco 先取最近的一页，往上翻再加载早期消息。读到一半可以停下来跨段选择文字，想继续追踪输出时再点「跳到最新」。

在「设置 → 外观」里，可以选 **10 套内置主题**、切换明暗模式、跟随系统，并调整字号与界面缩放。正文、行内代码和代码块各有自己的排版。中文段落与英文标识符混排时，标题、列表和表格沿用同一套间距。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/appearance-dark.png">
  <img src="../../docs/images/arco/appearance-light.png" width="100%" alt="Windows 外观设置中的浅色、深色、跟随系统选项以及十套主题预览">
</picture>

<details>
<summary><strong>消息旁的 tok/s 是怎么计算的？</strong></summary>

Arco 采用工具上报的输出 Token 数。若同一条回复提供多次累计计数，就用计数差除以两次观测的时间差。若只有整轮用量和可靠的起始值，则显示整轮平均速率。没有足够数据时，不用字符数推算。

工具执行、等待和计数上报时机会影响读数。不同统计口径不宜直接用来比较模型的推理速度。详见 [输出速率的计算与边界](../../docs/output-speed.md)。

</details>

## 在手机上继续

任务仍在电脑上运行。手机浏览器配对后，你可以查看输出、回答问题、处理审批，也能只读查看项目里的文件和改动。

<table>
  <tr>
    <td width="30%" align="center">
      <img src="../../docs/images/zh/phone.webp" alt="远程网页在手机上显示 Claude Code 的多选问题" width="245">
    </td>
    <td align="absmiddle">
      <h3>配对一台设备</h3>
      <p><strong>1　选择连接方式</strong><br>在电脑上打开「设置 → 远程访问」。同一可信网络可用局域网，跨网络可选 Tailscale Serve 或自有 HTTPS 反向代理。</p>
      <p><strong>2　用手机扫码</strong><br>启动服务并选择配对设备，在手机浏览器中完成连接。共用设备可以只保留当前标签页的会话。</p>
      <p><strong>3　回到原来的工作</strong><br>展开项目，打开正在运行的会话。添加项目、工具登录、修改设置和管理配对仍在主机上完成。</p>
      <p><a href="../../docs/remote.md">远程连接指南</a>　·　<a href="../../SECURITY.md">权限与数据边界</a></p>
    </td>
  </tr>
</table>

远程访问默认关闭。局域网模式使用明文 HTTP，只适合可信网络。离开电脑前请保持主机在线。需要关闭窗口继续运行时，在「设置 → 通用」中启用「关闭窗口后继续运行」。

<details>
<summary><strong>查看电脑端的远程访问设置</strong></summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/remote-dark.png">
  <img src="../../docs/images/arco/remote-light.png" width="100%" alt="电脑端远程访问设置，包括 Tailscale、局域网、HTTPS 反向代理和已配对设备">
</picture>

停止服务会断开当前连接。若一台手机不再使用，可以单独撤销它的配对。

</details>

## 性能实测

### Arco 与 Codex 桌面端首次启动

同一台 Windows 10 电脑上，两端各用全新配置启动 4 次。窗口出现后第 15–30 秒，Arco 进程树的**私有提交内存比 Codex 少 81.4%**。此时两端仍可能在检测工具或解包，数据只代表首次启动阶段。

| 指标 | Arco 1.1.0 开发版 | Codex 桌面端 26.1209.2770.0 |
| --- | ---: | ---: |
| 从启动到首个可见窗口 | 70.5 ms | 4,268.5 ms |
| 私有提交内存 | **173.3 MiB** | **930.6 MiB** |
| 工作集总和 | 325.2 MiB | 1,140.1 MiB |
| 前 30 秒观测到的最高私有提交内存 | 292.0 MiB | 1,000.6 MiB |
| 前 30 秒观测到的最高工作集总和 | 486.4 MiB | 1,236.7 MiB |
| CPU 占整机比例（估算） | 0.02% | 5.00% |
| 进程数 | 5 | 14 |
| 线程数 | 142 | 298 |
| 句柄数 | 1,366 | 5,110 |
| 应用文件大小 | 47.0 MiB | 1,697.6 MiB |

**怎么看内存？** 私有提交量是进程独占的已提交内存，其中一部分可能已换出。工作集反映当前驻留在物理内存中的页面，跨进程求和会重复计算共享页。两行不能相加。

<details>
<summary><strong>测试环境、统计方法与限制</strong></summary>

- 2026 年 12 月 13 日，Windows 10 x64，i7-11800H，16 个逻辑处理器，窗口 1536 × 824。每次从空目录启动，不登录、不开项目、不发送消息。窗口可见时可能仍在加载。
- 每秒统计新实例及其子进程，包含 Arco 启动的本机工具和 Codex 调用的本机 CXPalm 适配器。已有实例不计入。Codex 使用本机安装的 OpenAI.Codex 包，桌面入口为 `ChatGPT.exe`。
- 每轮取窗口出现后第 15–30 秒的中位数，CPU 按这段时间内的增量估算，短命进程可能漏计。最高值取窗口出现后 0–30 秒内的最大采样值。表中各项再取 4 轮中位数。文件大小单独统计一次，包含随应用分发的工具，另装的 CLI 和用户数据除外。
- 首次启动结果不能代表长期待机或会话阅读时的资源占用。

[复测方法与版本校验](../../docs/performance/windows-desktop-2026-12-13.md)　·　[逐秒采样数据](../../docs/performance/windows-desktop-2026-12-13.csv)

</details>

### 会话切换、滚动与 Markdown 实测

在两个真实桌面窗口中打开相同的回复，**单次滚轮操作后，两端的正文都在约 50 ms 后开始变化**（中位数）。切换已打开的会话时，Arco 的正文更早出现变化。这里测的是屏幕上的响应，包含应用处理、系统合成与采样等待。

| 操作 | Arco 1.1.0 开发版 | Codex 桌面端 26.1209.5187.0 |
| --- | ---: | ---: |
| 普通文本 · 切换到该会话 | 17.1 / 23.3 | 168.6 / 202.0 |
| 普通文本 · 向上滚动一格 | 49.9 / 51.2 | 50.4 / 67.9 |
| 普通文本 · 向下滚动一格 | 50.6 / 52.4 | 50.7 / 67.7 |
| 普通文本 · 连续滚动时画面变化间隔 | 16.6 / 20.7 | 17.0 / 31.8 |
| Markdown · 切换到该会话 | 16.8 / 37.8 | 220.2 / 267.9 |
| Markdown · 向上滚动一格 | 50.0 / 52.1 | 51.6 / 83.7 |
| Markdown · 向下滚动一格 | 50.0 / 51.4 | 51.4 / 70.2 |
| Markdown · 连续滚动时画面变化间隔 | 16.7 / 20.8 | 16.9 / 34.5 |

每格为**中位数 / P95**，单位为毫秒。切换和单次滚动从松开鼠标或发出滚轮事件计到正文区域首次变化，完整内容可能还在加载。连续滚动一项统计相邻两次画面变化的时间差。屏幕采样可能漏帧，几毫秒的差异不足以判断哪端更流畅。

#### 连续滚动时占用多少资源？

| 场景 | Arco 1.1.0 开发版 | Codex 桌面端 26.1209.5187.0 |
| --- | ---: | ---: |
| 普通文本 · CPU 占整机比例 | 1.03% | 3.78% |
| 普通文本 · 私有提交内存 | 23.99 MiB | 1,431.74 MiB |
| 普通文本 · 工作集总和 | 49.84 MiB | 1,742.78 MiB |
| Markdown · CPU 占整机比例 | 0.96% | 5.68% |
| Markdown · 私有提交内存 | 24.00 MiB | 1,501.56 MiB |
| Markdown · 工作集总和 | 49.90 MiB | 1,809.48 MiB |

每轮连续向上、向下各滚动 30 格。CPU 取 3.5 秒内的平均占比，内存取结束时的进程树总量，表中列出 4 轮中位数。阅读已有回复时，Arco 可以释放代理进程，Codex 进程树包含本机 CXPalm 适配器等辅助程序。两端的后台任务和工具配置会影响结果。

<details>
<summary><strong>两端如何使用相同的测试内容？</strong></summary>

在同一台电脑上将两个窗口都设为 1440 × 900，轮流置于前台。用本机回放服务生成两条独立会话，分别包含 144 段中英文和 24 节 Markdown。每节包含标题、嵌套列表、行内代码、表格、Rust 代码块与引用。两端保存的回复正文逐字一致，保留各自默认排版与滚动动画。

每端每种内容测 12 次会话切换、向上和向下各 20 次单格滚动、4 轮连续滚动。两次测试之间 Codex 安装包更新，因此首次启动和会话交互分别列出版本号。两端都没有测量模型推理时间。

[采样方法与内容模板](../../docs/performance/windows-interaction-2026-12-13.md)　·　[逐次响应和画面变化记录](../../docs/performance/windows-interaction-2026-12-13.json)

</details>

### 两个桌面端分别适合什么任务？

| 任务 | Arco | Codex 桌面端 |
| --- | --- | --- |
| 跨工具协作 | 在同一时间线切换 Codex、Claude Code 和 ACP 工具，交接前可编辑上下文 | 按[项目和对话](https://learn.chatgpt.com/docs/projects)组织 Codex 任务，可调用[插件和内置工具](https://learn.chatgpt.com/docs/features) |
| 审阅与并行开发 | 对照回答查看差异、逐行批注、追溯提交，用 Git 工作树隔离改动 | [审阅面板](https://learn.chatgpt.com/docs/projects)支持查看项目内多个仓库的改动，也可使用独立工作树 |
| 后台任务 | 在会话列表跟踪多个工具的运行状态、审批和未读结果 | 可将[定时任务](https://learn.chatgpt.com/docs/automations)安排在本地项目或独立工作树中运行 |
| 离开电脑后继续 | 用手机浏览器配对自己的电脑，查看输出、文件和审批 | 通过 [ChatGPT 移动端](https://learn.chatgpt.com/docs/mobile)连接电脑或使用云端，具体取决于账户和工作区设置 |

### Arco 会话窗口滚动与切换

在 **30,000 条记录**的模拟会话里，向上翻看历史时，每帧离屏绘制耗时的第 95 百分位数（P95）为 **4.54 ms**。会话混排了中英文、Markdown、代码块、图片和工具输出，记录数也包含工具调用和轮次结束标记。

| 每帧耗时 | 3,000 条中位数 | 3,000 条 P95 | 30,000 条中位数 | 30,000 条 P95 |
| --- | ---: | ---: | ---: | ---: |
| 向上滚动看历史 | 2.39 ms | 4.12 ms | 2.66 ms | 4.54 ms |
| 反向滚回新消息 | 2.15 ms | 3.88 ms | 2.23 ms | 4.10 ms |
| 跟随 Markdown 流式追加 | 0.97 ms | 3.82 ms | 0.76 ms | 2.58 ms |

<details>
<summary><strong>打开、切换、翻页和跳转要多久？</strong></summary>

| 每次操作的耗时中位数 | 3,000 条 | 30,000 条 |
| --- | ---: | ---: |
| 打开未缓存的会话，显示最近 50 条 | 13.24 ms | 11.47 ms |
| 切回已缓存的会话 | 4.02 ms | 3.17 ms |
| 上下翻页，直到画面稳定 | 6.12 ms | 6.43 ms |
| 跳到历史中段 | 14.90 ms | 5.97 ms |
| 回到最新消息 | 3.50 ms | 4.67 ms |

打开和切换直接使用模拟数据，不含磁盘读取和 RPC。每种规模分别测了 4 次未缓存打开、6 次缓存切换、200 次翻页和每种跳转各 5 次。跳转目标的内容不同，样本也少，不能据此判断更长的会话更快。

</details>

### Arco 的 Markdown 排版与滚动

把单条长回复拆成解析、首次绘制、来回滚动三个阶段。下表分别计时，首帧和滚动不包含独立的解析测试。

| 单条回复 | 解析中位数 | 首帧中位数 | 滚动每帧中位数 | 滚动每帧 P95 |
| --- | ---: | ---: | ---: | ---: |
| 144 行中文 | 0.15 ms | 5.45 ms | 1.22 ms | 2.52 ms |
| 144 行编号分节文档，含行内代码 | 0.77 ms | 3.54 ms | 1.90 ms | 3.64 ms |
| 144 行、3 列 Markdown 表格 | 0.37 ms | 4.35 ms | 1.97 ms | 3.44 ms |

标题、嵌套列表、引用、链接和 Rust 代码块也出现在上面的混合会话中。另有 24 项 Markdown 功能测试通过，覆盖代码折叠、表格布局、跨块复制和流式更新等行为。

**测试范围**　以上两项 Arco 专项测试使用 CPUI 离屏渲染，不能与前面的双端屏幕响应时间直接比较。测试在同一台 Windows 电脑上使用 4 个逻辑处理器，画布为 1440 × 900，缩放 125%。不含桌面合成、屏幕刷新和模型等待时间。

每种会话规模运行 5 轮，每轮向上、向下和流式追加各 200 帧。单条回复每组解析 16 次、重开 5 次，关闭动画后共记录 160 个滚动帧。[分项结果与复测参数](../../docs/performance/windows-conversation-2026-12-13.json)　·　[测试源码](../../apps/windows-cpui/src/conversation_perf_tests.rs)

## 常见问题

<details>
<summary><strong>终端能用的工具，为什么在桌面里找不到？</strong></summary>

桌面快捷方式和终端可能读取不同的环境变量。先在 PowerShell 里运行 `Get-Command codex` 或 `Get-Command claude`，确认实际运行的程序，再到「设置 → 代理」核对路径。若命令只在某个终端配置中生效，请指定可执行文件。

</details>

<details>
<summary><strong>原来的会话在哪里？多个账户会用错吗？</strong></summary>

先核对项目目录和工具使用的账户。以 Codex 为例，不同的 `CODEX_HOME` 可能各自保存一组历史。已配置多个目录时，Arco 按来源区分会话，恢复时沿用对应目录。不要通过删除原始会话来重建列表。部分工具只提供历史查看，能否续聊由工具决定。

</details>

<details>
<summary><strong>哪些数据留在本机？</strong></summary>

Arco 默认将设置、索引、草稿和受管会话的本地账本放在 `~/.arco`，可用 `ARCO_HOME` 指定其他目录。读取历史时，Arco 以只读方式访问工具的原生数据库。发送消息后，所选工具会按它自己的配置连接模型服务并记录会话。打开远程访问后，已配对设备也能浏览授权范围内的内容。

</details>

<details>
<summary><strong>如何核对下载文件？为什么 Windows 仍会提示发布者未知？</strong></summary>

在下载目录打开 PowerShell，运行下面的命令，和[对应版本发布页](https://github.com/PPBOND/arco/releases)的 `SHA256SUMS.txt` 对照。

```powershell
Get-FileHash -Algorithm SHA256 .\Arco-*-windows-x64-setup.exe
```

Arco 会使用内置公钥验证应用内更新的签名和版本。Windows 验证发布者使用另一套机制，当前安装包尚无 Authenticode 代码签名。发布页的 `latest.json` 和 `.sig` 供更新程序使用，手动安装时无需下载。

</details>

## 开发者指南

| 组件 | 职责 |
| --- | --- |
| [Windows 桌面](../../apps/windows-cpui/README.md) | CPUI 绘制会话、编辑框与文件视图，处理窗口、输入法和桌面交互 |
| [Rust 核心](../../crates/arco-core) | 调用编程工具，管理会话生命周期，读取历史并维护索引 |
| [通信协议](../../docs/API.md) | 定义桌面、浏览器与核心之间的请求和事件 |
| [远程 Web 客户端](../../apps/web) | 为配对设备提供浏览器界面，由核心提供静态资源 |
| [命令行工具](../../crates/arco-cli) | 独立启动服务、查询会话、检查工具状态 |

<details>
<summary><strong>从源码构建 Windows 桌面和命令行工具</strong></summary>

核心工作区要求 Rust 1.91 或更新版本。构建 Windows 桌面请准备 Git、Node.js 24、pnpm 10、Rust 1.99 或更新版本及 Windows GNU x64 工具链。在仓库根目录执行以下命令。

```sh
node apps/windows-cpui/prepare-sdk.mjs
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop
```

准备脚本会检出固定版本的 CPUI，应用本仓库的补丁并校验结果。Web 构建产物供远程浏览器使用。Windows 桌面入口为 `target/x86_64-pc-windows-gnu/release/arco-desktop.exe`。

制作 Windows 安装包时，在 Windows 上安装 NSIS 3，使用 PowerShell 7 直接打包。安装包、免安装版和校验文件会生成在 `target/windows-bundle`。

```powershell
./apps/windows-cpui/installer/package.ps1 -Executable target/x86_64-pc-windows-gnu/release/arco-desktop.exe -MakeNsis "${env:ProgramFiles(x86)}/NSIS/makensis.exe"
```

只需要命令行工具时，在准备好 Web 资源后单独构建。

```sh
cargo build --locked --release -p arco-cli --features claude,codex,acp,antigravity-store
```

把生成的 `arco` 加入 PATH 后，可以使用 `arco agents` 查看工具，使用 `arco threads` 查看会话，或通过 `arco serve --open` 启动本地浏览器界面。

</details>

[架构说明](../../docs/ARCHITECTURE.md) · [桌面构建与打包](../../docs/desktop.md) · [验收清单](../../docs/ACCEPTANCE.md)

[贡献指南](../../CONTRIBUTING.md) · [安全报告](../../SECURITY.md)

遇到问题时，请在 [Issues](https://github.com/PPBOND/arco/issues) 写明 Arco 版本、Windows 版本、所用编程工具和最短复现步骤。附上截图或日志前，请遮住密钥、账户和私有代码。

## 致谢

- **[CPUI](https://github.com/DEEIX-AI/cpui)**　感谢 [Chenyme](https://github.com/chenyme) 和 [DEEIX AI](https://deeix.com) 提供 Rust 原生界面框架。Arco 使用 CPUI 绘制 Windows 桌面，并为动态 GIF、长文档排版和选区交互维护了[配套补丁](../../third_party/cpui/README.md)。
- **[Winc](https://github.com/DEEIX-AI/Winc)**　CPUI 的渲染层源自 Winc。感谢作者开放这部分实现，相关版权信息见 [CPUI NOTICE](../../third_party/cpui/NOTICE)。
- **[T3 Code](https://github.com/pingdotgg/t3code)**　感谢其会话交互设计和开放的界面组件。Web 客户端使用的组件与许可列在[第三方声明](../../apps/web/THIRD_PARTY_NOTICES.md)中。
- **[Agent Client Protocol](https://agentclientprotocol.com)**　感谢协议作者和各工具适配器的维护者，让不同的编程助手可以通过统一接口协作。

也感谢每一位提交复现步骤、对照截图和性能记录的用户。一次能稳定复现的卡顿，往往就是下一次改进的起点。

---

Arco 采用 [MIT 许可证](../../LICENSE)。CPUI 及相关渲染组件遵循 [Apache License 2.0](../../third_party/cpui/LICENSE) 和相应的[版权声明](../../third_party/cpui/NOTICE)。
