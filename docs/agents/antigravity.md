# Antigravity

## How Arco connects

Arco starts the installed, unmodified Antigravity CLI with `agy acp` over stdio in the project directory. The agent, its tools, its sign-in and its settings are Antigravity's own. Arco forwards what the user typed and renders what comes back. It offers Arco's [Computer Use tools](../ARCHITECTURE.md#computer-use) and supplies the local Hindsight MCP connector only when the user enables that connector for this account. It adds no system prompt or replayed history and never reads or stores Antigravity credentials.

Settings → Agents can add further accounts from version 1.5.16. Each has a `.gemini` folder of its own, which `agy acp --gemini-dir` takes, and keeps its sign-in in a file there instead of the system's keychain. Signing out of an added account deletes that file and leaves the first account alone. The policy below applies to every account.

This is the integration Google documents for ACP clients ("Any ACP client can launch Antigravity CLI", <https://antigravity.google/docs/ide/extensions/acp/>) and the same path Zed, JetBrains IDEs and T3 Code use.

ACP carries no account quota. Since Antigravity CLI 1.5.22, Arco reads it with the CLI's own `agy usage --json`, which queries the account without starting a conversation or spending quota. Arco runs it when it detects agents and again at most every 30 seconds after a turn ends. A manual refresh in the usage dashboard or agent settings queries quota again even within those 30 seconds. Each model group's 5-hour and weekly buckets appear as limits such as `Gemini Models (5h)`.

The quota card shows the signed-in plan name when Antigravity includes it in ACP account metadata. It shows the reported Ultra variant when the tier ID identifies it.

## Workflows and delegation

The [Google Antigravity FAQ](https://antigravity.google/docs/faq/) (checked 2026-12-31)
allows calling the unmodified harness as a tool or subagent through supported
interfaces, including ACP. This supersedes the earlier guidance that prompted
Arco to exclude Antigravity from workflows. Use the installed runtime and its
own sign-in. Do not extract credentials, share entitlements or expose the
harness as a raw inference proxy.

- Fixed workflows, team roles and custom steps can use the same registered
  Antigravity accounts as interactive chats. A fixed step with no explicit
  permission mode keeps the native default. It does not opt into Turbo.
- Team launches still preview the effective account and access. Unknown
  permissions and plan mode require confirmation. Arco checks settings before
  writing a task and keeps child tools disabled in team steps.
- Outside team runs, users can turn child sessions off globally or per conversation.
  The models available over ACP depend on the signed-in account and the runtime.
