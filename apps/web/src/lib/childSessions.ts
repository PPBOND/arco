import type { MessageKey } from "~/i18n";

/** Names shared with the core, see arco-proto: the option that lets a new conversation start child
 *  sessions, and the tool that starts one. */
export const CHILD_SESSIONS_OPTION = "arcoChildSessions";
export const START_CHILD_TOOL = "arco_start_child";

/** What the other child tools do. The one that starts a child shows its task instead. */
export const CHILD_TOOL_TITLES: Record<string, MessageKey> = {
  arco_read_child: "item.readChild",
  arco_message_child: "item.messageChild",
  arco_stop_child: "item.stopChild",
};
