import { ChevronRightIcon, FileIcon, FolderIcon, SearchIcon, XIcon } from "~/components/icons";
import { memo, useCallback, useEffect, useRef, useState } from "react";
import { client } from "~/api/client";
import type { FsEntry } from "~/api/types";
import { useT } from "~/i18n";
import { cn, isMac } from "~/lib/utils";
import { DRAWER_MAX, FILE_TREE_MIN, setFileTreeWidth, usePrefs } from "~/state/prefs";
import { actions } from "~/state/store";
import { errorMessage } from "~/state/toast";
import { PaneResizeHandle } from "../PaneResizeHandle";
import { Button } from "../ui/button";
import { Tip } from "../ui/overlay";
import { Spinner } from "../ui/primitives";
import { useHeaderChromeClass, useWindowDragProps } from "../WindowChrome";
import { PreviewPanel } from "./PreviewPanel";

const ROW = "flex h-8 w-full min-w-0 items-center gap-2 rounded-md px-2 text-start text-xs outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";
const FOLDER_PAGE = 200;
const FILE_PREVIEW_MIN = 240;

const Directory = memo(function DirectoryTree({ cwd, path, openFile, name, activePath }: {
  cwd: string; path: string; openFile: (path: string) => void; name?: string; activePath?: string;
}) {
  const t = useT();
  const containsActive = !!activePath?.startsWith(`${path}/`);
  const [expanded, setExpanded] = useState(!name || containsActive);
  const [entries, setEntries] = useState<FsEntry[] | null>(null);
  const [limit, setLimit] = useState(FOLDER_PAGE);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => { if (containsActive) setExpanded(true); }, [activePath, containsActive]);

  useEffect(() => {
    if (!expanded || entries !== null) return;
    let active = true;
    setError(null);
    client().request("workspace.listFiles", { cwd, path })
      .then((items) => { if (active) setEntries(items); })
      .catch((err: unknown) => { if (active) setError(errorMessage(err)); });
    return () => { active = false; };
  }, [cwd, path, expanded, entries, attempt]);

  return (
    <>
      {name ? (
        <button type="button" className={ROW} aria-expanded={expanded} onClick={() => setExpanded(!expanded)} title={path}>
          <ChevronRightIcon className={cn("size-3 shrink-0 text-muted-foreground", expanded && "rotate-90")} />
          <FolderIcon className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="truncate">{name}</span>
        </button>
      ) : null}
      {expanded ? (
        <div className={cn(name && "ms-3 border-s ps-1")}>
          {error ? (
            <div className="space-y-2 px-2 py-3">
              <p className="break-words text-xs text-destructive-foreground">{error}</p>
              <Button variant="outline" size="xs" onClick={() => setAttempt((value) => value + 1)}>{t("common.retry")}</Button>
            </div>
          ) : entries === null ? (
            <Spinner className="mx-auto my-4 size-4 text-muted-foreground" />
          ) : entries.length === 0 ? (
            <p className="px-2 py-2 text-xs text-muted-foreground">{t("files.empty")}</p>
          ) : entries.slice(0, limit).map((entry) => entry.isDir ? (
            <Directory key={entry.path} cwd={cwd} path={entry.path} name={entry.name} openFile={openFile}
              activePath={activePath?.startsWith(`${entry.path}/`) ? activePath : undefined} />
          ) : (
            <button key={entry.path} type="button" title={entry.path}
              aria-current={activePath === entry.path ? "true" : undefined}
              className={cn(ROW, "ps-6", activePath === entry.path && "bg-accent")} onClick={() => openFile(entry.path)}>
              <FileIcon className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="truncate">{entry.name}</span>
            </button>
          ))}
          {entries && entries.length > limit ? (
            <Button variant="ghost" size="xs" onClick={() => setLimit(limit + FOLDER_PAGE)}>{t("files.more")}</Button>
          ) : null}
        </div>
      ) : null}
    </>
  );
});

type SearchState = { query: string; paths: string[]; error?: string };

