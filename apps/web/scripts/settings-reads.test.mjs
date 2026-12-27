import assert from "node:assert/strict";
import test from "node:test";
import { settingsReads } from "../src/state/settingsReads.ts";

/** A page, and a host whose answers wait until the test lets them go. */
function open(settings) {
  const page = { settings, host: settings, waiting: [] };
  const reads = settingsReads({
    read: () => new Promise((resolve) => page.waiting.push(resolve)),
    shown: () => page.settings,
    show: (shown) => { page.settings = shown; },
  });
  const answer = async (value = page.host) => {
    page.waiting.shift()(structuredClone(value));
    await new Promise((resolve) => setImmediate(resolve));
  };
  return { page, reads, answer };
}

const agent = (id) => ({ id, name: id, command: "run", args: [], env: {} });
const before = () => ({ idleReleaseMinutes: 30, agents: { codex: { enabled: true, env: { KEY: "one" } }, pi: { enabled: true, env: {} } }, customAcpAgents: [agent("mine")] });

test("what another client changed shows, and the rest stays the same object", async () => {
  const { page, reads, answer } = open(before());
  const shown = page.settings;
  page.host = { ...before(), customAcpAgents: [agent("mine"), agent("phone")] };
  page.host.agents.pi = { enabled: false, env: {} };
  const done = reads.changed();
  await answer();
  await done;
  assert.deepEqual(page.settings, page.host);
  // A form on this one still has what the user types.
  assert.equal(page.settings.agents.codex, shown.agents.codex);
  assert.notEqual(page.settings.agents.pi, shown.agents.pi);
  assert.equal(page.settings.customAcpAgents[0], shown.customAcpAgents[0]);

  const same = page.settings;
  const again = reads.changed();
  await answer();
  await again;
  assert.equal(page.settings, same);
});

test("an answer from before the last change is not taken for the settings", async () => {
  const { page, reads, answer } = open(null);
  // Nobody has seen them yet, and the first read is on its way.
  const first = reads.fetch();
  await reads.changed();
  assert.equal(page.waiting.length, 1);
  await answer({ ...before(), idleReleaseMinutes: 1 });
  await answer({ ...before(), idleReleaseMinutes: 2 });
  assert.equal((await first).idleReleaseMinutes, 2);

  page.settings = before();
  const done = Promise.all([reads.changed(), reads.changed()]);
  await answer({ ...before(), idleReleaseMinutes: 3 });
  assert.equal(page.waiting.length, 1, "one request after another");
  await answer({ ...before(), idleReleaseMinutes: 4 });
  await done;
  assert.deepEqual([page.settings.idleReleaseMinutes, page.waiting.length], [4, 0]);
});

test("a change made here is never undone by an older answer", async () => {
  const { page, reads, answer } = open(before());
  const done = reads.changed();
  const own = { ...before(), idleReleaseMinutes: 5 };
  page.settings = own;
  await answer(before());
  assert.equal(page.settings, own);
  page.host = { ...own, customAcpAgents: [] };
  await answer();
  await done;
  assert.deepEqual(page.settings, page.host);
});

test("a page that has not shown the settings does not ask, and a failed read can be repeated", async () => {
  const { page, reads } = open(null);
  await reads.changed();
  assert.equal(page.waiting.length, 0);

  let lost = true;
  const flaky = settingsReads({
    read: async () => { if (lost) throw new Error("connection closed"); return before(); },
    shown: () => page.settings,
    show: (settings) => { page.settings = settings; },
  });
  page.settings = { ...before(), idleReleaseMinutes: 1 };
  await assert.rejects(flaky.changed());
  lost = false;
  await flaky.changed();
  assert.equal(page.settings.idleReleaseMinutes, 30);
});
