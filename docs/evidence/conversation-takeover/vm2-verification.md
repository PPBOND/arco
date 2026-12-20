# Arco 1.1.0 verification on vm2 and Windows

**Superseded.** Historical C2 build only. These binaries and counts do not verify the C3 or C4 changes. Use the [C3 record](c3-response.md) for the previous snapshot and the [C4 record](c4-response.md) for the C5 handoff.

On 2026-12-13 the user authorized vm2 for compilation and tests after the NAS access failures documented in the [C2 response](c2-response.md). This run verifies the subsequent working tree based on d47a1dc2852aa2d6fee03e96546c2f3b40294087. The independent review counter is unchanged.

## Environment and inputs

* The build ran on vm2 over SSH in an isolated Podman workspace at `[private workspace]`. The host reported four logical CPUs and 7.5 GiB of RAM. The largest build used four Cargo jobs. The final independent CPUI test build used three jobs and the incremental desktop rebuild used two.
* The reusable local image on vm2 is `localhost/arco-rust:1.100.1-win-x64` (2eb5944678bc). A fresh container reported rustc and Cargo 1.100.1, LLVM 23.1.5 and installed Linux x64 and Windows x64 GNU targets. The original Rust 1.90 image and host defaults were preserved. The temporary build container was removed after verification.
* Node 24.22.1 and pnpm 10.11.1 prepared the web assets. System dependencies used the configured Tsinghua mirror. Web dependencies used npmmirror. Cargo used crates.io with 558 lockfile-verified cached archives. No global registry settings changed.
* A separate checkout of SDK revision 4da1047e52188abc401ef2c61330541dffafb34a plus both repository patches passed prepare-sdk.mjs at tree 3cabd194c0f51ae60f7a53acb7bdfeeed16062de. The local modified SDK was left untouched. SHA-256 verification matched 240 Rust, TOML and Cargo lockfile inputs between the local tree and vm2.

## Commands and results

The web install used the frozen lockfile. The product build included the web bundle. Rust tests used isolated home and provider roots. Linux test debug info was disabled. No test failure was suppressed.

```sh
node apps/windows-cpui/prepare-sdk.mjs
pnpm --dir apps/web install --frozen-lockfile --registry=https://registry.npmmirror.com
pnpm --dir apps/web build
cargo test --locked -p arco-core --all-features --lib --no-run
cargo test --locked -p arco-core --all-features --lib -- --test-threads=3
cargo test --locked -j 2 -p arco-proto -p arco-agent-api -p arco-agent-codex -p arco-agent-claude -p arco-agent-acp -p arco-core --all-features --no-fail-fast -- --test-threads=2
cargo test -j 3 --locked --release --no-run --target x86_64-pc-windows-gnu --manifest-path apps/windows-cpui/Cargo.toml --lib
cargo build --locked --release --target x86_64-pc-windows-gnu -p arco-desktop -j 2
```

| Scope | Final result |
| --- | --- |
| Linux Core test compilation | Successful including the corrected borrowed option parameter |
| Six Linux Rust packages | 517 passed, 0 failed, 13 ignored. Includes 252 Core tests, counted once |
| Separate harnesses | ACP, Claude, Codex, process transport and WebSocket fixtures passed. The transport and Claude harnesses also passed again in a network-disabled container |
| Windows x64 GNU CPUI test compilation | Successful. Two missing documentation warnings from the pinned SDK |
| Windows CPUI test execution | 653 passed, 0 failed, 17 ignored, one test thread. 107 exported frames. Inspected the takeover preview |
| Windows desktop release build | Successful. Product version 1.1.0. SHA-256 5a0b38582b124ebcf90126cf1b1d054d0ffe245b026024832ee6baae099142f5 matched after download |
| Windows startup | Launched the product in a separate instance against the disposable replay fixture. Ready, rows and agents frame markers appeared. The window responded and closed with exit code 0. The user's existing instance remained running |

## Failures investigated

The first combined Linux run exposed intermittent shutdown status and Claude startup diagnostic failures. The tracker now signals the recorded leader before waiting descendants can report success. A broken control pipe uses the bounded, redacted exit detail when available. Re-running the original package set passed.

Windows compilation found an out-of-scope preview refresh in the edit-queue rejection handler. It now belongs to the failed submit branch and clears old consent. Three history tests initially saw a separate model lookup spinner. Their fixture now verifies that history loading ended, supplies the missing options response and retains the final no-spinner assertions. The rendered takeover preview revealed collapsed budget inputs. Both panels now allocate full row width. The new offscreen test checks input bounds, independent permission and transfer consent, and unchanged message whitespace.

The 30 ignored tests include live providers, private history and performance fixtures. The Windows startup run used synthetic agent data. This verification covers neither real provider billing nor the NAS performance comparison. No installer, signature, publication, Git commit or tag was created.
