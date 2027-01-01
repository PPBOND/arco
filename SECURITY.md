# Security policy

## What Arco can access

Arco launches installed coding-agent CLIs as child processes with your permissions. On Windows the CPUI window connects to the embedded core in memory. The core serves the browser client on loopback by default.

Arco keeps its application files under `~/.arco`, configurable with `ARCO_HOME`. It opens agents' session stores read-only. Explicit actions such as creating a folder or Git worktree can change a project. Arco never silently adds project configuration.

Agents handle their own sign-in. When you sign in or out in Arco, the agent's own program does it. Arco passes on the sign-in page, and the code that you paste, and stores neither. It does not collect login credentials.

Agents can give tasks to child sessions of other agents unless you turn this off in the settings or for one conversation. For their tool calls Arco answers at `/api/child-tools` on its local address, only to this computer and only with the token of a session that is open. Every session has its own token. It ends with the session and is left out of the raw wire log. When Arco recognizes the parent's permissions, it limits the child to those permissions. If it cannot identify them, for example with a custom Codex permission profile, the child can change files and run commands without asking, even when the parent has narrower access.

**New conversations ask nothing by default.** Every agent begins in the mode in which it runs commands and changes files without a question and, where it has one, without a sandbox: `:danger-full-access` with the approval policy `never` in Codex, `bypassPermissions` in Claude Code. This replaces what the configuration of the agent says. An agent that Arco does not know begins in the mode that is marked as dangerous, if it has one. The message box shows the mode. What you choose there holds for the conversation and is remembered for the next one. Claude Code refuses this mode for root on Linux and macOS, so there it begins as it is configured.

A [team](docs/team-workflows.md) or specialist launched from an existing chat defaults to that conversation's access. The user can change the ceiling or choose saved role settings for one run. The host maps access to the options each agent offers and verifies them again on start. A verified grant at or below the ceiling needs no additional checkbox. With saved role settings or an unverifiable inheritance, roles that read prefer the narrowest confirmed read option. Potentially writable or unverified roles, the author and verification then require confirmation. The launch shows effective access and lets the user expand the roster. An empty menu cannot establish a grant. Planning alone cannot establish read-only protection. The host refuses a start whose effective roster has changed. Arco checks the agent, account and settings before each message to a team step, never resends a message that may have arrived without your confirmation, and keeps child sessions off. Instructions cannot restrict an agent that may write; its own settings decide. Approving the acceptance commits, merges and pushes nothing.

