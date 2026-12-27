import assert from "node:assert/strict";
import test from "node:test";
import { arrangeChildren, calledInNews, childrenBelow, ownWorktree, parentSession } from "../src/lib/childSessions.ts";
import { liftThreads } from "../src/lib/sidebarPlaces.ts";

const thread = (id, status = "idle", more = {}) => ({ id, status, updatedAt: 9, createdAt: 1, archived: false, ...more });

test("the list of children begins with those that need the user and ends with the archived ones", () => {
  const { kept, archived } = arrangeChildren([
    thread("done", "idle", { createdAt: 1 }),
    thread("works", "running", { createdAt: 5 }),
    thread("works longer", "running", { createdAt: 2 }),
    thread("put away", "idle", { archived: true }),
    thread("seen", "error", { createdAt: 3 }),
    thread("failed", "error", { createdAt: 6, unseenFailureId: "1" }),
    thread("asks", "awaiting_input", { createdAt: 7 }),
    thread("only a hook runs", "running", { createdAt: 4, afterAnswer: "Stop hook" }),
  ]);
  assert.deepEqual(kept.map(({ id }) => id), ["asks", "failed", "works longer", "works", "done", "seen", "only a hook runs"]);
  assert.deepEqual(archived.map(({ id }) => id), ["put away"]);
});

test("what nobody has seen is found above the projects until it is put away, and a question always", () => {
  const parent = { threadId: "parent", delegated: true, callId: null };
  const children = [
    thread("asks", "awaiting_input", { parent }),
    thread("failed", "error", { parent, unseenFailureId: "1" }),
    thread("done", "idle", { parent }),
    thread("read", "idle", { parent }),
  ];
  const places = { unreadCompleted: { done: true }, showArchived: false, showInternal: false, opened: null };
  const rows = (list, shown = () => false) => {
    const { waiting, finished } = liftThreads(Object.fromEntries(list.map((child) => [child.id, child])), places);
    const above = [...waiting, ...finished].map(({ id }) => id);
    const { listed, archived } = childrenBelow(list, new Set(above), shown);
    return [above, listed.map(({ id }) => id), archived];
  };
  assert.deepEqual(rows(children), [["asks", "failed", "done"], ["read"], 0]);
  const away = children.map((child) => ({ ...child, archived: true }));
  assert.deepEqual(rows(away), [["asks"], [], 3]);
  assert.deepEqual(rows(away, (child) => child.id === "read"), [["asks"], ["read"], 2], "one that is open");
});

test("a child that never started has the name that its parent gave it", () => {
  const several = "Arco：2 个子会话有了结果。用 arco_read_child 逐个读取：\n- 「核对 \"README\"（中文）」（starting:1a2b）这一轮失败了\n- codex:x 第 2 轮已结束";
  assert.equal(calledInNews(several, "starting:1a2b"), '核对 "README"（中文）');
  assert.equal(calledInNews(several, "codex:x"), undefined);
  assert.equal(calledInNews('Arco: the child session "Read (all) files" (starting:1a2b) failed.', "starting:1a2b"), "Read (all) files");
});

test("only a folder that Arco made for a child counts as its worktree", () => {
  const link = { threadId: "parent", delegated: true };
  const parent = { cwd: "C:\\Work\\arco" };
  const own = (cwd, more = {}, dataDir = "C:\\Users\\a\\.arco") => ownWorktree({ cwd, parent: link, ...more }, parent, dataDir)?.name ?? null;
  assert.equal(own("C:\\Users\\a\\.arco\\worktrees\\3f2a\\arco"), "3f2a");
  assert.equal(own("/data/arco/worktrees/0b1c/arco", {}, "/data/arco"), "0b1c");
  assert.equal(own("c:/work/arco/"), null, "the folder of its parent");
  assert.equal(own("/repo/worktrees/feature/arco", {}, "/data/arco"), null, "one that the user made");
  assert.equal(own("C:\\Users\\a\\.arco\\worktrees\\3f2a\\arco", { parent: { ...link, delegated: false } }), null);
});

test("the parent of a child can be opened, and the run of a workflow is none", () => {
  const under = (threadId, more = {}) => parentSession({ id: "codex:child", parent: { threadId, delegated: true, callId: "a", confidence: "exact", ...more } });
  assert.equal(under("claude:parent"), "claude:parent");
  assert.equal(under("claude:parent", { delegated: false }), "claude:parent", "one that the agent runs itself");
  assert.equal(under("workflow:1798164952446-a9ba8cd6", { delegated: false, callId: "design" }), undefined);
  assert.equal(under("codex:child"), undefined, "a damaged link");
  assert.equal(parentSession({ id: "codex:child", parent: null }), undefined);
});
