#!/bin/sh
# Run on a Linux x86-64 build host. Write the path to use for ARCO_SSH_PAYLOAD.
set -eu
test "$(uname -sm)" = "Linux x86_64"
cd "$(dirname "$0")/../.."
cargo build --release --locked -p arco-core --bin arco-remote --features claude,codex,acp,antigravity-store,pi
target_dir=$(cd "${CARGO_TARGET_DIR:-target}/release" && pwd)
cd "$target_dir"
gzip -n -6 -c arco-remote >arco-remote.gz
sha256sum arco-remote | cut -d' ' -f1 >arco-remote.sha256
printf '%s/arco-remote.gz\n' "$target_dir"
