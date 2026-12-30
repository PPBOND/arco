// Stage the original distribution (including licenses) without running it.
// Offline builders can supply a previously downloaded archive.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";

const manifest = JSON.parse(await readFile(new URL("../../crates/arco-core/src/computer/releases.json", import.meta.url), "utf8"));
const [folder, target = ({ win32: "windows", darwin: "macos", linux: "linux" })[process.platform] + "-" +
  ({ x64: "x86_64", arm64: "aarch64" })[process.arch], local] = process.argv.slice(2);
const release = manifest.targets[target];
if (!folder || !release) throw new Error("Expected a destination and supported DeskDive target");
const windows = target.startsWith("windows-");
const dest = resolve(folder, windows ? "DeskDive.zip" : "DeskDive.tar.gz");
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
const source = local || process.env.ARCO_DESKDIVE_ARCHIVE;
await mkdir(folder, {recursive: true});
const staging = await mkdtemp(join(resolve(folder), ".deskdive-"));
try {
  const archive = join(staging, release.asset);
  if (source) {
    await writeFile(archive, await readFile(source));
  } else {
    const url = "https://github.com/lymvista/DeskDive/releases/download/v" + manifest.version + "/" + release.asset;
    execFileSync(process.platform === "win32" ? "curl.exe" : "curl", [
      "--proto", "=https", "--proto-redir", "=https", "--fail", "--silent", "--show-error", "--location",
      "--retry", "2", "--max-time", "120", "--output", archive, url,
    ], {windowsHide: true});
  }
  if (digest(await readFile(archive)) !== release.archive) throw new Error("DeskDive archive digest mismatch");
  const binary = execFileSync("tar", ["-xOf", archive, windows ? "deskdive.exe" : "deskdive"],
    {windowsHide: true, maxBuffer: 64 * 1024 * 1024});
  if (digest(binary) !== release.binary) throw new Error("DeskDive executable digest mismatch");
  await rename(archive, dest);
  console.log("Bundled DeskDive " + manifest.version + " for " + target);
} finally {
  await rm(staging, {recursive: true, force: true});
}
