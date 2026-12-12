import { CopyIcon, RefreshCwIcon, XIcon } from "~/components/icons";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import type { RawEntry } from "~/api/types";
import { htmlLangTag, useLang, useT } from "~/i18n";
import { clockTime } from "~/lib/format";
import { pageVisible } from "~/lib/desktopChrome";
import { cn, copyText } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { Button } from "./ui/button";
import { Tip } from "./ui/overlay";
import { Spinner } from "./ui/primitives";
import { useHeaderChromeClass, useWindowDragProps } from "./WindowChrome";

type Direction = RawEntry["direction"];
const DIRECTIONS: Direction[] = ["spawn", "sent", "received", "stderr"];
const LOG_LIMIT = 2000;
const keys = new WeakMap<RawEntry, number>();
let nextKey = 0;

function entryKey(entry: RawEntry) {
  let key = keys.get(entry);
  if (key === undefined) {
    key = ++nextKey;
    keys.set(entry, key);
  }
  return key;
}

const directionClass: Record<Direction, string> = {
  sent: "bg-info/10 text-info-foreground",
  received: "bg-success/10 text-success-foreground",
  stderr: "bg-warning/10 text-warning-foreground",
  spawn: "bg-foreground/8 text-foreground",
};

const RawLine = memo(function RawLine({ entry }: { entry: RawEntry }) {
  const t = useT();
  const lang = useLang();
  return (
    <div className="group/raw flex gap-2 border-b border-border/60 px-3 py-1.5 hover:bg-accent/50">
      <div className="flex w-[5.75rem] shrink-0 flex-col items-start gap-1">
        <span className="tabular-nums text-muted-foreground">{clockTime(entry.ts, true, htmlLangTag(lang))}</span>
        <span className={cn("rounded px-1 py-px text-[10px] font-medium uppercase tracking-wide", directionClass[entry.direction])}>
          {t(`raw.dir.${entry.direction}`)}
        </span>
      </div>
      <pre className="min-w-0 flex-1 whitespace-pre-wrap break-all text-foreground/90 select-text">{entry.text}</pre>
      <button
        type="button"
        aria-label={t("common.copy")}
        onClick={() => void copyText(entry.text).then(() => toast.success(t("common.copied")))}
        className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground opacity-0 hover:bg-accent hover:text-foreground group-hover/raw:opacity-100 pointer-coarse:opacity-100"
      >
        <CopyIcon className="size-3" />
      </button>
    </div>
  );
});

