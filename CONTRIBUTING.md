# Contributing to Arco

Start with [AGENTS.md](AGENTS.md) for the product rules and a map of the code. Read [Architecture](docs/ARCHITECTURE.md) for core changes, [API](docs/API.md) for RPC changes, [Design](docs/DESIGN.md) for UI work and [Security](SECURITY.md) for data or access changes.

## Prepare a checkout

Use Git, Node.js 24, pnpm 10 and a stable Rust toolchain with rustfmt and Clippy. The native Windows workspace requires Rust 1.99 or newer. Use PowerShell 7 on Windows. See the [desktop guide](docs/desktop.md) for platform dependencies.

Run these commands from the repository root on the build host. The SDK script verifies the pinned CPUI source and patches. Cargo needs these local paths to resolve the desktop dependency graph, even for some commands that target other packages.

```sh
node apps/windows-cpui/prepare-sdk.mjs
pnpm --dir apps/web install --frozen-lockfile
```

The [Windows build guide](apps/windows-cpui/README.md) covers the shipping executable, the replay fixture and the native test harness. For browser work, use `pnpm --dir apps/web dev` with a running core or `pnpm --dir apps/web dev:mock` for sample data.

## Choose the smallest useful test

Reproduce the issue on the affected client and add a test near the code that owns the behavior. Use the [fake agents](crates/arco-core/tests/fixtures) and a temporary profile. Real agent calls consume subscription quota. Keep them in ignored tests and run them only when requested.

- **Protocol changes** start in `crates/arco-proto`. Run `cargo test --locked -p arco-proto` to regenerate TypeScript bindings, inspect the diff, update the method catalogue and exercise the native and browser clients.
- **Core changes** need the relevant package tests and features. Include failure and cancellation cases for asynchronous operations. For history changes, test an empty index, a warm index and a session updated by another process.
- **Windows changes** need the [separate native tests](apps/windows-cpui/README.md#native-tests). Reproduce window interactions with the product executable. Include the window dimensions, display scale, theme and state with any screenshot.
- **Browser changes** need a check of the affected route and the production build. Rebuild the assets before compiling a core that will serve the new client.

## Broader verification

Run the relevant groups before submission. The browser build runs the TypeScript compiler and writes the files the core embeds from `apps/web/dist`.

```sh
pnpm --dir apps/web check:i18n
pnpm --dir apps/web typecheck
pnpm --dir apps/web build
```

The following checks cover the root Cargo workspace on the host. They require that platform's desktop dependencies. The CPUI workspace has its own manifest and lockfile.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo fmt --manifest-path apps/windows-cpui/Cargo.toml -- --check
```

For performance changes, compare equivalent release builds under the [same conditions](docs/performance.md). For documentation changes, check links and referenced commands against the current source tree.

## Open a pull request

Explain what a user observed, why it happened and what changed. List the checks you actually ran and any remaining gaps. Call out protocol, data format, permission and dependency changes. Remove credentials, private paths and real conversations from logs and screenshots. Use small commits with imperative subjects and no AI attribution. Run `git diff --check` before submission.
