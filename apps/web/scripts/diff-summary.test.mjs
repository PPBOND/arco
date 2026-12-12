import assert from "node:assert/strict";
import test from "node:test";
import { lineDiff, parseUnified, summarizeDiff } from "../src/lib/lineDiff.ts";

function counts(lines) {
  return {
    additions: lines.filter((line) => line.kind === "add").length,
    deletions: lines.filter((line) => line.kind === "del").length,
  };
}

test("the compact summary matches the displayed unified diff", () => {
  for (const unified of [
    "diff --git a/f b/f\nindex 123..456\n--- a/f\n+++ b/f\n@@ -1,2 +1,3 @@\n same\n-removed\n+first\n+second\n",
    "a newly added file\nwithout a hunk\n",
    "@@ -2,1 +2,1 @@\r\n--- old\r\n+++ new\r\n-\r\n+",
  ]) {
    const block = { unified, oldText: null, newText: null };
    assert.deepEqual(summarizeDiff(block), counts(parseUnified(unified)));
    assert.equal(summarizeDiff(block), summarizeDiff(block));
  }
});

test("text-only summaries preserve alignment and new-file line counts", () => {
  const oldText = "same\nold\nanchor\nrepeat\nrepeat\nlast";
  const newText = "same\nfirst\nsecond\nanchor\nrepeat\nlast";
  assert.deepEqual(summarizeDiff({ unified: null, oldText, newText }), counts(lineDiff(oldText, newText)));
  assert.deepEqual(summarizeDiff({ unified: null, oldText: null, newText: "first\nsecond\n" }), {
    additions: 3, deletions: 0,
  });
});