/** The wire log: the evidence that Arco forwards exactly what the user typed and nothing else. */
export function RawLogPanel({ threadId }: { threadId: string }) {
  const t = useT();
  const drag = useWindowDragProps();
  const chromeClass = useHeaderChromeClass("drawer");
  const [entries, setEntries] = useState<RawEntry[] | null>(null);
  const [filter, setFilter] = useState<Direction | null>(null);
  const [loading, setLoading] = useState(false);
  const version = useStore((s) => `${s.open[threadId]?.items.length ?? 0}:${s.open[threadId]?.summary.status ?? ""}`);
  const listRef = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const read = useMemo(() => ({
    cursor: undefined as string | undefined,
    prefix: 0,
    active: true,
    pending: false,
    again: false,
  }), [threadId]);

  const load = useCallback(async () => {
    if (!read.active || !pageVisible()) return;
    if (read.pending) {
      read.again = true;
      return;
    }
    read.pending = true;
    setLoading(true);
    try {
      do {
        read.again = false;
        const result = await client().request("threads.raw", { threadId, limit: LOG_LIMIT, cursor: read.cursor });
        if (!read.active) return;
        read.cursor = result.cursor;
        if (!result.append) read.prefix = result.prefixLen ?? 0;
        if (result.append && result.entries.length === 0) continue;
        const list = listRef.current;
        follow.current = !list || list.scrollHeight - list.clientHeight - list.scrollTop < 24;
        const prefix = read.prefix;
        setEntries((previous) => {
          if (!result.append || !previous) return result.entries;
          const budget = Math.max(prefix, Math.min(LOG_LIMIT, result.retained ?? LOG_LIMIT));
          const additions = result.entries.slice(Math.max(0, result.entries.length - budget + prefix));
          const keep = Math.max(prefix, previous.length - budget + prefix + additions.length);
          return [...previous.slice(0, prefix), ...previous.slice(keep), ...additions];
        });
      } while (read.again && pageVisible());
    } catch (error) {
      if (read.active) toast.error(errorMessage(error));
    } finally {
      read.pending = false;
      if (read.active) setLoading(false);
    }
  }, [threadId, read]);

  useEffect(() => {
    read.active = true;
    follow.current = true;
    setEntries(null);
    return () => { read.active = false; };
  }, [read]);

  useEffect(() => {
    const handle = setTimeout(() => void load(), 150);
    return () => clearTimeout(handle);
  }, [load, version]);

  useEffect(() => {
    const onVisibility = () => { if (pageVisible()) void load(); };
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("arco:window-visibility", onVisibility);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("arco:window-visibility", onVisibility);
    };
  }, [load]);

  useLayoutEffect(() => {
    const list = listRef.current;
    if (list && follow.current) list.scrollTop = list.scrollHeight;
  }, [entries]);

  const shown = (entries ?? []).filter((entry) => !filter || entry.direction === filter);
  return (
    <>
      <div {...drag} className={cn("flex h-(--workspace-topbar-height) shrink-0 items-center gap-2 ps-4 pe-2", chromeClass)}>
        <div className="min-w-0 flex-1">
          <div className="text-sm font-medium">{t("raw.title")}</div>
          <div className="line-clamp-2 text-xs text-muted-foreground" title={t("raw.subtitle")}>{t("raw.subtitle")}</div>
        </div>
        <Tip label={t("raw.refresh")}>
          <Button size="icon-sm" variant="ghost" aria-label={t("raw.refresh")} onClick={() => void load()}>
            {loading ? <Spinner className="size-3.5" /> : <RefreshCwIcon />}
          </Button>
        </Tip>
        <Button
          size="xs"
          variant="outline"
          disabled={!entries?.length}
          onClick={() =>
            void copyText(shown.map((entry) => JSON.stringify(entry)).join("\n")).then(() => toast.success(t("common.copied")))
          }
        >
          <CopyIcon />
          {t("raw.copyAll")}
        </Button>
        <Button size="icon-sm" variant="ghost" aria-label={t("common.close")} onClick={actions.closeDrawer}>
          <XIcon />
        </Button>
      </div>
      <div className="flex shrink-0 items-center gap-1 border-b px-3 pb-2">
        {[null, ...DIRECTIONS].map((direction) => (
          <button
            key={direction ?? "all"}
            type="button"
            aria-pressed={filter === direction}
            onClick={() => setFilter(direction)}
            className={cn(
              "h-6 rounded-md px-2 text-xs font-medium text-muted-foreground hover:bg-accent hover:text-foreground",
              filter === direction && "bg-accent text-foreground",
            )}
          >
            {direction ? t(`raw.dir.${direction}`) : t("raw.filterAll")}
          </button>
        ))}
        <span className="ms-auto text-xs tabular-nums text-muted-foreground">{t("raw.entries", { n: shown.length })}</span>
      </div>
      <div ref={listRef} className="min-h-0 flex-1 overflow-y-auto font-mono text-[11.5px] leading-relaxed">
        {entries === null ? (
          <div className="flex justify-center py-10">
            <Spinner className="text-muted-foreground" />
          </div>
        ) : entries.length === 0 ? (
          <p className="px-4 py-10 text-center font-sans text-sm text-muted-foreground">{t("raw.empty")}</p>
        ) : (
          <>
            {entries[0]?.direction !== "spawn" ? (
              <p className="border-b px-4 py-2 font-sans text-xs text-muted-foreground">{t("raw.dropped")}</p>
            ) : null}
            {shown.map((entry) => <RawLine key={entryKey(entry)} entry={entry} />)}
          </>
        )}
      </div>
    </>
  );
}
