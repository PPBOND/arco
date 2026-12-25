import { createContext, useContext } from "react";
import type { Item } from "~/api/types";

/** The working directory of the thread being rendered, for showing paths relative to it. */
export const ThreadCwdContext = createContext<string | null>(null);

export const useThreadCwd = () => useContext(ThreadCwdContext);

/** Nothing observes a call that outlived its turn once its session is gone, so one still marked in
 * progress at or before this ordinal has an unknown outcome. */
export const UnobservedCallsContext = createContext(-1);

export const useUnobservedBefore = () => useContext(UnobservedCallsContext);

export const unobservedBefore = (observed: boolean, items: Item[] | undefined) =>
  observed ? -1 : (items?.findLast((item) => item.type === "turn_end")?.ordinal ?? -1);