export function FilesPanel({ cwd, focus, file }: { cwd: string; focus: number; file?: { path: string; line?: number } }) {
  const t = useT();
  const drag = useWindowDragProps();
  const chrome = useHeaderChromeClass("drawer");
  const savedWidth = usePrefs((s) => s.fileTreeWidth);
  const treeWidth = savedWidth === null
    ? `clamp(${FILE_TREE_MIN}px, 29%, 11.5rem)`
    : `min(${savedWidth}px, max(${FILE_TREE_MIN}px, calc(100% - ${FILE_PREVIEW_MIN}px)))`;
  const input = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [result, setResult] = useState<SearchState | null>(null);
  const [active, setActive] = useState(0);
  const term = query.trim();
  const search = result?.query === term ? result : null;

  useEffect(() => {
    if (focus) {
      input.current?.focus();
      input.current?.select();
    }
  }, [focus]);

  useEffect(() => {
    if (!term) return;
    let current = true;
    const timer = window.setTimeout(() => {
      client().request("fs.find", { cwd, query: term, limit: 100, filesOnly: true })
        .then(({ paths }) => { if (current) setResult({ query: term, paths }); })
        .catch((err: unknown) => { if (current) setResult({ query: term, paths: [], error: errorMessage(err) }); });
    }, 180);
    return () => { current = false; window.clearTimeout(timer); };
  }, [cwd, term]);

  const openFile = useCallback((path: string) => {
    setQuery("");
    setActive(0);
    actions.openPreviewDrawer(cwd, path);
  }, [cwd]);
  return (
    <div className="flex min-h-0 flex-1">
      {file ? (
        <div className="@container flex min-w-0 flex-1 flex-col" data-file-preview>
          <PreviewPanel key={file.path} cwd={cwd} path={file.path} line={file.line} onBack={actions.closeWorkspaceFile} />
        </div>
      ) : null}
      <div
        data-workspace-files
        style={file ? { width: treeWidth } : undefined}
        className={cn("relative flex min-h-0 min-w-0 flex-col", file ? "shrink-0 border-s" : "flex-1")}
      >
        {file ? (
          <PaneResizeHandle
            side="right"
            className="start-0 z-10 w-1.5 hover:bg-ring/15 active:bg-ring/20 after:pointer-events-none after:absolute after:top-1/2 after:left-1/2 after:h-7 after:w-0.5 after:-translate-1/2 after:rounded-full after:bg-muted-foreground/40 hover:after:bg-ring"
            label={t("files.resizeTree")}
            resolveWidth={(width, containerWidth) =>
              Math.max(FILE_TREE_MIN, Math.min(DRAWER_MAX, containerWidth - FILE_PREVIEW_MIN, width))
            }
            onResize={setFileTreeWidth}
            onReset={() => setFileTreeWidth(null)}
          />
        ) : null}
        <div {...drag} className={cn("flex h-(--workspace-topbar-height) shrink-0 items-center gap-2 border-b ps-4 pe-2", chrome)}>
          <FolderIcon className="size-4 shrink-0 text-muted-foreground" />
          <span className="min-w-0 flex-1 truncate text-sm font-medium" title={cwd}>{t("files.title")}</span>
          {!file ? <Tip label={t("common.close")}>
            <Button size="icon-sm" variant="ghost" aria-label={t("common.close")} onClick={actions.closeDrawer}><XIcon /></Button>
          </Tip> : null}
        </div>
        <div className="flex shrink-0 items-center gap-2 border-b px-3 py-2">
          <SearchIcon className="size-4 shrink-0 text-muted-foreground" />
          <input
            ref={input}
            type="search"
            aria-label={t("files.find")}
            placeholder={t("files.find")}
            value={query}
            maxLength={256}
            className="min-w-0 flex-1 bg-transparent text-sm outline-none"
            onChange={(event) => { setQuery(event.target.value); setActive(0); }}
            onKeyDown={(event) => {
              const paths = search?.paths ?? [];
              if (event.nativeEvent.isComposing || !paths.length) return;
              if (event.key === "Enter" && paths[active]) {
                event.preventDefault();
                openFile(paths[active]);
              } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                event.preventDefault();
                const next = Math.max(0, Math.min(paths.length - 1, active + (event.key === "ArrowDown" ? 1 : -1)));
                setActive(next);
                document.getElementById(`file-result-${next}`)?.scrollIntoView({ block: "nearest" });
              }
            }}
          />
          {!file ? <kbd className="shrink-0 text-2xs text-muted-foreground">{isMac ? "⌘P" : "Ctrl+P"}</kbd> : null}
        </div>
        <div className="min-h-0 flex-1 overflow-auto p-2">
          <div hidden={!!term}><Directory cwd={cwd} path="" openFile={openFile} activePath={file?.path} /></div>
          {term ? search === null ? (
            <Spinner className="mx-auto my-4 size-4 text-muted-foreground" />
          ) : search.error ? (
            <p className="px-2 py-4 text-xs text-destructive-foreground">{search.error}</p>
          ) : search.paths.length === 0 ? (
            <p className="px-2 py-4 text-xs text-muted-foreground">{t("files.noMatches")}</p>
          ) : search.paths.map((path, index) => (
            <button key={path} id={`file-result-${index}`} type="button" aria-current={path === file?.path ? "true" : undefined}
              className={cn(ROW, (index === active || path === file?.path) && "bg-accent")} title={path} onClick={() => openFile(path)}>
              <FileIcon className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="truncate font-mono">{path}</span>
            </button>
          )) : null}
        </div>
      </div>
    </div>
  );
}
