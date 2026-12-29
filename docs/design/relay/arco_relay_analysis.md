# Arco Relay | Product v1, transport v3

Transport v3 uses binary controls on the control, connect and accept routes. Deploy the matching [relay](https://github.com/PPBOND/arco-relay), proxy routes, host, Web bundle and native apps together. The RPC version and invitation format are independent of the transport version.

Build a small Rust service that matches two outbound WebSockets, then moves opaque binary messages in both directions. The host owns every authorization decision. Pair once per host. Keep the device list on the client. Pay for a second data circuit only while a large read needs it and only if the mixed-load test justifies it.

**Status.** The user selected Rust, independent development, high performance and readable, maintainable code. The first release includes Windows native control and a real phone app. This proposal covers both Android and iOS. Reuse and porting are allowed. Protocol, budgets, deployment and scope below are engineering proposals. All numbers are limits, arithmetic or acceptance targets. No benchmark or interoperability result is claimed.

**Release contract.** Read this with the [native client implementation design](native_clients.md) and [verification and rollout plan](release_validation.md). All three documents describe one release. The earlier Web-first scope is superseded. A working relay and browser alone cannot pass acceptance.

## 0. What ships together

| Capability | First usable release | Boundary |
|---|---|---|
| Single relay, multiple hosts | Linux x86-64 / arm64, one process, WSS, Windows host and headless host | No account service, shared DB, cluster, inbox or offline command delivery |
| Windows controller | Native CPUI host switcher, local and remote contexts, simultaneous hosting and controlling | Local work stays alive while viewing a different computer |
| Phone apps | Installable Android (Kotlin + Compose) and iOS (Swift + SwiftUI) with shared Rust controller | Pair, open, send, interrupt, handle approvals, inspect files and diffs, reconnect and revoke |
| Browsers | Trusted Web build, phone and desktop, same server and authorization policy | Remains a separate supported client. No public host directory |
| Business operations | Existing paired-device capabilities including prompts, approvals, history and permitted previews | No shell, arbitrary TCP forwarding, host administration or new agent permissions |
| Recovery | Device keys survive a relay restart, state comes from the live host | Host must be running. No replication of local agent state |
| Deferred | Multi-host merged timeline, cloud accounts, OS push delivery, cloud transcript cache | Each native client can pair many hosts and explicitly switch the active host in v1 |

A person starts relay access on PC A, scans a QR code from a phone, verifies the device on A and opens the same project from the phone. They can repeat this for PC B. Losing the phone requires revocation on each paired host. A host offline on one card cannot invalidate another card.

## 1. Ownership and invariants

```mermaid
flowchart LR
  W["Arco Web · trusted HTTPS origin"] <-->|WSS| R["Rust relay · match and forward"]
  P["Windows CPUI controller"] --> N["Shared Rust controller"]
  M["Android and iOS apps"] --> N
  N <-->|WSS| R
  H["Arco host · outbound only"] <-->|WSS control and data| R
  H <-->|paired principal| C["Core · policy, RPC and receipts"]
  C <--> A["Local agent and projects"]
  D["Local CPUI"] <-->|existing in-memory RPC| C
```

Noise terminates at the active controller and the selected host. The relay can learn IPs, timing, traffic sizes and which sockets belong together. It can deny service. Even correct end-to-end encryption cannot protect a client whose JavaScript supplier is compromised. Serve the reviewed Web bundle and WASM from an independently trusted HTTPS origin. Never execute client code supplied by an arbitrary relay.

| Fact | Authority and lifetime | Copies and readers | Removal |
|---|---|---|---|
| Host admission | Operator file, one verifier per host slot | Relay loads at startup, host holds secret in OS vault | Rotate entry and restart, invalidate old controls |
| Host identity and route | Host key store, one X25519 key and random route per profile | QR pins public key and route on each device, relay keeps route in RAM while online | Host reset rotates both and requires pairing again |
| Current registration | Relay process, one control lease per slot and route | Pending match holds its exact generation and cancellation handle | Conditional remove on close, expiry or shutdown |
| Pair invitation | Host RAM, one live invitation per profile | QR carries short-lived secret to intended client | Claim once, expire, replace or stop |
| Device grant | Host durable device registry keyed by device ID with unique public key | In-memory authorization check and client-held private key | Durable revoke cancels every matching circuit |
| Session and ordering | Core per connection and thread, existing receipt store | Every controller keys state by host key, device, connection generation and thread | Reopen on gap, clear on switch, never infer delivery from transport |
| In-flight ciphertext | One bridge owns two sockets and their admission permits | No shared payload cache | Drop together on first terminal outcome |

**Enforced by the host**: successful pairing, method and path authorization, device validity, generation, limits and revocation. **UI only**: nicknames, last-seen state, disabled controls and estimated retry time. Messages, agent credentials, raw logs, project paths, user text and encryption secrets never enter relay storage.

### 1.1 Lifecycle

| Event | State change and cleanup | Client result or failure |
|---|---|---|
| Cold start | Load validated config, empty route and pending maps. Host dials only on explicit enable or eligible resume | Offline until registration ACK |
| Register twice | Reject live duplicate. Expired control loses its lease before replacement | Existing streams survive a duplicate attempt, stale cleanup cannot remove successor |
| Connect or timeout | Reserve capacity, create single-use match, consume under the same lock or expire after 8 s | Ready or temporary unavailable |
| Pair or restart mid-pair | No grant before authenticated confirmation and durable commit. Erase pending secret on restart | Retry normal authentication with saved key if outcome was lost |
| Link loss or relay restart | Cancel matching streams and pending requests. Drop partial records and permits | Back off, create fresh session, resync |
| Stop or change endpoint | Stop reconnect first, advance host generation and close streams. Keep grants scoped to old profile | Same verified profile can resume. New origin requires new pairing |
| Revoke | Deny new dispatch, persist removal, cancel circuits and pending joins | Confirm only after durable write. See §5 for write failure |
| Exit or drain | Reject new upgrades, notify controls, close after bounded grace | No queuing during downtime |

## 2. Current Arco integration points

These paths refer to the Arco tree at design time. The relay service and wire constants now live in the standalone relay repository.

| Evidence | Design consequence |
|---|---|
| [Server](../../../crates/arco-core/src/server.rs) lines 46, 158–199 and [listener](../../../crates/arco-core/src/server/listener.rs) lines 55–59, 193–224 | 32 MiB inbound limit, session-based `app.hello`, local connector and private SSH paths. Never tunnel loopback or use `DesktopConnector` for relay users |
| [Authentication](../../../crates/arco-core/src/server/auth.rs) lines 34–39, 137–180, 347–401 | Current remote identity checks authority, LAN flag and token hash. Relay keys need their own binding and validity branch |
| [Connection loop](../../../crates/arco-core/src/server/connection.rs) lines 55–105, 124–135, 211–232, 327–370 | Existing hello timeout 4 s, send timeout 10 s, active request limit 32. Reuse cancellation, request handling and filtered event replay |
| [RPC](../../../crates/arco-core/src/server/rpc.rs) lines 44–99, 175–198, 266–287 and [security policy](../../../SECURITY.md) lines 54–79 | Stable device ID for receipts. Require the [native contract](native_clients.md) action and turn guards for every relay client including Web. Preserve candidate isolation, project roots, host-only calls and paired event filtering |
| [API](../../API.md) lines 20–30, 87–89, 103–106, 124 and [Web transport](../../../apps/web/src/api/ws.ts) lines 131–175, 208–263 | Browser assumes same-origin auth, text WS, reconnect queue. Add a transport adapter and a separate relay bootstrap |
| [Windows backend](../../../apps/windows-cpui/src/backend.rs) lines 23–56, [CLI](../../../crates/arco-cli/src/main.rs) lines 85–95 and [remote access](../../remote.md) | Keep in-process, external WebSocket, LAN, HTTPS, Tailscale and SSH behavior. Share host supervisor between desktop and headless entry points |

### 2.1 Minimum implementation surface

Keep the relay binary independent of `arco-core`, agent adapters and CPUI. The proposed layout can live in a separate Rust workspace without publishing a new repository. Share only small wire types through a versioned path or pinned dependency. Keep host policy in Arco.

| Unit | Concrete responsibility |
|---|---|
| `arco-relay/src/main.rs` and `config.rs` | Strict config, TLS, upgrade limits, shutdown, health |
| `registry.rs` | `register`, `reserve`, `take`, `remove_if_current`. Own maps and counters behind one short synchronous mutex |
| `bridge.rs` | `bridge(left, right, cancel)` and `pump(reader, writer)`. No knowledge of users, JSON RPC or cryptography |
| `wire` | Small versioned control structs, sizes and error enums. No transport framework |
| `channel` | Host, native and browser-WASM Noise adapter, record framing, bounds, interop vectors. No socket or RPC dependency |
| `relay-client` | Rust native connector and session state machine. CPUI calls Rust directly. UniFFI exposes a typed mobile facade |
| Arco Core and Web | Host supervisor, paired principal, QR UX, Web binary adapter and recovery. Existing Core owns dispatch |

Use concrete types and ordinary functions. Avoid opaque callbacks, bespoke macros and traits with only one concrete use. Keep one owner for shutdown and resource release. Each async task must have a parent that joins or cancels it. Keep lock guards inside synchronous methods. Require a reason and test for every new queue, task, cache and dependency. Forbid unsafe in project code. Review transitive native components separately. Rust service and channel code can use a browser's existing TypeScript UI.

## 3. Connection protocol

### 3.1 Admission and matching

Single deployment. Rust Tokio, Axum WebSocket using the project's familiar API, rustls with configured certificate and key, or loopback behind a trusted TLS terminator. Require WSS externally, no redirects, no permissive certificate checks, no compression extensions. Apply limits before upgrade. Only allow configured paths and authority. Browser Origin must match an exact configured HTTPS origin on `connect`. Reject browser Origin on host-only paths. Native clients without Origin still need all cryptographic checks. Reject opaque `null`. Origin is a browser policy signal.

Every endpoint requires `Sec-WebSocket-Protocol: arco.relay.v3`. The first binary message must arrive within 4 s. A one-byte tag selects the exact layout below. Purpose is one byte (1 pair, 2 RPC). All other fields are raw bytes. Reject text, unknown tags or purposes, trailing bytes and truncated messages. Keep credentials out of paths, query strings, close reasons, metrics and headers logged by a proxy.

| WSS endpoint | First request | Contract |
|---|---|---|
| `/v3/control` | `1, slot[16], secret[32], route[24]` | Verify the SHA-256 digest in constant time. Acknowledge registration with the single byte `2`. |
| `/v3/connect` | `3, purpose, route[24]` | Reserve the match and send `4, purpose, id[16], ticket[32]` to the host alone. |
| `/v3/accept` | `5, id[16], ticket[32]` | Check the lease, deadline and ticket digest, then atomically consume the ticket. Send `6, purpose, id[16]` to both sockets before forwarding. |

The slot secret is for registering the host with this relay only. The route is an unlisted rendezvous address. A leaked route can cause connection attempts. It confers no RPC rights. Rotation invalidates saved routing data. A hostile relay can invent routes and tickets, so both endpoints authenticate independently.

```mermaid
sequenceDiagram
    participant C as Controller
    participant R as Relay
    participant H as Host
    H->>R: Register over outbound control WSS
    R-->>H: Registered
    C->>R: Connect with route and purpose
    R->>H: Incoming match and ticket
    H->>R: New outbound WSS accepts ticket
    R-->>H: Ready
    R-->>C: Ready
    C->>H: Noise message 1 via bridge
    H-->>C: Noise message 2 via bridge
    C->>H: Encrypted key confirmation
```

**Registry algorithm.** Validate credentials and generate random bytes outside the lock. Under the lock insert a unique lease per slot and route. The identity of the shared host object acts as the lease epoch. Reserve pending matches only for a current lease. Store the matching host, ticket digest, deadline and a one-shot sender. The waiting client task owns its socket. Notify the host via bounded `try_send` after unlocking. If full or closed, remove the match and release permits. Never wait under the lock.

The accept handler checks the live epoch and expiry again, removes exactly one entry and transfers the accepted socket to the waiter. A failed transfer drops the socket. One task owns both ready writes and then the bridge. An 8 s deadline covers pending wait and both writes. Fail closed on either error. Lease cancellation is inherited by every pending or active bridge, including the window between removing a match and starting pumps. On control loss, detach this epoch under lock, cancel outside it. A late drop compares the epoch before deletion. Do not scan all routes per message.

### 3.2 Pairing and authentication

Use the standard [Noise specification](https://noiseprotocol.org/noise.html) with a pinned, reviewed implementation. Prefer `snow` with a pure Rust resolver shared with WASM after passing browser entropy, build, size and interop tests. No hand-written key agreement or cipher. Windows host persists its private key and registration secret through OS-protected storage. Where available use per-user Windows DPAPI for the profile and restrict its ACL. A headless Unix host uses restricted owner-only key files and atomic replacement. A missing or unreadable existing key stops that profile until explicit reset.

1. A local operator creates a single-use invitation. Generate a 16-byte invitation ID and 32-byte random PSK. Keep in host memory for at most 10 minutes. A new invitation cancels the previous one. Use the [native invitation format](native_clients.md) by default. For browsers only, offer a separate QR opening a trusted Web origin with the same package in a fragment. Remove it immediately using `history.replaceState` before other resources. Use no analytics, third-party scripts, referrers or persistent PSK storage. Provide paste of the same high-entropy package. No short-code fallback.
2. Every controller generates a distinct static X25519 key per host using a CSPRNG. Native clients follow the platform vault rules in the companion design. The following storage rules apply to browsers. Save a pending key before requesting a durable pairing. Default to memory for a temporary device. For remembered devices use origin-isolated IndexedDB and a non-exportable WebCrypto wrapping key where supported. Disclose that active same-origin script can still use keys. Never silently save raw keys in `localStorage`. Offer temporary mode if persistence fails.
3. Use Noise IKpsk1 for pairing and IK otherwise, with X25519 and SHA-256. The first handshake packet carries the optional invitation ID[16], then the suite byte (1 ChaChaPoly, 2 AESGCM), then Noise message one. The prologue is ASCII `arco-relay/v3`, suite byte, purpose byte (1 pair, 2 rpc), route[24], match ID[16] and optional invitation ID[16]. The pinned host key and Noise transcript authenticate this choice. Never retry another suite on failure. Native controllers prefer AES-256-GCM with hardware acceleration. WebAssembly uses ChaCha20-Poly1305. Supply the pairing PSK only in slot 1. Limit handshake messages to 1 KiB each.
4. Host verifies message 1, derives the peer key from the handshake and reserves the invitation atomically. Complete message 2 and require encrypted confirmation of the fresh session before any grant or operation. No early RPC. The first valid claimant consumes the invitation even on disconnect. Reject overlapping claims. User compares a short display fingerprint derived from the same handshake hash on both screens and explicitly approves locally within 60 s, capped by invitation expiry. A display code is never accepted as a credential.
5. Commit a unique device ID and public key binding to host storage before encrypted `paired(deviceId)`. On lost ACK, ordinary IK with the same key recovers the committed ID. If unknown, request a new invitation. Pair circuits then close. No business data travels on them. For an installed client, use the [platform vault and pending enrollment rules](native_clients.md).

```mermaid
sequenceDiagram
    participant D as Device
    participant H as Host
    participant S as Host registry
    D->>H: IKpsk1 with pinned host key
    H-->>D: Handshake reply
    D->>H: Encrypted confirmation
    H->>H: Compare fingerprint and approve locally
    H->>S: Commit grant atomically
    alt Commit succeeded
        H-->>D: Encrypted paired response
    else Write failed
        H-->>D: Pair failed and invitation consumed
    end
```

On reconnect verify the initiator static key against this profile, require key confirmation, then send encrypted `accepted(deviceId)`. The client checks the expected ID when known. Fail generically on unauthenticated errors. Start the 4 s `app.hello` deadline after acceptance. Use empty Noise handshake payloads. For fingerprint comparison display the first 10 bytes of the Noise handshake hash as five groups of four uppercase hex characters. The host confirmation screen includes the fingerprint, a local host name and a deadline. Encode `confirm` with `parentId` only for read, and `accepted` with `parentId` only for the main session. Carry confirmation, acceptance and pairing results as bounded encrypted control records (§4). Use fresh handshakes for every circuit, no key or counter resumption. Renew before 24 h or 2^32 records per direction, whichever comes first. Stop gracefully at an idle boundary if possible. Active operations use §5 recovery.

## 4. Data path

**Bridge contract.** Accept one binary WS message per Noise message, cap both reconstructed message and individual frame at 16,404 bytes. Reject oversized or fragmented-message abuse at the codec. The first JSON message uses an additional 2 KiB validation limit. WebSocket control frames are hop-local. After ready reject text. Use library Ping/Pong handling with explicit flush and timeouts, no application relay heartbeats inside encrypted data.

Run two ordinary futures in one supervised bridge task. Each direction owns one source stream half and the other socket's sink half. Reading stops until that direction has flushed the previous message. Select over both pumps, lease cancellation and shutdown. First terminal result ends both. Discard a partially written socket on timeout. Never retry a partially written frame. Keep ownership of the payload in `Bytes`. TLS, WS masking and kernel copies still cost CPU.

```rust
// Pseudocode. The socket adapter handles WS control frames locally.
async fn pump(mut source: Reader, mut dest: Writer) -> Result<()> {
    while let Some(bytes) = source.next_binary().await? {
        timeout(WRITE_STALL, dest.send_binary(bytes)).await??;
    }
    Ok(())
}
```

A blocked writer may pause one source. It must never hold a host table lock or block another bridge. Use a single owner for each sink. The pump writing to a socket also drives its idle Ping timer. Its peer reader updates the corresponding Pong deadline and wakes that writer for any pending automatic Pong flush. Cancel on a write stall before liveness can become ambiguous. Bound WS read/write buffers explicitly, disable compression and set TCP_NODELAY on interactive sockets. Keep upload, download and control independently cancellable. Avoid per-frame logs, routing lookups, JSON decoding, payload inspection, per-message task creation and speculative buffer pools. Only aggregate counters on the hot path.

### 4.1 Encrypted records

Each binary WebSocket message carries one Noise record with a 16-byte authentication tag. Ordered delivery and implicit Noise counters bind the sequence. The first encrypted message in each direction is a control object of at most 1,024 bytes. Allow RPC only after confirmation.

| State | Ciphertext bytes | Plaintext |
|---|---:|---|
| New message | 17–16,400 | Complete UTF-8 RPC message |
| New message | 16,404 | Big-endian u32 total length followed by 16,384 payload bytes |
| Continuation | 16 + min(remaining, 16,384) | Next payload bytes |

Reject other lengths. Allow one incomplete message per direction. Authenticate before using the declared size, which must exceed 16 KiB and fit within 32 MiB. Retain the assembly across cancelled polls. Validate UTF-8 on completion. Abort the channel on tampering, duplicated or missing fragments, timeouts or invalid data.

Relay RPC logical cap is 32 MiB each direction. The existing inbound bound does not prove that every response fits. Use a capped serializer before starting a reply. Return a small typed `response_too_large` error for a read with paging guidance. For an oversized event terminate and resync using a smaller page. Prevent automatic loops after repeated failure on the same object. Never infer failure of a mutation from a response-size error. Keep send outcome unknown until reconciled. For large replies, bound work before creating any intermediate JSON string. Check required capacity before serializing, account for live input and output buffers, allocate incrementally and reject when per-device or aggregate limits are reached. Start with 64 MiB per device and 128 MiB per host for relay assembly and serialization buffers, excluding Core and parsed object memory. Limit incomplete input to 65 s without progress, and to 120 s plus what its size takes at 4 KiB/s. Four pictures from a phone on a weak network take several minutes. Keep existing direct transports unchanged.

**Writing ahead.** An end sends no more than the link carries in about two seconds ahead of what the relay has read. Everything written waits in the kernel, the modem and the network, and the pong for the relay's heartbeat waits behind it. A WebSocket ping with the position follows each full record, and its pong tells how far the relay is. The window follows from how long that took, see [`flow.rs`](../../../crates/arco-relay-client/src/flow.rs). An end always reads while it writes, and ends the circuit after 40 s of silence while an answer is due.

**Worked example.** A 1,048,576-byte serialized result takes 64 records. The final offset is 1,032,192. The size before WS/TLS/TCP is 1,048,576 + 64 × 16 + 4 = 1,049,604 bytes. A 32 MiB body takes 2,048 records. A disconnect after 40 records discards 655,360 payload bytes.

### 4.2 Latency under large reads

On the main circuit preserve the Core event and response stream in order. Always fetch recent history first and use `deferTerminalOutput` for normal pages. For the mixed-load candidate, on first explicit `workspace.readFile` or `workspace.gitDiff` open one separate `read` circuit per device and host, authenticated by fresh IK. Use the same remote principal and path guards. Accept only hello and the two listed reads, one in flight, no subscriptions, event fanout, extra presence or side effects. Close after 30 s idle or loss of the primary, whichever comes first. Host binds this lane to a random 128-bit parent session ID issued inside encrypted RPC acceptance, supplied in encrypted read confirmation and checked against the same live device. Admission and revoke cover both lanes.

```mermaid
sequenceDiagram
    participant D as Device
    participant R as Relay
    participant H as Host
    D->>R: Main circuit already live
    D->>H: Open authenticated read circuit via relay
    D->>H: Read file on separate circuit
    par Independent traffic
        H-->>D: Encrypted preview fragments
    and
        H-->>D: Approval event on main circuit
        D->>H: User answer on main circuit
    end
```

This isolates application queues and TCP head-of-line blocking across sockets. Both paths still share the network bottleneck. On a 5 Mbit/s link the base64 example needs at least 8.95 s of serialization. A 16 KiB record alone occupies about 26 ms. Record sizing cannot preempt an already queued response. Benchmark the extra handshake, memory and interactive tails before enabling the second lane. If disabled, use the main circuit with visible loading and explicit cancellation. If enabled and busy, defer the preview, never queue it ahead of an approval. Page and limit other reads. Large main-lane history remains a known risk to measure.

## 5. Core integration and recovery

### 5.1 Policy and storage

* Extend `auth::Client` with a relay principal carrying profile ID, device ID, key fingerprint and generation. Extend all exhaustive matches including `remote()`, `device_key()`, `valid()`, `invalidated()`, device status, record-connection, desktop guards and self-revoke. A relay principal always counts as remote. Assign device IDs in a disjoint namespace internally. Never coerce a key into a LAN or HTTPS token.
* Keep separate relay grants in host state with schema version, profile, ID, public key, creation time and optional user label. No plaintext bearer secret in application state. Reject unsupported schema. Validate unique IDs and bindings before activation. Preserve existing device records. Use the host's serialized state writer with atomic replace and durable commit. If older binaries may drop unknown fields, use a separate versioned owner-only grant file. Never reconstruct authorization from relay status or an old backup.
* Factor the authenticated session loop out of `websocket`. Direct WS retains `handshake` and token checks. Relay supplies only a verified principal, requires a first `app.hello` without `session`, rejects credential overrides, then uses the same hello dispatch and `SocketSession`. The [hello model](../../../crates/arco-proto/src/rpc.rs) lines 143–149 has an optional session. The [application dispatch](../../../crates/arco-core/src/server/rpc/dispatch/application.rs) lines 21–41 validates protocol version and rejects repeated hello. Authenticate before invoking it. Share `paired_event`, `restricted`, request ceilings, account/candidate checks and path resolution. No generic proxy to HTTP, SSH or local RPC.
* Keep local-only `remote.set` as the exclusive access mode selector. Add a mutually exclusive `relayProfileId` with separate local configuration and key import. Never expose the slot secret through `remote.status`. Propose local-only `remote.createRelayInvitation({profileId})` returning `{url,expiresAt}`, plus `remote.answerRelayPairing({invitationId,allow})` for the local confirmation prompt. Deliver the request only over the authenticated local control channel and never broadcast the invitation. Retain `remote.revokeDevice` self-only behavior for remote users. Preserve direct pairing responses. Version new fields in Rust protocol, generated Web types, mocks, CPUI settings and CLI. Old clients must report unsupported mode instead of falling back to LAN.
* Provide a local-only headless management path using authenticated local IPC with OS owner checks or the existing local desktop. No invitations in daemon logs. On headless systems require operator confirmation through that path. Remote access remains off by default. Respect manual stop and resume preference. Do not allow a late dial completion to re-enable a stopped generation.

### 5.2 Send, reconnect and resync

```mermaid
sequenceDiagram
    participant W as Controller
    participant H as Core
    participant A as Agent
    W->>H: threads.send with clientMessageId
    H->>A: Submit once
    H--xW: Lost response
    W->>H: Fresh IK and hello with same device
    W->>H: Same request ID key with recoverOnly true
    alt Receipt retained
        H-->>W: Original acknowledgement
    else Missing or host restarted
        H-->>W: delivery_unknown
        W->>H: Read history and show unresolved outcome
    end
```

Keep a fresh RPC transport ID per attempt. Preserve the original `clientMessageId` and device key for `threads.start` and `threads.send`, plus thread ID for sends. The Core keeps up to 256 start attempts and 256 accepted sends per retained thread in memory. Recovery uses `recoverOnly: true` exclusively. On unknown delivery preserve the draft and require deliberate user action. Do not queue offline commands, replay approvals, re-run tools or infer exactly-once execution. Refresh pending approvals by identity before showing an answer action.

Replace Web's direct `new WebSocket` call behind a narrow message transport boundary. Its relay implementation handles binary framing and never calls direct HTTP auth. Serialize asynchronous decrypt/parse in arrival order. Bound browser outbound `bufferedAmount` with high/low water marks 256/64 KiB and stop producers above high water. Cap pending inbound work and close on overload since classic WebSocket cannot pause network reads. Do heavy WASM work in a worker, use transferable buffers. No unbounded promises. Key cached UI state by host public key and device. Ignore replies from old generations. On `app.resync`, event sequence gap or reconnect reload authorized lists, reopen visible threads and reconcile by sequence. Clear old subscriptions and private views on host switch.

### 5.3 Revocation and failures

```mermaid
sequenceDiagram
    participant O as Local operator
    participant H as Core
    participant S as Durable grant store
    participant D as Paired device
    O->>H: Revoke device
    H->>H: Fence new dispatch and cancel both lanes
    H->>S: Remove grant and commit
    alt Durable
        H-->>O: Revoked
    else Storage failure
        H-->>O: Denied in memory, persistence failed
    end
    D->>H: Attempt reconnect
    H-->>D: Reject while denied
```

Serialize grant changes. Set the deny fence and advance the device generation under the same synchronization that admits work. New work checks this fence at dispatch, immediately before protected effects and before sending frames. Cancel pending handshakes and both streams. No waiting on network I/O under a grant lock. A committed effect or bytes already written cannot be recalled. Do not kill host agent work on link loss. Self-revoke can close before the reply arrives. If persistence fails, block relay service in memory and show a local warning. Old disk state may return on restart. Retry durable removal or rotate registration credentials before restarting. Never claim durable success in this case.

| Condition | Action and public signal | Retry |
|---|---|---|
| Unknown route, offline host, stale ticket | Generic `unavailable` before ready, no host listing | Backoff with jitter |
| Capacity or rate limit | HTTP 429 before upgrade or WS 1013, coarse counter | Honor Retry-After, then jitter |
| Invalid framing, oversized message | 1002 or 1009 and drop both halves | No automatic retry of same content |
| Authentication failure | Generic 1008. Only authenticated host state can change remembered grants | Pause after repeated failures, never auto-delete keys on relay claim |
| Half-open, blocked writes, restart | Close both halves, new connection generation | Full jitter from 500 ms doubling to 30 s, reset after 30 s stable |
| Host registration invalid, key changed, bad TLS | Fail closed and surface local action | No downgrade or automatic re-pair |

Server sends WS Ping every 25 s with randomized phase. Close after two in a row that nothing follows within 10 s. Any frame from that end counts, because on a slow link the pong waits behind the data it sends. A ping after every 32 KiB written to an end keeps its pongs coming while a long answer is on its way down. A write has no time limit of its own. A full socket on Linux takes nothing more until a third of its buffer is free, and a weak link may need a minute for that. The relay does not read the other end meanwhile, so the silence of that one does not count. Treat observed overload separately. Use proxy idle timeout above 90 s. On mobile resume validate liveness before declaring connected. On SIGTERM become unready, reject upgrades, drain active streams up to 10 s then cancel. No copy of application messages survives.

## 6. Reuse and maintainability

Inspect source at a fixed revision before importing. The following references use source paths, line numbers and observed Git blob prefixes for reproducibility. They are candidates, not vendored dependencies. Resolve an immutable commit, verify the blob and check the dependency tree, security advisories, supported targets and license files at that commit.

| Reference | What to carry over | What stays out |
|---|---|---|
| [herdr-relay crypto](https://github.com/ninehills/herdr-relay/blob/main/crates/herdr-relay-core/src/crypto.rs#L233-L253) `fd273d0dc989`, lines 16–19, 233–253, 280–309 | MIT. Port the small builder sequence and handshake tests if compatible. Keep the upstream copyright and MIT text. Add our own prologue, state checks and WASM vectors | Custom payload types, IPC/storage, per-message 65,535-byte temporary allocations |
| [herdr-relay state](https://github.com/ninehills/herdr-relay/blob/main/crates/herdr-relay-server/src/state.rs#L110-L138) `713439e812b4` and [stream](https://github.com/ninehills/herdr-relay/blob/main/crates/herdr-relay-server/src/stream.rs#L785-L826) `505f773e12c4` | Reuse guard-based cleanup pattern. If buffering is justified, evaluate the permit lifetime in `forward_binary_frame` | Four-way reader/writer coordination, persistent relay pairing database and CLI integration |
| [paseo-relay writer](https://github.com/kfxhjz/paseo-relay/blob/main/src/writer.rs#L151-L231) `2729633ee75a` and [capacity](https://github.com/kfxhjz/paseo-relay/blob/main/src/capacity.rs#L185-L210) `33cf5729add0` | Apache-2.0. Use cancellation and byte-budget cases as test references. For copied portions preserve license, attribution, relevant NOTICE and modification statements | Non-public internals as dependencies, whole scheduling subsystem and Paseo wire format |
| [Kettu protocol](https://github.com/KettuAI/relay/blob/main/PROTOCOL.md) | Compare outbound control and one-time accept semantics | No AGPL source import. No wire compatibility claim |

Prefer released crates for crypto, WS and TLS. Port only isolated code with a smaller maintenance footprint than the equivalent adapter. Keep a provenance entry per port with commit, path, license, modifications, tests and update owner. Keep Arco-authored code under MIT subject to repository choice. A dependency that forces OS-specific IPC, custom allocators or unsafe application glue requires a separate cost justification.

| Decision | Selected | Alternative and cost | Revisit trigger |
|---|---|---|---|
| Transport | Dedicated outbound WSS per circuit | Shared tunnel needs stream IDs, credit scheduling and failure isolation. QUIC introduces other browser and proxy requirements | Measured connection setup dominates reconnect SLO |
| Relay state | One short-lock table with conditional removal | Shards add cross-map lifecycle rules. A DB adds writes and restart reconciliation | Registration lock consumes more than 5% CPU or measured wait breaks connect objective |
| Discovery | Local list of explicitly paired hosts | Central account directory adds identity and metadata disclosure | Required shared account discovery |
| Pump | Direct `Bytes` forwarding | Background write queue costs memory and changes close semantics | Flush overhead dominates a representative profile |
| Large reads | Single lane baseline, lazy read lane as sole initial optimization | Permanent second socket doubles idle state. Custom priorities require encrypted stream scheduling | Ship only by §8 gate |

## 7. Capacity and operations

### 7.1 Resource envelope

Proposed small installation defaults, validated together at startup. All dimensions include both healthy and closing connections until drop. Reject invalid values. No unbounded per-address maps.

| Resource | Starting cap | Admission point |
|---|---:|---|
| Concurrent accepted sockets | 96 including pre-auth, control and both data legs | Accept loop before allocating per-peer state |
| TLS or upgrade handshakes | 8, 5 s each, headers 8 KiB | Connection entry, bounded header parser |
| Host controls | 16 | Per verified slot, at most one live epoch |
| Data circuits | 32 globally, 8 per host, reserve 8 global slots for RPC, at most 4 read circuits per host | Reserve both legs before notifying host. Untrusted purpose never bypasses post-handshake policy |
| Pending matches | 8 global, 2 per host, 8 s, host control queue 4 | Before notification, counted toward circuit budget |
| Pair and handshake | One invite and one confirmation per host. 4 concurrent channel handshakes per host | Host before expensive crypto |
| Registration and connect failures | Initial IP burst 10, refill 1/s. Per-route burst 8, refill 2/s. Global 64 requests/s with burst 64 | Pre-upgrade and pre-notify. IPv6 /64, bounded 1,024 bucket table, expire idle entries, overflow shared bucket |
| Relay message | 16,404 bytes, no application data queue | WS codec and pump. Bounded outgoing WS/TLS buffers |
| Controllers and Core | 32 active RPCs per main connection, one per read lane, at most 4 live main connections per host initially | Enforce before spawning. Add host-wide work cap of 64 relay RPCs |

Account for pending host accepts using circuit reservations. Protect accept capacity from new connects via reserved admission headroom at the authenticated proxy or separate internal permits. At process saturation fail fast and release matches on expiry. The socket cap dominates, so 16 controls plus 64 data sockets leave 16 for handshakes and transitions. Pending matches replace active circuits in this arithmetic. Admission limits bound memory, not fair throughput under a saturated uplink.

**Memory calculation.** Two held payloads per active bridge give 32 × 2 × 16 KiB = 1 MiB of logical payload. Shared `Bytes` may retain larger slabs. Budget an initial 128 KiB per accepted socket for WS/TLS buffers, task and retained allocations, plus 8 MiB process base and 8 MiB handshake headroom. 96 × 128 KiB + 16 MiB = 28 MiB modeled user memory before allocator variability. This is a planning assumption. Configure actual library buffer sizes and measure live allocations, peak RSS and kernel socket memory separately. Never derive a hard RSS guarantee from the message limit. Host and browser memory are additional. Aim for a 64 MiB relay RSS ceiling in the target run, 128 MiB cgroup trial with separate kernel accounting. A 256 MiB VPS remains an experiment until a soak passes.

### 7.2 Calls and traffic

| Event | Unit cost | Scale example | Risk and control |
|---|---|---|---|
| Host idle | 1 WSS per host, no polling API | 16 hosts, at most 80 steady sockets including 32 full bridges. At 25 s intervals about 3.2 Ping/Pong pairs/s | Jitter phases, no busy timer |
| First connect | 2 upgrades plus connect, incoming, accept, 2 ready messages, 2 Noise messages, 2 confirmations, hello and reply | 32 devices retry together can demand 64 upgrades before controls | Admission and exponential jitter, no handshake on every RPC |
| Steady interactive | 1 inbound and 1 outbound relay message per record | 16 active streams × 20 records/s × (512 + 16) bytes = 168,960 B/s each way through relay interfaces for one logical traffic direction | 1.35 Mbit/s egress before lower layers. Measure small-message CPU and packet rate |
| Bulk preview | 4 MiB encoded to 5,592,408 bytes before JSON, at least 342 records | 4 simultaneous previews at 5 Mbit/s shared egress need at least 35.8 s total | Limit fanout and observe interactive p99 |
| Reconnect | Hello, authorized lists and visible opens only | 16 reconnects with 3 lists and 1 open each give 80 logical requests including hello, before recovery queries | Collapse duplicate refresh and stagger reconnect, no full history pull |

CPU budget per second is upgrades × measured CPU per upgrade plus messages × CPU per forwarded message plus bytes × transport CPU per byte. Measure the three terms separately. For example at 5% measured routing cost, eliminating all routing could improve aggregate CPU-bound throughput by at most 1 / 0.95 = 1.053×. Prefer removing unnecessary work over optimizing that lock. A socket pair never clones all history on the relay.

### 7.3 Deployment, observability and change size

One non-root process. Public WSS listener with explicit cert/key paths or loopback behind one configured proxy. Do not trust forwarded addresses unless the immediate peer is that proxy and it overwrites supplied headers. Restrict host secrets and TLS key files to the service owner. Direct browser traffic to the independent Web origin. No default public metrics or admin interface. Example proposed configuration with no usable secrets follows.

```toml
listen = "127.0.0.1:8787"
public_origin = "https://relay.example.invalid"
web_origins = ["https://web.example.invalid"]
host_verifiers_file = "/etc/arco-relay/hosts.toml"
max_sockets = 96
max_circuits = 32
```

Readiness requires valid config and a bound listener. Expose only liveness and readiness on a private management bind. Emit counters for admissions, match expiration, handshake outcomes, active circuits, bytes, backpressure timeouts, rate limiting, unexpected exits and close reason. Histograms for match time and read-complete to write-complete latency use bounded buckets. Only role, purpose and closed enumerations as labels. Disable traffic dumps. Log coarse events with random per-attempt correlation IDs and rate-limited summaries. Exclude stable IDs, origin fragments, IPs in app logs, headers, route, filenames, secrets and payloads. Disable core dumps in production.

For upgrade, drain and replace the single binary. Keep prior binary and compatible operator config. A protocol mismatch fails explicitly. Revert by disabling relay in Core, retaining grants securely and returning to existing direct modes through the user's existing settings. No downgrade to plaintext. A host unable to understand the grant schema must keep relay disabled.

The original size estimate excluded native controllers and is withdrawn. See the [work breakdown and critical path](release_validation.md). The optional read lane adds a second lifecycle and must earn its complexity.

## 8. Performance experiment and acceptance

Optimize for **lowest interactive p99 at fixed offered load**, then useful bytes per CPU second and idle cost. Throughput wins that require unbounded resident memory or loss of correctness are rejected. Numbers below are proposed pass criteria. No claim of global best performance is testable without specifying competitors, workload and hardware.

**One baseline, one change.** B0 is the direct two-pump Rust implementation with one RPC circuit. B1 differs only by routing the two permitted reads through a lazy second circuit. Keep identical codec, socket settings and crypto. The existing direct Arco path can diagnose application delay outside this comparison. No cross-language performance claim.

1. Pin source revisions, Cargo.lock, rustc, release flags, TLS suite, proxy, OS, browser, power mode, socket buffers and file limits. Start with one dedicated physical core for relay, keep its SMT sibling idle. Separate load generator and host CPU. Record per-logical-CPU load, retransmissions and NIC limits. Follow [project measurement guidance](../../performance.md). Remote tests require the configured host-selection process before launch.
2. Use deterministic synthetic JSON, same byte sequences and seed, no live accounts. Warm connections and caches for 30 s, measure 180 s per sample, alternate B0/B1 in three paired blocks with reversed starting order. Exclude setup and verification from throughput. Report cold setup separately, including TLS, matching, Noise, hello and first useful response. Count first read-lane opening in user-visible latency.
3. S1 interactive: 16 active device-host pairs across 4 hosts, open-loop 20 events/s per pair, 512-byte logical events, one 128-byte request and 512-byte reply per second per pair. Bidirectional throughout. Use isolated low-latency 1 Gbit/s links. Verify every sequence after timing.
4. S2 mixed: same workload plus one device per host requesting a synthetic 4 MiB raster preview every 60 s. Shape shared relay egress to 5 Mbit/s, each client-to-relay and host-to-relay RTT to 20 ms and avoid artificial loss. Document queue discipline and queue depth. Run the same clients and same wire payloads in both builds. Measure approvals during active transfers separately. Steady preview demand is about 2.98 Mbit/s before framing plus 1.35 Mbit/s for events. Check actual saturation and outstanding requests.
5. Use monotonic timing within one process. Sample relay residence from completed read through sink flush, excluding network arrival and ACK. Measure UI delay at the originating controller from scheduled synthetic action to rendered response. Echo a synthetic event probe for round-trip checks. Never subtract unrelated machine clocks. Record scheduled versus actual send, missed deadlines and timeouts. Report raw counts, p50/p95/p99, max, CPU s/GiB, allocations/record, RSS trend, goodput, errors and paired deltas. No dropping slow samples.

| Gate | Proposed threshold | Failure decision |
|---|---|---|
| Correctness | Zero unauthorized operations, reordered logical messages, duplicate effects, corrupt bytes or leaked grants | Block |
| S1 latency | Uncongested relay residence p99 ≤ 1 ms. B1 interaction p99 and CPU per useful byte within 5% of B0 | Profile before adding complexity |
| S2 usability | Rendered synthetic interaction p99 ≤ 250 ms during preview transfers, completed previews within scheduled interval | Inspect endpoint queues and link saturation if both fail. No claim that a second socket reserves bandwidth |
| Lane adoption | At least 20% lower S2 interactive p99 in median paired result, same direction in all three blocks, no more than 5% lower bulk goodput and pass absolute gates | Retain B0 if it passes. If neither passes, investigate pacing at producer before expanding scope |
| Footprint | Idle RSS target ≤ 10 MiB, active peak ≤ 64 MiB at stated load. Idle CPU < 1% of one core over 10 min | Separate allocator, TLS, kernel and instrumentation costs |
| Reliability | 24 h soak with repeated drops and revokes. No monotonic retained-resource growth. Socket and match gauges return to idle within deadlines | Fix leaks before tuning |

Record the exact version, hardware and evidence beside results. For noise, allow one extra paired run with a written hypothesis. If still inconclusive keep the simpler passing implementation. No batching, lock sharding, custom runtime, unsafe buffers or QUIC work without a demonstrated hot path. After proving value, separately locate saturation by increasing load until the latency objective breaks. Do not call a 5 Mbit/s network cap a server throughput benchmark.

## 9. Verification and review record

| Boundary | Required verification before release |
|---|---|
| Rust and browser | Cross-build WASM, secure entropy, fixed test keys and known Noise vectors both directions, real Android Chrome and iOS Safari, independent trusted bundle, fragment scrub and tab suspension |
| Wire and memory | 1, 16,383, 16,384, 16,385, 32 MiB and limit+1 byte. Invalid lengths, overflow, replay, truncated writes, invalid tags, bounded decode and parser fuzz |
| Races | Two accepts of one ticket, expired waiter versus accept, stale generation drop, duplicate host, revoke during hello, cancellation mid-flush and concurrent stop/resume. Use deterministic clock and barriers |
| Policy | Paired permission matrix on both circuits, rejected host-only actions, candidate isolation, resolved project roots, self-revoke, old direct sessions cannot authenticate relay and vice versa |
| Recovery | Lost pair ACK, lost send ACK, 257th start eviction, host restart, network switch, stale UI updates and grant-store write failure. Check real delivery count in an isolated mock agent |
| Coexistence | Desktop in-memory connector, external core, CLI serve, SSH, LAN, reverse proxy, Tailscale and existing Web mocks retain their current behavior |
| Operations | Bad TLS, expired certificate, proxy limits, socket exhaustion, stopped reader, reconnect burst, container memory pressure, drain and rollback |

**Design self-review, not independent review.** The current request is a design only. The following are explicit implementation gates.

| Finding | Resolution | Remaining evidence |
|---|---|---|
| Local connector would grant local rights | Dedicated relay principal, Core checks on every request and event | Existing policy suite repeated with relay principals |
| Relay-served JavaScript could read keys | Independent client origin and pinned host public key | CSP, dependency and deployment review |
| Sharing a TCP stream can stall an approval | Compare lazy read lane with B0. Keep stream semantics intact | S1/S2 measurements |
| Large replies, occupied device slots and aborted writes consume memory beyond one WS frame | Endpoint limits plus whole-connection admission and cancellation | Peak RSS, buffer lifetime and browser memory traces |
| Lost acknowledgements can duplicate work | Stable IDs and recovery-only calls, uncertain UI state | Fault injection and receipt eviction tests |
| Porting a full framework would couple Arco to a CLI and its release cycle | Narrow source ports with attribution, direct mature libraries | Freeze commits and perform license review before copying |

**Release rule.** Start with one vertical slice from each of Windows CPUI, Android, iOS and Web through the same relay to a host. Exercise pairing, hello, one authorized read and one denied call before expanding UI scope. Full approval, failover, isolation, rendering and performance suites in the companion plan apply to every required client. All must pass before v1. This is design work only.
