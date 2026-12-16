import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

process.chdir(fileURLToPath(new URL("../../../", import.meta.url)));
const run = (command, args) => execFileSync(command, args, { stdio: "inherit" });
process.env.CARGO_PROFILE_RELEASE_STRIP = "none";
run("cargo", ["build", "--locked", "-p", "arco-relay-channel", "--features", "wasm",
  "--release", "--target", "wasm32-unknown-unknown"]);
const wasm = resolve(process.env.CARGO_TARGET_DIR || "target", "wasm32-unknown-unknown/release/arco_relay_channel.wasm");
run("wasm-bindgen", ["--target", "web", "--no-typescript", "--out-dir", "apps/web/.relay-static/relay", wasm]);
