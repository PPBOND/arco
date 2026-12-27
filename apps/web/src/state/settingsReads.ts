import type { Settings } from "~/api/types";

interface Page {
  read: () => Promise<Settings>;
  shown: () => Settings | null;
  show: (settings: Settings) => void;
}

/** `next` with every part of `before` that stayed the same, so that a form on one keeps what the user types. */
function keepParts(before: unknown, next: unknown): unknown {
  if (!before || !next || typeof before !== "object" || typeof next !== "object" || Array.isArray(before) !== Array.isArray(next)) return next;
  const old = before as Record<string, unknown>;
  const parts = next as Record<string, unknown>;
  const keys = Object.keys(parts);
  for (const key of keys) parts[key] = keepParts(old[key], parts[key]);
  return keys.length === Object.keys(old).length && keys.every((key) => key in old && parts[key] === old[key]) ? before : next;
}

/** Reads the settings for a page that shows them while any client can change them. */
export function settingsReads({ read, shown, show }: Page) {
  let reading: Promise<Settings> | null = null;
  let changes = 0;
  let following = false;

  // An answer that was on its way when the settings changed can still have the old ones.
  const readCurrent = async (): Promise<Settings> => {
    const before = changes;
    const settings = await read();
    return before === changes ? settings : readCurrent();
  };
  const fetch = () => reading ??= readCurrent().finally(() => { reading = null; });

  return {
    fetch,

    /** Some client changed them. A page that has not shown any reads them when it does. */
    async changed() {
      changes += 1;
      if (following) return;
      following = true;
      try {
        for (let before = shown(); before; before = shown()) {
          const settings = await fetch();
          // The answer to a change made here came in between, and either can be the newer one.
          if (shown() !== before) continue;
          show(keepParts(before, settings) as Settings);
          return;
        }
      } finally {
        following = false;
      }
    },
  };
}
