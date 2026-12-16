// Generate both languages from the same host ABI as the target libraries.
import { execFileSync } from "node:child_process";
import { mkdirSync, copyFileSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
process.chdir(root);
const platform = process.argv[2];
if (!["android", "ios", "bindings"].includes(platform)) throw Error("Expected android, ios or bindings");
const run = (tool, ...args) => execFileSync(tool, args, { stdio: "inherit" });
const target = resolve(process.env.CARGO_TARGET_DIR || "target");
const host = resolve(target, "debug");
const name = process.platform === "win32" ? "arco_mobile.dll" :
  process.platform === "darwin" ? "libarco_mobile.dylib" : "libarco_mobile.so";
run("cargo", "build", "--locked", "-p", "arco-mobile", "--features", "bindings");
const generate = (lang, dest) => run(resolve(host, "arco-bindgen"), "generate", "--library", resolve(host, name),
  "--config", "crates/arco-mobile/uniffi.toml", "--language", lang, "--out-dir", dest, "--no-format", "--metadata-no-deps");
if (platform !== "ios") generate("kotlin", "apps/android/app/generated/kotlin");
if (platform !== "android") generate("swift", "apps/ios/generated");
const flags = ["build", "--release", "--locked", "-p", "arco-mobile", "--features", "ffi", "--lib"];
if (platform === "android") {
  // Keep caller flags; cargo's encoded form has precedence over RUSTFLAGS.
  if (process.env.CARGO_ENCODED_RUSTFLAGS) {
    process.env.CARGO_ENCODED_RUSTFLAGS += "\x1f-C\x1flink-arg=-Wl,-z,max-page-size=16384";
  } else {
    process.env.RUSTFLAGS = ((process.env.RUSTFLAGS || "") + " -C link-arg=-Wl,-z,max-page-size=16384").trim();
  }
run("cargo", "ndk", "-t", "arm64-v8a", "-t", "x86_64", "--platform", "28", "-o", "apps/android/app/generated/jniLibs", ...flags);
}
if (platform === "ios") {
  const triple = process.argv.includes("--simulator") ? "aarch64-apple-ios-sim" : "aarch64-apple-ios";
  run("cargo", ...flags, "--target", triple);
  const lib = resolve(root, "apps/ios/generated/libarco_mobile.a");
  mkdirSync(dirname(lib), { recursive: true });
  copyFileSync(resolve(target, triple, "release/libarco_mobile.a"), lib);
  run("xcodegen", "generate", "--spec", "apps/ios/project.yml");
}
