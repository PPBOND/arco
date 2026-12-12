<p align="center">
  <img src="../../apps/desktop/icon.svg" width="76" alt="Arco">
</p>

<h1 align="center">Arco</h1>

<p align="center">在一个 Windows 窗口里，接着用 Codex、Claude Code 和 Antigravity 写代码。</p>

<p align="center">
  <a href="https://github.com/PPBOND/arco/releases/latest"><strong>下载 Windows x64 版</strong></a> ·
  <a href="#第一次使用">第一次使用</a> ·
  <a href="#常见问题">常见问题</a> ·
  <a href="https://github.com/PPBOND/arco/issues">反馈问题</a>
</p>

昨天在终端里让 Codex 排查了一个问题，今天想接着改？打开 Arco，在左侧找到项目和那次对话，就能继续聊。忘了在哪个项目里讨论过某个函数，也可以直接搜函数名。

Arco 连接电脑上已经安装的编程工具。登录、模型和用量由各家工具管理。你可以边聊边看文件、检查 Git 改动，遇到需要授权的操作时，再决定是否允许。

Windows 桌面窗口由 **CPUI** 直接绘制，无需安装 WebView2。用手机或其他电脑远程连接时，才会在浏览器里打开网页版。

## 下载和安装

到 [最新发布页](https://github.com/PPBOND/arco/releases/latest) 下载 **Windows x64** 版。通常只需要第一个文件。

| 你想做什么 | 选择哪个文件 |
| --- | --- |
| 安装到当前 Windows 账户 | 文件名以 `-setup.exe` 结尾的安装包 |
| 先试用，不走安装流程 | 文件名以 `-windows-x64.exe` 结尾的独立程序 |

`latest.json` 和 `.sig` 供应用更新使用，无需手动下载。需要核对文件时，在 PowerShell 中运行 `Get-FileHash 文件名.exe`，把结果与发布页的 `SHA256SUMS.txt` 对照。

**已经在用 0.5.50 或更早的版本？** 请先保存工作，退出旧版，手动安装一次 0.5.51 或更新版本。此后 Arco 启动时会自动检查更新。打开 **设置 → 关于**，点击 **安装并重启**。下载完成并通过签名验证后，Arco 会等你确认才重启。还有任务在跑时，可以先取消，等任务完成再更新。

## 第一次使用

1. **先让一个编程工具跑起来。** 例如，先在终端运行 `codex` 或 `claude` 并完成登录。已经能用就跳过这一步。
2. **打开 Arco，进入「设置 → 代理」。** 确认你要用的工具已被识别。如果装在自定义目录，选择它的可执行文件。
3. **点击左侧的「添加项目」。** 选择代码所在的文件夹，展开项目即可查看已有会话。也可以点击「新建会话」，选择工具后发送第一条消息。

第一次打开一个陌生项目时，可以先试试这句话。

> 帮我找出程序从哪里启动、配置从哪里读取，再列出最适合先看的三个文件。先别修改代码。

## 在同一个窗口里看代码

- **找回上下文。** 按项目浏览历史会话，搜索消息，展开工具记录，查看相关子会话。
- **检查改动。** 打开文件预览和 Git 差异对照，按行添加批注，查看文件历史和每一行最近的提交。
- **接着读长对话。** 先显示最近的消息，向上翻时再加载更早的内容。阅读旧消息时，可以用「跳到最新」回到正在生成的回答。
- **离开电脑时继续处理。** 在「设置 → 远程访问」中配对手机或另一台电脑的浏览器。电脑上的 Arco 需要保持运行。[查看连接和取消配对的方法](../../docs/remote.md)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../../docs/evidence/windows-cpui/native-050/chat-type-dark.png">
    <img src="../../docs/evidence/windows-cpui/native-050/chat-type-light.png" width="680" alt="Arco 的中文会话示例，展示标题、列表、行内代码和输入框">
  </picture>
</p>

## 常见问题

**安装 Arco 后，还需要单独安装 Codex 或 Claude Code 吗？**

需要。只装你打算使用的工具即可。Arco 不附带模型服务或订阅。除了上面提到的工具，还支持 Gemini CLI、Cursor、GitHub Copilot、OpenCode 和自定义 [ACP](https://agentclientprotocol.com) 代理。可用模型和权限选项取决于工具与账户。

**为什么看不到以前的会话？**

先核对项目文件夹是否一致，再到「设置 → 代理」检查可执行文件和账户。比如在不同终端里设置了不同的 `CODEX_HOME`，两边的本地历史就可能不同。不要为了刷新列表删除原来的会话目录。

**数据存在哪里？**

Arco 默认把自己的设置和索引放在 `%USERPROFILE%\.arco`，可用 `ARCO_HOME` 指定其他位置。各编程工具继续管理自己的历史和登录信息。远程访问默认关闭。

**Windows 为什么还会显示发布者提示？**

应用内更新会验证安装包的签名。当前下载文件还没有 Windows Authenticode 代码签名。请从本仓库的发布页下载，并核对校验值。

## 开发与反馈

遇到问题时，欢迎[提交 Issue](https://github.com/PPBOND/arco/issues/new/choose)。请附上 Arco 版本、Windows 版本、使用的编程工具，以及出错前的操作。截图和日志请先隐藏账户、密钥和私有代码。

- [Windows 原生界面的构建方法](../../apps/windows-cpui/README.md) · [架构说明](../../docs/ARCHITECTURE.md) · [通信协议](../../docs/API.md)
- [Windows 渲染与性能测试](../../docs/evidence/windows-cpui/native-050/README.md) · [安全与数据边界](../../SECURITY.md) · [贡献指南](../../CONTRIBUTING.md)

Arco 基于 [Verre](https://github.com/EveningStudy/verre) 开发，Windows 客户端使用 [CPUI](https://github.com/DEEIX-AI/cpui)，部分交互设计参考了 [T3 Code](https://github.com/pingdotgg/t3code)。项目采用 [MIT 许可证](../../LICENSE)。另见 [CPUI 许可说明](../../third_party/cpui/README.md) 和 [Web 客户端第三方声明](../../apps/web/THIRD_PARTY_NOTICES.md)。

[English](../../docs/readme/README.en.md) · [繁體中文](../../docs/readme/README.zh-Hant.md) · [日本語](../../docs/readme/README.ja.md) · [한국어](../../docs/readme/README.ko.md) · [Español](../../docs/readme/README.es.md) · [Deutsch](../../docs/readme/README.de.md) · [Français](../../docs/readme/README.fr.md)
