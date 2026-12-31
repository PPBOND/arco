import {execFileSync} from "node:child_process";
import {existsSync, mkdirSync, mkdtempSync, renameSync} from "node:fs";
import {dirname, join} from "node:path";
import {fileURLToPath} from "node:url";

const root=fileURLToPath(new URL("../../",import.meta.url));
const sdk=join(root,".orchestra","cpui-sdk");
// CPUI v0.3.0 plus the two reviewed changes from dev. Never follow a moving ref.
const revision = "6987c46fff839ce23111bcb3754d167e0b4d6978";
const tree = "cf7cff26f0fbbd07370be14a94cde70abf3468c6";
const patches = ["upstream-0.3.patch", "arco-0.3.patch", "caret-0.3.patch", "sticky-list-0.3.patch", "link-menu-0.3.patch", "reference-0.3.patch", "image-paste-0.3.patch", "format-0.3.patch", "overlay-bounds-0.3.patch", "selection-menu-0.3.patch", "scroll-damage-0.3.patch", "rich-layout-0.3.patch", "layout-damage-0.3.patch", "covered-scroll-0.3.patch", "scroll-extent-0.3.patch", "width-0.3.patch", "scroll-text-0.3.patch"];
patches.push("document-copy-0.3.patch");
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
  if (head === revision && hash === "2000cdaff44e8d45d573ca39acb244c7d20c5380") {
    return !git(dir, "diff", "--name-only");
  }
  return ((head === previous && knownTrees.has(hash)) ||
    (head === revision && ["b0009b27def3757a3304607d9830b26659d0f564", "2ae886be2e58de85cad312dc16d39bf2aa8d71ca", "f56803a0d1944517d689fca58d9e8431f717e2eb", "86a56d4fb8ba1a73c10703685e56d61974dd2977", "ebb9150f9e024407f017a3857f6f5375028dd5c1", "90e263341bab6a3a8f8facd27f0629e5f5e93e2c", "63e68aae041c3245a625b69f06d4e963cafaa0d8", "ffe37c7358506e206806ed2e1b88143f9feb940b", "c4553d616bd8330bcefd899ddf03a72be4f7dae1", "083af3e674b733be20205b0789fff13712e643aa", "5920c0750e56522bd65f54d34a8ee3adac9cc5ae", "cbca2d4ae72a00766698af2567e5a27d0766859a", "c84e78cf76da14165127dca92c028b40de12d5f8", "b1d4bfaaf900eb1bc5d26359a9b15b369468f8d2", "2fdcbc268424aa38ea1dfb5a20d1bef651f1b35b", "c3ac8eab575ee30231566aa2ee30ef794bddabe0", "02975b9351ae8c51cfa612232082e07edaccb879", "99968a873ed7d3025a8e60ec154d0db24335985e", "1ba405a96c76d162f146c5ef5a7df6db7c18234d"].includes(hash))) && !git(dir, "diff", "--name-only");
}

const migrate = existsSync(sdk) && isPrevious(sdk);
if (!existsSync(sdk) || migrate) {
  mkdirSync(dirname(sdk), { recursive: true });
  const temp = mkdtempSync(join(dirname(sdk), "cpui-sdk-"));
  git(temp, "init", "--quiet");
  // An upgrade of the patch series already has the pinned upstream commit locally.
  const source = migrate && git(sdk, "rev-parse", "HEAD") === revision ? sdk : "https://github.com/DEEIX-AI/cpui.git";
  git(temp, "fetch", "--quiet", "--depth=1", source, revision);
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
