# Core and CLI

## Start a local server

`arco serve` binds to `127.0.0.1`. It prints the URL with a fragment for local authentication. A zero port in `config.json` selects port 47600 or the next available port. `--port` overrides `config.json`, `--port 0` requests an ephemeral port, and `--open` opens the URL in the default browser. The core embeds the browser client from `apps/web/dist` if it exists at build time. `ARCO_WEB_DIR` can point at a different browser bundle for development.

The CLI builds with agent integrations disabled by default. To include Claude Code, Codex, ACP agents and local Antigravity history, follow the [checkout guide](../CONTRIBUTING.md#prepare-a-checkout), build the browser bundle and enable all four features.

```sh
pnpm --dir apps/web build
cargo build --locked --release -p arco-cli --features claude,codex,acp,antigravity-store
```

The [registry](../crates/arco-core/src/registry.rs) builds adapters from settings. Tests and embedders can pass a custom registry to `Core::new`. The [desktop host](../apps/desktop/src/core.rs) binds a `Server` and awaits `serve` with a shutdown signal. It also creates an authenticated in-process connector for the CPUI window.

## Core responsibilities

- `home` owns configuration, local overlays and thread choices, versioned option caches, hashed local and paired-device sessions, and logs. Each raw log is a bounded per-thread snapshot named with the SHA-256 of its thread ID. Multiplexed adapters retain the process launch and initialization exchange alongside the thread's traffic.
- `sessions` keeps live timelines and sequence numbers, queues prompts when steering is unavailable, reapplies explicit choices on resume, and preserves pending requests during idle maintenance. Warm processes are released after about a minute without live work. The configured idle limit applies to live sessions and signed-in Devin processes.
- `storage` maintains the disposable SQLite index at [`index-v7.db`](../crates/arco-core/src/storage.rs), without opening or migrating previous index generations. It stores summaries, compact per-source sync marks, searchable text with CJK tokenization, and cross-agent links with confidence tiers. Message IDs and text are replaced atomically without repeating the source fingerprint per message. `history` watches native file stores and polls protocol stores in the background. An open historical thread can receive new items through its existing subscription.
- `server` serves HTTP and WebSocket RPC on loopback. Explicit session tokens survive restart and are presented as HTTP bearer tokens or in `app.hello`. Optional remote access uses paired devices and either a dedicated Tailscale Serve HTTPS entry on port 8443, a user-run HTTPS reverse proxy, or a plain-HTTP listener on the private LAN address. Arco cleans up its own entry on disable or shutdown. The server runs WebSocket requests concurrently after `app.hello` and signals clients to refresh if they fall behind.

## Inspect and test

| Command | Behavior |
| --- | --- |
| `arco agents` | Show detection results for enabled integrations. |
| `arco threads` | List threads. Use `--search` or `--children-of` to narrow the results. |
| `arco links` | Inspect parent and child relationships and their confidence. |
| `arco show <thread-id> [--limit N]` | Print the newest stored items. |
| `arco probe` | Send one real prompt and handle interactions. This can spend subscription quota. |

Both `show` and `probe` support `--auth [METHOD]`. For `probe`, `--yes` selects an offered allow-once option. Treat `--raw` output as private because it can contain conversation data.

## Configuration and preferences

Adapter launch settings and custom ACP registrations take effect when saved. All adapters accept explicit extra arguments and environment overrides. Environment values are stored in plain text in `config.json`, and masked in the raw launch log. `settings.get` returns them to every client, which needs them to edit them. On Unix the Arco data directory is owner-only (`0700`), with owner-only core data files (`0600`).

The core persists UI preferences in `state.json`. Local desktop sessions share a preferences record. Paired devices have separate records. See [client transports](API.md#transport) for authentication and [desktop startup](desktop.md#run-in-development) for connection options.
