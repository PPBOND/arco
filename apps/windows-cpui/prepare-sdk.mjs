import {execFileSync} from "node:child_process";
import {existsSync, mkdirSync, mkdtempSync, renameSync} from "node:fs";
import {dirname, join} from "node:path";
import {fileURLToPath} from "node:url";

const root=fileURLToPath(new URL("../../",import.meta.url));
const sdk=join(root,".orchestra","cpui-sdk");
const revision="4da1047e52188abc401ef2c61330541dffafb34a";
const prototypeTree="7326dee44f1d3847ba4a90df4b500bdea54d2dd5";
const documentTree="3cabd194c0f51ae60f7a53acb7bdfeeed16062de";
const formattedTree="3f86b5bcc9a4020540ef919030335f4a455c006b";
const iconTree="52709edde617537b015726a839758ee653333abd";
const previousTree="e1070c0ed00b64977fcfcc668c29c3fcdef391b5";
const tree="f5e1349b346f4f8811269198d0f7938f3a2d07e6";
const scrollPatch=join(root,"third_party","cpui","scroll.patch");
const taskbarPatch=join(root,"third_party","cpui","taskbar-icon.patch");
const formatPatch=join(root,"third_party","cpui","rustfmt.patch");
const patch=join(root,"third_party","cpui","animated-gif.patch");
const documentPatch=join(root,"third_party","cpui","native-document.patch");
function git(cwd,...args){
  return execFileSync("git",["-c","core.autocrlf=false",...args],{cwd,encoding:"utf8"}).trim();
}
function preparePinnedTree(dir){
  if(git(dir,"rev-parse","HEAD")!==revision || git(dir,"diff","--name-only"))return;
  const current=git(dir,"write-tree");
  if(current===documentTree || current===formattedTree){
    git(dir,"apply","--index",taskbarPatch);
  }
  if(git(dir,"write-tree")===iconTree){
    git(dir,"apply","--index","--unidiff-zero",formatPatch);
  }
  if(git(dir,"write-tree")===previousTree){
    git(dir,"apply","--index",scrollPatch);
  }
}
function verify(dir){
  if(git(dir,"rev-parse","HEAD")!==revision || git(dir,"write-tree")!==tree || git(dir,"diff","--name-only")){
    throw Error("The SDK differs from the pinned, patched source. Preserve local edits and use a fresh checkout.");
  }
}
if(!existsSync(sdk)){
  mkdirSync(dirname(sdk),{recursive:true});
  const temp=mkdtempSync(join(dirname(sdk),"cpui-sdk-"));
  git(temp,"init","--quiet");
  git(temp,"fetch","--quiet","--depth=1","https://github.com/DEEIX-AI/cpui.git",revision);
  git(temp,"checkout","--quiet","--detach","FETCH_HEAD");
  git(temp,"apply","--index",patch);
  git(temp,"apply","--index",documentPatch);
  preparePinnedTree(temp);
  verify(temp);
  renameSync(temp,sdk);
}
if(git(sdk,"rev-parse","HEAD")===revision && git(sdk,"write-tree")===prototypeTree && !git(sdk,"diff","--name-only")) {
  git(sdk,"apply","--index",documentPatch);
}
preparePinnedTree(sdk);
verify(sdk);
console.log("CPUI SDK ready at "+sdk);
