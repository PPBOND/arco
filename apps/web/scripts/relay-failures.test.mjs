import assert from "node:assert/strict";
import test from "node:test";
import { watchFailures } from "../src/relay/failures.ts";

const page = Object.assign(new EventTarget(), { hidden: false });
globalThis.document = page;
const hide = (hidden) => {
  page.hidden = hidden;
  page.dispatchEvent(new Event("visibilitychange"));
};

test("a failure counts as seen once the open conversation is in front of the user", () => {
  const seen = [];
  const failures = watchFailures((threadId, failureId) => seen.push(`${threadId} ${failureId}`));
  failures.show({ id: "A", unseenFailureId: "1" });
  assert.deepEqual(seen, ["A 1"]);
  hide(true);
  failures.show({ id: "A", unseenFailureId: "2" });
  failures.show({ id: "A", unseenFailureId: "2" });
  assert.deepEqual(seen, ["A 1"], "the phone is in a pocket");
  hide(false);
  assert.deepEqual(seen, ["A 1", "A 2"]);
  hide(true);
  hide(false);
  failures.show({ id: "A", unseenFailureId: "2" });
  assert.deepEqual(seen, ["A 1", "A 2"], "each is told once");
  hide(true);
  failures.show({ id: "A", unseenFailureId: "3" });
  failures.stop();
  hide(false);
  assert.deepEqual(seen, ["A 1", "A 2"], "the user came back to another conversation");
});
