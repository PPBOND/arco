import type { ThreadSummary } from "../api/bindings/ThreadSummary";

type Shown = Pick<ThreadSummary, "id" | "unseenFailureId">;

/** Says which failures the user has seen: those of the open conversation. Nobody looks at a page in the
 *  background, so what fails meanwhile counts once the page is back in front. */
export function watchFailures(seen: (threadId: string, failureId: string) => void) {
  const told = new Set<string>();
  let shown: Shown | undefined;
  const look = () => {
    const failureId = shown?.unseenFailureId;
    if (!shown || !failureId || document.hidden || told.has(failureId)) return;
    told.add(failureId);
    seen(shown.id, failureId);
  };
  document.addEventListener("visibilitychange", look);
  return {
    show(thread?: Shown) {
      shown = thread;
      look();
    },
    stop() {
      document.removeEventListener("visibilitychange", look);
    },
  };
}
