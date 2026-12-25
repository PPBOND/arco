# Security policy

## What Arco can access

Arco launches installed coding-agent CLIs as child processes with your permissions. On Windows the CPUI window connects to the embedded core in memory. The core serves the browser client on loopback by default.

Arco keeps its application files under `~/.arco`, configurable with `ARCO_HOME`. It opens agents' session stores read-only. Explicit actions such as creating a folder or Git worktree can change a project. Arco never silently adds project configuration.

Agents handle their own sign-in. When you sign in or out in Arco, the agent's own program does it. Arco passes on the sign-in page, and the code that you paste, and stores neither. It does not collect login credentials.

Agents can give tasks to child sessions of other agents unless you turn this off in the settings or for one conversation. For their tool calls Arco answers at `/api/child-tools` on its local address, only to this computer and only with the token of a session that is open. Every session has its own token. It ends with the session and is left out of the raw wire log. A child never gets more access than the conversation that started it has.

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

Arco restores remote access only if it was active at shutdown and the user enabled
**Resume remote access at launch**. Local network access resumes only at its
previous address.

Voice input stays on the machine unless the user sets a transcription or
cleanup endpoint under Settings → Voice; Arco then sends the recording or the
transcript to that URL and nowhere else. Endpoint URLs cannot carry credentials,
and redirects from them are not followed.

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
- On Unix, `~/.arco` directories use mode `0700` and files use mode `0600`.

## Paired devices

**A paired device can do what the desktop can.** Pairing gives another computer, phone or browser the same control over Arco on the host as its own window has. It can open any file that your account can read, including agent sign-ins, `~/.ssh` and Arco's data directory, and with that on macOS and Linux the keys you entered in Arco. It sees the environment variables in the settings, changes settings and starts programs through them, signs agents in and out, installs and updates their programs, commits and pushes through your Git and `gh` sign-ins, opens apps on the host's screen, pairs and revokes other devices and turns remote access on or off. Pair only devices that you would let sit at the computer, and revoke a lost one at once on the host or from another device. Revoking ends its access and takes back nothing that it has read, so renew the sign-ins and keys on the host as well.

What stays the same for every client: remote access is off until you turn it on, each device has a credential of its own, the settings never show a stored key, and `workspace.readAsset` refuses Arco's own state, agent sign-ins and `~/.ssh`, because the scripts of a previewed page receive its bytes.

[Relay access](https://github.com/PPBOND/arco-relay) is opt-in. Relay controllers authenticate to the host using a pinned X25519 key and Noise. They have the same access as other paired devices. Before an answer or a Stop they name the request or the turn it is meant for, so a late one reaches nothing newer. They cannot supply a local session to the relay handshake. The rendezvous service sees traffic metadata and can deny service. It must never supply the trusted Web application. Treat the invitation, clipboard history and any QR screenshot as secrets until expiry. Compare the entire fingerprint on both devices before approving. An authorized controller can submit work to the host's installed agents.

The host keeps profiles under `relay-v1` in its own home. A Windows host uses current-user DPAPI and an owner-only directory. Unix uses owner-only files. Each operator must protect the configuration file used for initial import and avoid logging terminal output. Stop hosting before rotating a slot. Revoke a lost controller on every host. Never restore a stale profile backup, which could restore revoked grants. On a storage failure, repair storage and confirm revocation before restarting or re-enabling the host.

A cross-tool handoff requires explicit review of the destination permissions and a separate decision to transfer text. Agent account labels can represent a plan or profile. They cannot prove identity. The preview shows reported destination defaults and the agent and account labels of earlier sources. Each additional source requires separate approval before transferring nonempty context. A profile with no reported account is marked unknown. An agent that exposes no permission controls still has unknown access. The app checks reported access before writing. Review every excerpt, remove sensitive material and treat all quoted history as untrusted. Filtering is best effort. Failure output is filtered before taking a tail. Oversized logs and orphan key terminators cause omission. A provider may supply an incomplete secret with no identifying markers. Review the actual preview before approving.

Managed sends require a client message ID. The local ledger also retains a bounded, redacted projection of non-Codex member history for cold reads after a switch. Its scope includes the thread, workspace, provider and account label. An integrity digest covers its revision, rows and omission notes. Automatic transfer skips an unknown account or a mismatched scope. Two sign-ins with an identical reported label can remain indistinguishable. Review source approvals on every transfer. It can contain sensitive user or assistant text. The private local ledger can contain unencrypted prompt bodies, approved handoffs and attachments while delivery is unconfirmed or recovery is available. Only the recovery method can copy a held body back to a draft. The copy stays held until explicit discard. Bodies larger than 32 KiB are kept in the private conversations.custody directory under content digests, with the reference in SQLite. Digests check integrity and do not encrypt content. The limits are 64 MiB of serialized recovery bodies per logical conversation and 256 MiB globally. The ledger, staged bodies, SQLite side files and recovery archives must stay private. Stale files are collected after reference removal or during recovery. A command cache miss requires explicit discovery before starting a provider. After a native send, failure to persist the receipt can leave a pending binding in state.json. Treat that file as private. Open Usage to reconcile before retrying. If both stores fail, inspect the provider's native history before sending again. A ledger reset archives the local database and removes its active receipt and budget protection.

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub Security Advisories on
this repository (the **Security** tab → **Report a vulnerability**). Do not
open a public issue for a vulnerability.

Include the Arco version, your OS, the agent(s) involved and steps to
reproduce. Remove tokens and personal paths from any logs you attach. The
project is volunteer-maintained; there is no bug bounty.

## Supported versions

Only the latest release receives security fixes.
