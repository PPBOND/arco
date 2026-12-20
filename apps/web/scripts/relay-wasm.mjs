import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

process.chdir(fileURLToPath(new URL("../../../", import.meta.url)));
const run = (command, args) => execFileSync(command, args, { stdio: "inherit" });
process.env.CARGO_PROFILE_RELEASE_STRIP = "none";
run("cargo", ["build", "--locked", "-p", "arco-relay-channel", "--features", "wasm",
  "--release", "--target", "wasm32-unknown-unknown"]);
const wasm = resolve(process.env.CARGO_TARGET_DIR || "target", "wasm32-unknown-unknown/release/arco_relay_channel.wasm");
run("wasm-bindgen", ["--target", "web", "--no-typescript", "--out-dir", "apps/web/.relay-static/relay", wasm]);

// Exercise the generated JS boundary, including the byte layout seen by the worker.
const api = await import("../.relay-static/relay/arco_relay_channel.js");
api.initSync({ module: readFileSync("apps/web/.relay-static/relay/arco_relay_channel_bg.wasm") });
assert.deepEqual(api.relay_transport(), ["arco.relay.v3", "/v3/connect", 16404]);
const route = Buffer.alloc(24, 7);
const target = { origin: "https://relay.example", route: route.toString("base64url"), hostKey: Buffer.alloc(32, 8).toString("base64url") };
const channel = new api.RelayChannel(JSON.stringify(target), new Uint8Array(32));
try {
  assert.deepEqual(channel.connect(), Uint8Array.of(3, 2, ...route));
  assert.throws(() => channel.ready(Uint8Array.of(6, 1, ...new Uint8Array(16))));
  assert.throws(() => channel.ready(new TextEncoder().encode('{"type":"ready"}')));
} finally {
  channel.free();
}
