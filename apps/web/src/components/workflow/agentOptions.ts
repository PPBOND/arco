import { useEffect, useState } from "react";
import { client } from "~/api/client";
import type { ConfigOption } from "~/api/bindings/ConfigOption";
import { menuKey } from "./team";

/**
 * One read per agent, project and signed-in account while a team view is open; every role's menus
 * reuse it. Models and access can differ between projects and accounts, so a launch reads them for
 * its own folder and the account its preview names.
 */
const cache = new Map<string, Promise<ConfigOption[]>>();

export function useAgentOptions(agentId: string | null | undefined, cwd?: string | null, account?: string | null) {
  const key = agentId ? menuKey(agentId, cwd, account) : null;
  // The options belong to the agent and folder they were read for: another one shows none until
  // its own arrive, so no choice of the previous agent can be made for the next.
  const [read, setRead] = useState<{ key: string | null; options: ConfigOption[] }>({ key: null, options: [] });
  useEffect(() => {
    if (!agentId || !key) return;
    let live = true;
    let pending = cache.get(key);
    if (!pending) {
      pending = client().request("agents.options", { agentId, cwd: cwd ?? undefined }).then((r) => r.options).catch(() => {
        // A failed read is tried again the next time a menu needs it.
        cache.delete(key);
        return [];
      });
      cache.set(key, pending);
    }
    void pending.then((options) => { if (live) setRead({ key, options }); });
    return () => { live = false; };
  }, [agentId, cwd, key]);
  return read.key === key ? read.options : [];
}