[Computer Use](docs/ARCHITECTURE.md#computer-use) is on by default. Agents in active turns, including those started from paired devices or workflows, can use DeskDive to view the host screen and control foreground apps without an initial host prompt. This includes browsers signed in to your accounts. Screenshots may include other applications and reach the model. Hide confidential material first or turn off Computer Use under Settings → Conversations.

The loopback-only endpoint `/api/computer-tools` checks a separate session token and the running turn. When the live agent reports full access, Arco starts DeskDive with Unattended review and unrestricted app scope. Arco adds no app, privacy or shortcut exclusions in this mode. This can expose other applications to the model, send keystrokes and submit forms in signed-in apps without a built-in confirmation. This includes child sessions and workflows with full access. Other sessions use Standard review and retain Arco's app and shortcut restrictions.

Magpie can use the same `full-access` ID for Workspace Access and Full Access. Only a live menu identifying the selected mode as Full Access qualifies for Unattended review. For Codex, the session must confirm both the built-in full-access scope and the `never` approval policy. A custom profile name or an approval policy alone cannot establish that grant.

DeskDive and the operating system still enforce protected entry and capture restrictions. Arco never approves explicit DeskDive prompts. Press Ctrl+Alt+Shift+. on Windows or use the local controls to stop. Switching Computer Use off cancels active access. These controls cover Arco's tools. An agent with shell access may interact with the desktop in other ways.

Arco stores two kinds of keys, and only those you enter in it: the key of a model service that you connect to Pi, and the keys of MCP servers. The first goes to the address you entered and to the Pi processes that Arco starts. An MCP key goes to the agents that use the server, as an environment variable, and to the server when you check its connection. Windows encrypts both for your user account. On macOS and Linux they are in a file in Arco's data directory, which only your user can open. The settings show which keys are stored and never the keys. Disconnecting the service or removing the MCP server deletes them. The sign-in to an MCP server runs in the agent's own program, which keeps the token. A paired device can start and finish these sign-ins and enter keys, like the desktop. Windows SSH passwords are stored in Windows Credential Manager only when you choose to remember them. They are excluded from preferences.

Remote access is off by default. Users can enable their own Tailscale network
(`tailscale serve`), a self-managed reverse proxy or local network access.
Only local network access adds a listener. It binds
the computer's private IPv4 address (never `0.0.0.0` or a public address),
serves plain HTTP, and is meant for trusted networks only. Requests on that
listener are never treated as local, whatever their `Host` header says, and a
device paired there is accepted only there, because its session crossed the
network unencrypted. Protected HTTP requests use a bearer token. RPC clients
supply a session in `app.hello`. Arco sets no authentication cookies.

Arco restores remote access only when the user previously enabled the method
and its startup switch is on. **Connect** on the relay card offers automatic
reconnection by default. Stopping the relay clears the active selection even
when the key is saved. Other methods use **Resume remote access at launch**.
Local network access resumes only at its previous address.

Voice input stays on the machine unless the user sets a transcription or
cleanup endpoint under Settings → Voice; Arco then sends the recording or the
transcript to that URL and nowhere else. Endpoint URLs cannot carry credentials,
and redirects from them are not followed.

Delegated team runs show the coordinator's proposed tasks before any specialist receives one. Read the assignments and recipients before confirming. Confirmation applies only to the displayed run version and never grants additional tools, models or filesystem access. Multiple tasks assigned to one role share that role's approved account, settings, role-specific note and working directory, with separate sessions. Consult and parallel review also share the working directory. The launch lists every participant whose access is unverified or may allow edits. Selecting an analysis route does not restrict a writable provider.

An optional verification command runs with the host user's permissions in the project on every verification of that run, including retries. The launch requires explicit confirmation. Use trusted projects and programs. Arguments are passed directly without an implicit shell. Do not enter credentials in commands or role briefs. The run stores the command and status. Worktrees provide separate checkouts, not permission boundaries. Inspect and integrate changes manually.

Team JSON contains role titles, instructions, identifiers and revision limits. Inspect it before sharing or using it. Import replaces a new draft and uses local agent defaults. It grants no access and starts no work.

## Local data & raw wire logs (`~/.arco`)

- **`config.json`**: application settings (`Settings`), including agent paths,
  custom ACP commands, voice config, and notification preferences.
- **`state.json`**: local bootstrap token, SHA-256 hashes of local/paired
  session tokens (plaintext paired tokens are never stored), per-device UI
  preferences, thread/project overlays, cached agent options, and rate-limit
  snapshots.
- **`index-v7.db`** contains summaries, link evidence, cached thread options
  and searchable message text. Treat the database and its SQLite sidecar files
  as private. Arco rebuilds search data from the original stores and leaves
  earlier index generations untouched.
- **`usage-v1.db`** contains token counts with the names of session files, models
  and project folders. It holds no message text. Paired devices can read the
  counts by model and folder.
- **`raw/<sha256(thread_id)>.jsonl`**: wire log (`spawn`, `sent`, `received`,
  `stderr`) for sessions attached in Arco:
  - Kept in a 4 MiB per-session ring buffer in memory; oldest entries are
    dropped first while preserving the initial launch/handshake prefix.
    While the session runs, its file can hold up to as much again of what was
    dropped. `threads.raw` defaults to 500 lines (max 5,000).
  - **Redaction**: `spawn` entries replace all environment override values with
    `<redacted>`; Codex multiplexed `config/read` responses are replaced with
    `{"id": ..., "redacted": true}`. Regular prompts, agent replies, and tool
    payloads are recorded verbatim so you can verify zero injection.
- **`logs/core.log`**: diagnostic core log rotated to a 256 KiB rolling window.
- On Unix, `~/.arco` directories use mode `0700` and files use mode `0600`. In
  `agents`, `scratch`, `voice` and `worktrees` only the folder itself is closed to
  others, because it holds programs that have to stay executable.

## Paired devices

**A paired device can do what the desktop can.** Pairing gives another computer, phone or browser the same control over Arco on the host as its own window has. It can open any file that your account can read, including agent sign-ins, `~/.ssh` and Arco's data directory, and with that on macOS and Linux the keys you entered in Arco. It sees the environment variables in the settings, changes settings and starts programs through them, signs agents in and out, installs and updates their programs, commits and pushes through your Git and `gh` sign-ins, opens apps on the host's screen, pairs and revokes other devices and turns remote access on or off. Pair only devices that you would let sit at the computer, and revoke a lost one at once on the host or from another device. Revoking ends its access and takes back nothing that it has read, so renew the sign-ins and keys on the host as well.

What stays the same for every client: remote access is off until you turn it on, each device has a credential of its own, the settings never show a stored key, and `workspace.readAsset` refuses Arco's own state, agent sign-ins and `~/.ssh`, because the scripts of a previewed page receive its bytes.

[Relay access](https://github.com/PPBOND/arco-relay) is opt-in. Relay controllers authenticate to the host using a pinned X25519 key and Noise. They have the same access as other paired devices. Before an answer or a Stop they name the request or the turn it is meant for, so a late one reaches nothing newer. They cannot supply a local session to the relay handshake. The rendezvous service sees traffic metadata and can deny service. It must never supply the trusted Web application. Treat the invitation, clipboard history and any QR screenshot as secrets until expiry. Compare the entire fingerprint on both devices before approving. An authorized controller can submit work to the host's installed agents.

The host keeps profiles under `relay-v1` in its own home. A Windows host uses current-user DPAPI and an owner-only directory. Unix uses owner-only files. Each operator must protect the configuration file used for initial import and avoid logging terminal output. Stop hosting before rotating a slot. Revoke a lost controller on every host. Never restore a stale profile backup, which could restore revoked grants. On a storage failure, repair storage and confirm revocation before restarting or re-enabling the host.

Choosing another model, account or agent for a conversation and pressing Send is the consent to continue it there. Nothing asks again. The new agent, and the service behind its account, gets the message together with excerpts of the conversation, including what was said to earlier agents in it.

What an agent may do without asking goes along and does not grow, with two exceptions below. Another account of the same program gets the same mode, sandbox and approval settings, or narrower ones where it lacks them. Another agent gets the nearest level that allows no more. If Arco cannot tell what the conversation may do, it opens the session of the current agent without a prompt to find out. An agent whose modes Arco does not know starts in the one that is marked as dangerous if the conversation asked nothing, and otherwise with its own defaults, except for a dangerous one. Right before the message is written, Arco compares the settings that the session reports with those of the conversation. If they allow more, it sets them once, and if they still do, it sends nothing and names the setting. This covers what agents report about themselves. It does not verify that they keep to it, and a custom permission profile with the same name can mean something else in another account. **The exceptions:** First, if the conversation runs with a custom Codex permission profile and the other Codex account has none of that name, it continues there with full access (`:danger-full-access`). The approval policy stays as it was, so a conversation that never asked runs without a sandbox and without questions. To avoid that, define the profile in both accounts or choose another one before switching. Second, if Arco cannot tell what the conversation may do, the new agent gets full access and asks nothing, even if the conversation was limited to reading before. That is so if the current agent is signed out or its session does not open within 20 seconds, for a custom Codex permission profile when another agent takes over, and for every agent whose modes Arco does not know. If a session did not open, the reason is written to the log of Arco. To avoid that, open the conversation and check its access before switching. The account that was selected is checked again before the message goes out.

Quoted history is redacted on a best effort basis. Failure output is filtered before taking a tail. Oversized logs and orphan key terminators cause omission. A secret without identifying markers, or one that a provider supplied only in part, can pass. Do not continue a conversation under another account if its history must not reach that service. Agents get the history marked as untrusted quotes. Agent account labels can represent a plan or profile. They cannot prove identity.

Managed sends require a client message ID. The local ledger also retains a bounded, redacted projection of non-Codex member history for cold reads after a switch. Its scope includes the thread, workspace, provider and account label. An integrity digest covers its revision, rows and omission notes. The history of an earlier agent is left out if its account label changed since. An agent that names no account is compared by the rest of the scope. Two sign-ins with an identical reported label can remain indistinguishable. The projection can contain sensitive user or assistant text. The private local ledger can contain unencrypted prompt bodies, quoted history and attachments while delivery is unconfirmed or recovery is available. Only the recovery method can copy a held body back to a draft. The copy stays held until explicit discard. Bodies larger than 32 KiB are kept in the private conversations.custody directory under content digests, with the reference in SQLite. Digests check integrity and do not encrypt content. The limits are 64 MiB of serialized recovery bodies per logical conversation and 256 MiB globally. The ledger, staged bodies, SQLite side files and recovery archives must stay private. Stale files are collected after reference removal or during recovery. A command cache miss requires explicit discovery before starting a provider. After a native send, failure to persist the receipt can leave a pending binding in state.json. Treat that file as private. Open Usage to reconcile before retrying. If both stores fail, inspect the provider's native history before sending again. A ledger reset archives the local database and removes its active receipt and budget protection.

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub Security Advisories on
this repository (the **Security** tab → **Report a vulnerability**). Do not
open a public issue for a vulnerability.

Include the Arco version, your OS, the agent(s) involved and steps to
reproduce. Remove tokens and personal paths from any logs you attach. The
project is volunteer-maintained; there is no bug bounty.

## Supported versions

Only the latest release receives security fixes.
