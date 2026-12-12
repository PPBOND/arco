<p align="center">
  <img src="../../docs/images/arco/arco.svg" width="100%" alt="Arco">
</p>

<h1 align="center">Arco · Windows 原生 AI 编程工作台</h1>

<p align="center">
  <strong>接着终端里的对话写代码，在同一个窗口里审阅每一行改动。</strong>
</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><strong>下载 Windows x64 版</strong></a>　·　
  <a href="#快速上手">快速上手</a>　·　
  <a href="#支持的编程工具">支持的工具</a>　·　
  <a href="#在手机上继续">手机配对</a>　·　
  <a href="#性能实测">性能实测</a>　·　
  <a href="https://github.com/PPBOND/arco/issues">反馈问题</a>
</p>

<p align="center">
  <strong>简体中文</strong> · <a href="../../docs/readme/README.en.md">English</a> · <a href="../../docs/readme/README.zh-Hant.md">繁體中文</a> · <a href="../../docs/readme/README.ja.md">日本語</a> · <a href="../../docs/readme/README.ko.md">한국어</a> · <a href="../../docs/readme/README.es.md">Español</a> · <a href="../../docs/readme/README.de.md">Deutsch</a> · <a href="../../docs/readme/README.fr.md">Français</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/arco/atlas-dark.png">
  <img src="../../docs/images/arco/atlas-light.png" width="100%" alt="Arco 1.0 在 Atlas 项目中打开 Codex 会话，左侧按项目排列不同工具的历史，右侧显示中文回答和 Rust 代码">
</picture>

昨天让 Codex 排查的卡顿，今天想换个思路再看一遍。你记得讨论过“目录索引”，却想不起当时开了哪个终端。打开 Arco，搜这四个字，找到原来的对话，再把它和今天的 Git 改动并排打开。

Arco 把 **Codex、Claude Code 和 20 种 ACP 工具**的会话按项目放在一起。它直接启动你电脑上的编程工具，沿用原来的登录、模型、技能和项目配置。Windows 桌面使用 **Rust 和 CPUI** 原生绘制。手机和其他电脑配对后，可以通过浏览器连接同一个 Rust 核心，继续桌面上的会话。

| 找回上下文 | 并行开发 | 审阅与交付 |
| --- | --- | --- |
| 跨项目搜索消息，沿着工具记录追到子会话 | 给不同任务选择独立的 Git 工作树，分别跟进进度 | 并排阅读代码和回答，按行批注，追溯提交与作者 |

## 快速上手

### 选择 Windows x64 版本

