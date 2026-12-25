import type { ThreadSummary } from "~/api/types";

/** The lists above the projects: what waits for the user, and what finished while they looked
 *  elsewhere. A conversation in one of them has no row in its project. */
export type Above = "waiting" | "finished";

/** The open conversation, and the list that had it when the user opened it. */
export interface Opened {
  threadId: string;
  above: Above | null;
}

export interface Places {
  unreadCompleted: Readonly<Record<string, boolean>>;
  showArchived: boolean;
  showInternal: boolean;
  opened: Opened | null;
}

type Threads = Readonly<Record<string, ThreadSummary>>;

export function isCatalogStub(thread: Pick<ThreadSummary, "origin">) {
  return !!thread.origin?.startsWith("Codex desktop catalog (");
}

export function hasUnseenFailure(thread: Pick<ThreadSummary, "status" | "unseenFailureId">) {
  return thread.status === "error" && !!thread.unseenFailureId;
}

/** Whether the user is told how a conversation ends. A child that an agent started tells that agent,
 *  unless the user began the turn. One that the user started is theirs like any other. */
export function tellsUser(thread: Pick<ThreadSummary, "parent" | "lastTurn">) {
  return !thread.parent || (thread.parent.delegated && (!thread.parent.callId || !!thread.lastTurn?.forUser));
}

/** Whether a conversation can be marked as finished while nobody looked. The child of an agent gets
 *  that mark only where the user is told, and has it until they look, also while its parent goes on
 *  with it. What an agent runs inside of its own session shows nowhere else. */
export function keepsUnread(thread: Pick<ThreadSummary, "parent">) {
  return !thread.parent || thread.parent.delegated;
}

/** Whether the agent works. Once it has answered, only a hook of the user still runs. */
export function isRunning(thread: Pick<ThreadSummary, "status" | "afterAnswer">) {
  return thread.status === "running" && !thread.afterAnswer;
}

/** The child session that its parent names in its header: one that needs the user, or else one that
 *  works. How the others ended is at the steps that started them. */
export function childInHand(threads: ThreadSummary[], parentId: string): ThreadSummary | null {
  const rank = (child: ThreadSummary) =>
    child.status === "awaiting_input" ? 0 : hasUnseenFailure(child) ? 1 : isRunning(child) ? 2 : 3;
  const children = threads.filter((child) =>
    child.parent?.delegated && child.parent.threadId === parentId && !child.archived && rank(child) < 3);
  // The newest of several, by its start. All that work change all the time, and the name must stay.
  children.sort((a, b) => rank(a) - rank(b) || (b.createdAt ?? 0) - (a.createdAt ?? 0) || (a.id < b.id ? -1 : 1));
  return children[0] ?? null;
}

/** What works has a row, whatever is filtered, archived or hidden: the user has to see it and to be
 *  able to stop it. */
export function alwaysListed(thread: Pick<ThreadSummary, "status" | "internal" | "live">) {
  return thread.status === "running" && (!thread.internal || thread.live);
}

/** The sessions above each one that runs. A folded parent shows that something below it works. */
export function busyParents(threads: Threads) {
  const busy = new Set<string>();
  for (const thread of Object.values(threads)) {
    if (!isRunning(thread)) continue;
    // Stops at a parent that is known, which also ends the loop of a damaged link.
    for (let id = thread.parent?.threadId; id && !busy.has(id); id = threads[id]?.parent?.threadId) busy.add(id);
  }
  return busy;
}

/** The list above the projects for a conversation that needs the user. `childWorks` says that a
 *  session below it runs, so it is not done yet. */
export function needsUser(thread: ThreadSummary, places: Places, childWorks: boolean): Above | null {
  if (isCatalogStub(thread)) return null;
  // Whoever asks gets an answer: Codex counts its own sub-agents as internal.
  if (thread.status === "awaiting_input") return "waiting";
  if ((thread.archived && !places.showArchived) || (thread.internal && !places.showInternal && !thread.live)) return null;
  if (hasUnseenFailure(thread) && tellsUser(thread)) return "waiting";
  return places.unreadCompleted[thread.id] && keepsUnread(thread) && !isRunning(thread) && !childWorks ? "finished" : null;
}

/** The list above the projects that has a conversation. The open one keeps its place, so that no
 *  row moves under the pointer. It leaves once it works again or is archived. */
export function placeAbove(thread: ThreadSummary, places: Places, childWorks: boolean): Above | null {
  if (thread.id !== places.opened?.threadId) return needsUser(thread, places, childWorks);
  if (isRunning(thread) || (thread.archived && !places.showArchived)) return null;
  return places.opened.above;
}

/** All that stands above the projects, except what the user pinned. */
export function liftThreads(threads: Threads, places: Places, busy = busyParents(threads)) {
  const lists: Record<Above, ThreadSummary[]> = { waiting: [], finished: [] };
  for (const thread of Object.values(threads)) {
    const above = placeAbove(thread, places, busy.has(thread.id));
    if (above) lists[above].push(thread);
  }
  // An agent that waits for an answer cannot go on without it.
  const asks = (thread: ThreadSummary) => Number(thread.status === "awaiting_input");
  lists.waiting.sort((a, b) => asks(b) - asks(a) || byLatest(a, b));
  lists.finished.sort(byLatest);
  return lists;
}

function byLatest(a: ThreadSummary, b: ThreadSummary) {
  return b.updatedAt - a.updatedAt || (a.id < b.id ? -1 : 1);
}

/** The first of a long list. Those that `always` have a place take it from others. */
export function shortList<T>(list: T[], size: number, always: (entry: T) => boolean): T[] {
  if (list.length <= size) return list;
  const page = list.slice(0, size);
  const late = list.slice(size).filter(always);
  let room = size - late.length - page.filter(always).length;
  return [...page.filter((entry) => always(entry) || room-- > 0), ...late];
}
