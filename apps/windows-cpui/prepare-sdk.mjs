import {execFileSync} from "node:child_process";
import {existsSync, mkdirSync, mkdtempSync, renameSync} from "node:fs";
import {dirname, join} from "node:path";
import {fileURLToPath} from "node:url";

const root=fileURLToPath(new URL("../../",import.meta.url));
const sdk=join(root,".orchestra","cpui-sdk");
// CPUI v0.3.0 plus the two reviewed changes from dev. Never follow a moving ref.
const revision = "6987c46fff839ce23111bcb3754d167e0b4d6978";
const tree = "083af3e674b733be20205b0789fff13712e643aa";
const patches = ["upstream-0.3.patch", "arco-0.3.patch", "caret-0.3.patch", "sticky-list-0.3.patch", "link-menu-0.3.patch", "reference-0.3.patch", "image-paste-0.3.patch", "format-0.3.patch", "overlay-bounds-0.3.patch", "selection-menu-0.3.patch"];
const previous = "4da1047e52188abc401ef2c61330541dffafb34a";
const knownTrees = new Set([
  "7326dee44f1d3847ba4a90df4b500bdea54d2dd5",
  "3cabd194c0f51ae60f7a53acb7bdfeeed16062de",
  "3f86b5bcc9a4020540ef919030335f4a455c006b",
  "52709edde617537b015726a839758ee653333abd",
  "e1070c0ed00b64977fcfcc668c29c3fcdef391b5",
  "f5e1349b346f4f8811269198d0f7938f3a2d07e6",
  "ef6891142431173248a0dda7d6d0b09addf3782c",
]);

function git(cwd, ...args) {
  return execFileSync("git", ["-c", "core.autocrlf=false", ...args], { cwd, encoding: "utf8" }).trim();
}

function verify(dir) {
  if (git(dir, "rev-parse", "HEAD") !== revision || git(dir, "write-tree") !== tree || git(dir, "diff", "--name-only")) {
    throw Error("The SDK differs from the pinned, patched source. Preserve local edits and use a fresh checkout.");
  }
}

function isPrevious(dir) {
  const head = git(dir, "rev-parse", "HEAD");
  const hash = git(dir, "write-tree");
  return ((head === previous && knownTrees.has(hash)) ||
    (head === revision && ["b0009b27def3757a3304607d9830b26659d0f564", "2ae886be2e58de85cad312dc16d39bf2aa8d71ca", "f56803a0d1944517d689fca58d9e8431f717e2eb", "86a56d4fb8ba1a73c10703685e56d61974dd2977", "ebb9150f9e024407f017a3857f6f5375028dd5c1", "90e263341bab6a3a8f8facd27f0629e5f5e93e2c", "63e68aae041c3245a625b69f06d4e963cafaa0d8", "ffe37c7358506e206806ed2e1b88143f9feb940b", "c4553d616bd8330bcefd899ddf03a72be4f7dae1"].includes(hash))) && !git(dir, "diff", "--name-only");
}

const migrate = existsSync(sdk) && isPrevious(sdk);
if (!existsSync(sdk) || migrate) {
  mkdirSync(dirname(sdk), { recursive: true });
  const temp = mkdtempSync(join(dirname(sdk), "cpui-sdk-"));
  git(temp, "init", "--quiet");
  git(temp, "fetch", "--quiet", "--depth=1", "https://github.com/DEEIX-AI/cpui.git", revision);
  git(temp, "checkout", "--quiet", "--detach", "FETCH_HEAD");
  for (const name of patches) {
    git(temp, "apply", "--index", join(root, "third_party", "cpui", name));
  }
  verify(temp);
  // Swap only after verifying the entire patch series. Keep the previous
  // checkout (including untracked files) available for rollback.
  if (migrate) {
    if (!isPrevious(sdk)) throw Error("The SDK changed during preparation.");
    const saved = temp + "-previous";
    renameSync(sdk, saved);
    try {
      renameSync(temp, sdk);
    } catch (error) {
      if (!existsSync(sdk)) renameSync(saved, sdk);
      throw error;
    }
    console.log("Previous CPUI SDK preserved at " + saved);
  } else {
    renameSync(temp, sdk);
  }
}
verify(sdk);
console.log("CPUI SDK ready at " + sdk);