| 下载 | 适合谁 |
| --- | --- |
| **[安装版 · v1.0.0](https://github.com/PPBOND/arco/releases/download/v1.0.0/Arco-1.0.0-windows-x64-setup.exe)** | 日常使用。安装到当前 Windows 账户，之后可以在应用内更新。 |
| [独立运行版 · v1.0.0](https://github.com/PPBOND/arco/releases/download/v1.0.0/Arco-1.0.0-windows-x64.exe) | 想先试一试。下载后直接运行，设置和索引仍会保存在本机。 |
| [所有版本与校验文件](https://github.com/PPBOND/arco/releases) | 查阅更新说明、下载其他版本或核对文件摘要。 |

> [!IMPORTANT]
> **从 0.5.50 或更早版本升级**，请先保存工作并退出旧版，手动安装一次 1.0.0。之后 Arco 启动时会自动检查更新。在「设置 → 关于」选择「安装并重启」，下载并验证通过后，**由你确认是否安装**。

### 打开第一个项目

1. **选一个熟悉的工具。** 在终端里运行 `codex`、`claude` 或其他已支持的命令，完成登录。已经能用就直接打开 Arco。
2. **检查工具是否就绪。** 进入「设置 → 代理」。如果程序装在自定义位置，在这里指定可执行文件。
3. **添加代码目录。** 点击侧栏的「添加项目」，选择仓库所在的文件夹。展开项目，继续已有对话，或新建会话并选择工具。

第一次接手陌生仓库，可以从这个问题开始。

> 请沿着一次真实请求，从程序入口追到数据落盘的位置。列出途经的文件和函数，指出现有测试覆盖了哪一段。先别改代码。

## 一次完整的代码审阅

以下示例使用 **Atlas**，一个虚构的文件搜索项目。图中的对话、代码和测试场景均为演示内容，由 [Arco 1.0 的 Windows 原生渲染器](../../apps/windows-cpui/src/render_tests.rs) 生成。页面会随浏览器的深浅色偏好切换截图。

### 先找出容易漏掉的情况

开发者把目录扫描移到了后台，输入时的卡顿消失了。审阅时再追问一句，问题就具体了。

> 如果先搜 `main`，紧接着搜 `main.rs`，第一次搜索最后才返回，界面会显示哪一份结果？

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

Arco 按原样转发你发送的内容，不额外插入系统提示词、工具或 MCP 服务。项目规则和技能仍由所选工具加载。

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
    <td valign="middle">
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

**打开一段有 3 万条消息的会话，需要等多久？** 先把“打开”拆成两步。核心先返回最近一页，再由桌面完成排版和绘制。两步分别测量，才能看出时间花在哪里。

### 1.0.0 的历史读取速度

Windows x64，Intel i7-11800H，限制为 4 个逻辑处理器。两个版本在同一台机器上交替运行，使用同一组 512 条模拟会话。下表每项各取 24 个样本，单位为毫秒，越低越好。

| 本机核心请求 | 0.5.50 中位数 | 1.0.0 中位数 | 1.0.0 P95 |
| --- | ---: | ---: | ---: |
| 打开 3,000 条消息的会话 | 2.42 | **2.18** | 3.02 |
| 打开 30,000 条消息的会话 | 5.75 | **5.07** | 7.14 |
| 向前再读 200 条消息 | 7.05 | **6.78** | 8.77 |
| 按正文搜索会话 | 1.19 | **1.12** | 1.73 |
| 列出 100 条会话 | 2.66 | **2.55** | 3.79 |

打开会话这一项测的是预热后读取最近 200 条记录，终端长输出按需展开。**5.07 毫秒只计本机核心请求**，不含程序启动、屏幕绘制和模型响应。P95 表示约 95% 的样本在该时间内完成。

35 项指标中有 7 项中位数上升。并发读取历史时，心跳请求从 0.80 升到 1.02 毫秒，模拟流式回复的首段文字从 15.12 升到 17.07 毫秒。后者每版只有两次观测，仍需更多样本判断趋势。

[全部 35 项结果](../../docs/performance/windows-1.0.0.json)　·　[复测方法](../../docs/performance.md)　·　[测试脚本](../../scripts/bench/core.mjs)

<details>
<summary><strong>查看原生渲染和索引优化的历史对照</strong></summary>

### 一帧会话需要多久

以下数据来自 **0.5.49 和 0.5.50** 的 Windows 离屏渲染对照。测试在 1,440 × 900 的窗口里加载 3,000 条消息，记录 4 个逻辑处理器下的布局与绘制耗时。

| 场景 | 0.5.49 帧耗时 P95 | 0.5.50 帧耗时 P95 | 降幅 |
| --- | ---: | ---: | ---: |
| 流式输出 | 4.46 ms | 3.08 ms | 30.8% |
| 向上滚动 | 5.44 ms | 4.35 ms | 20.0% |
| 向下滚动 | 4.58 ms | 3.89 ms | 15.0% |

滚动时复用未变化的区域，需要确认旧像素没有残留。测试向两个窗口输入相同事件，其中一个每帧完整重绘，另一个只重绘变化区域。144 对画面逐像素一致。

### 为什么要合并索引查询

逐个会话查询起止时间，在缺少对应索引的数据库中可能反复扫描同一张表。合并后，一次分组查询就能取回一批会话的结果。在 1,024 条会话的内存 SQLite 样例里，无索引时这一步的中位数从 188.18 降到 3.98 毫秒，有索引时从 3.62 降到 2.57 毫秒。这组结果只覆盖查询本身。

[渲染测试和逐帧核对](../../docs/evidence/windows-cpui/native-050/README.md)　·　[帧耗时记录](../../docs/evidence/windows-cpui/native-050/frames.json)　·　[查询计划与原始计时](../../docs/evidence/windows-cpui/native-050/sql.json)

</details>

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

Arco 默认将设置、索引等应用数据放在 `~/.arco`，可用 `ARCO_HOME` 指定其他目录。读取历史时，Arco 以只读方式访问工具的原生数据库。发送消息后，所选工具会按它自己的配置连接模型服务并记录会话。打开远程访问后，已配对设备也能浏览授权范围内的内容。

</details>

<details>
<summary><strong>如何核对下载文件？为什么 Windows 仍会提示发布者未知？</strong></summary>

在下载目录打开 PowerShell，运行下面的命令，和发布页的 [SHA256SUMS.txt](https://github.com/PPBOND/arco/releases/download/v1.0.0/SHA256SUMS.txt) 对照。

```powershell
Get-FileHash -Algorithm SHA256 .\Arco-1.0.0-windows-x64-setup.exe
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

准备 Git、Node.js 24、pnpm 10、Rust 1.99 或更新版本及 Windows GNU x64 工具链。在仓库根目录执行以下命令。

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
