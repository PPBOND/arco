import type { ThreadSummary } from "~/api/types";
import type { MessageKey } from "~/i18n";
import { samePath } from "./format.ts";
import { hasUnseenFailure, isRunning } from "./sidebarPlaces.ts";

/** Names shared with the core, see arco-proto: the option that lets a new conversation start child
 *  sessions, and the tool that starts one. */
export const CHILD_SESSIONS_OPTION = "arcoChildSessions";
export const START_CHILD_TOOL = "arco_start_child";

/** What the other child tools do. The one that starts a child shows its task instead. */
export const CHILD_TOOL_TITLES: Record<string, MessageKey> = {
  arco_read_child: "item.readChild",
  arco_message_child: "item.messageChild",
  arco_stop_child: "item.stopChild",
  arco_list_agents: "item.listAgents",
  arco_list_children: "item.listChildren",
  arco_archive_children: "item.archiveChildren",
};

/** The conversation that a child belongs to, if there is one to open. A step of a workflow has its run
 *  in that place, which is no conversation. */
export function parentSession({ id, parent }: Pick<ThreadSummary, "id" | "parent">) {
  return parent && !parent.threadId.startsWith("workflow:") && parent.threadId !== id ? parent.threadId : undefined;
}

/** The name that a message of Arco has in quotes before the ID of a child. One that never started
 *  has no other. */
export function calledInNews(text: string, childId: string) {
  for (const line of text.split("\n")) {
    const at = line.indexOf(childId);
    if (at < 0) continue;
    const name = line.slice(0, at).replace(/[(（ ]+$/, "").match(/["「](.+)["」]$/)?.[1];
    if (name) return name;
  }
}

/** All children of a conversation: those that need the user, then those that work and the others,
 *  each by their start. The archived ones are apart. */
export function arrangeChildren(children: ThreadSummary[]) {
  const rank = (child: ThreadSummary) =>
    child.status === "awaiting_input" ? 0 : hasUnseenFailure(child) ? 1 : isRunning(child) ? 2 : 3;
  const start = (child: ThreadSummary) => child.createdAt ?? child.updatedAt;
  const sorted = [...children].sort((a, b) => rank(a) - rank(b) || start(a) - start(b));
  return { kept: sorted.filter((child) => !child.archived), archived: sorted.filter((child) => child.archived) };
}

/** The children with a row below their parent in the sidebar, and how many have none because they are
 *  archived, which `shown` can still ask for. The list of all children has those. One that stands
 *  above the projects is neither. */
export function childrenBelow(children: ThreadSummary[], above: ReadonlySet<string>, shown: (child: ThreadSummary) => boolean) {
  const below = children.filter((child) => !above.has(child.id));
  const listed = below.filter((child) => !child.archived || shown(child));
  return { listed, archived: below.length - listed.length };
}

/** The folder that Arco made for a child, and its name: `<data dir>/worktrees/<name>/<repository>`.
 *  A child that works where its parent does has none. */
export function ownWorktree(child: ThreadSummary, parent: ThreadSummary | undefined, dataDir: string | undefined) {
  if (!child.cwd || !child.parent?.delegated || samePath(child.cwd, parent?.cwd)) return null;
  const parts = child.cwd.split(/[\\/]/);
  const at = parts.findIndex((part) => part.toLowerCase() === "worktrees");
  const root = parts.slice(0, at).join("/");
  const arcos = samePath(root, dataDir?.replaceAll("\\", "/")) || parts[at - 1]?.toLowerCase() === ".arco";
  return at > 0 && arcos && parts[at + 1] ? { path: child.cwd, name: parts[at + 1]! } : null;
}
