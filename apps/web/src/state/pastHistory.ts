import { create } from "zustand";
import type { ModelTarget } from "~/api/bindings/ModelTarget";
import { client } from "~/api/client";
import { createPast } from "./pastSegments";
import { errorMessage } from "./toast";

export { canLoadEarlier, type PastSegment, pastSegment, storedItem, takeoverItem } from "./pastSegments";

export const { usePast, checkPast, handlePastEvent, loadEarlier, findPast } = createPast({
  request: (method, params) => client().request(method, params),
  explain: errorMessage,
});

/** By folder, what the models are called there. */
export const useModelTargets = create<Record<string, ModelTarget[]>>(() => ({}));
const asked = new Set<string>();

/** The core answers that from what it has stored, and starts no agent for it. */
export function loadModelNames(cwd: string) {
  if (asked.has(cwd)) return;
  asked.add(cwd);
  client().request("conversations.targets", { cwd }).then(
    (targets) => { if (Array.isArray(targets)) useModelTargets.setState({ [cwd]: targets }); },
    () => asked.delete(cwd),
  );
}
