import { ChevronRightIcon, FileDiffIcon, FileIcon, PanelRightCloseIcon, PanelRightOpenIcon, XIcon } from "~/components/icons";
import { useMemo, useRef, useState } from "react";
import type { Item, ToolContent } from "~/api/types";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { pastSegment, usePast } from "~/state/pastHistory";
import { actions, useStore } from "~/state/store";
import { basename, normalizePathKey } from "~/lib/format";
import { ThreadCwdContext } from "../chat/threadContext";
import { DiffBlock, diffStats } from "../chat/ToolDetails";
import { OpenFileButton } from "../OpenFileButton";
import { Button } from "../ui/button";
import { Tip } from "../ui/overlay";
import { ChangedFilesTree, Counts } from "./ChangedFilesTree";

type DiffContent = Extract<ToolContent, { type: "diff" }>;

export interface EditedFile {
  path: string;
  additions: number;
  deletions: number;
  blocks: DiffContent[];
}

const EDIT_KINDS = new Set(["edit", "delete", "move"]);

type BlockStats = { block: DiffContent; additions: number; deletions: number };
/** Items keep their identity until they change, so diff stats are computed once per item. */
const statsCache = new WeakMap<Item, BlockStats[]>();

function blockStats(item: Extract<Item, { type: "tool_call" }>) {
  let cached = statsCache.get(item);
  if (!cached) {
    cached = item.content.flatMap((block) => (block.type === "diff" ? [{ block, ...diffStats([block]) }] : []));
    statsCache.set(item, cached);
  }
  return cached;
}

/** Files this thread's own tool calls changed, for folders that are not Git repositories. */
export function editedFiles(items: Item[]): EditedFile[] {
  const files = new Map<string, EditedFile>();
  for (const item of items) {
    if (item.type !== "tool_call" || !EDIT_KINDS.has(item.kind) || item.status === "failed") continue;
    for (const { block, additions, deletions } of blockStats(item)) {
      const entry = files.get(block.path) ?? { path: block.path, additions: 0, deletions: 0, blocks: [] };
      entry.additions += additions;
      entry.deletions += deletions;
      entry.blocks.push(block);
      files.set(block.path, entry);
    }
  }
  return [...files.values()];
}

export function useEditedFiles(threadId: string | undefined, turnId?: string) {
  const open = useStore((s) => threadId ? s.open[threadId]?.items : undefined);
  const past = usePast((s) => threadId && turnId ? pastSegment(s[threadId], turnId)?.items : undefined);
  const items = past ?? open;
  return useMemo(() => editedFiles(turnId ? (items ?? []).filter((item) => item.turnId === turnId) : items ?? []), [items, turnId]);
}

export function editedFilesByTurn(items: Item[]) {
  const byTurn = new Map<string, Item[]>();
  for (const item of items) {
    if (item.type !== "tool_call" || !item.turnId || !EDIT_KINDS.has(item.kind)) continue;
    const turn = byTurn.get(item.turnId);
    if (turn) turn.push(item);
    else byTurn.set(item.turnId, [item]);
  }
  return new Map([...byTurn].map(([id, entries]) => [id, editedFiles(entries)]));
}

export function TurnChangesCard({ files, turnId, onUndo }: { files: EditedFile[]; turnId: string; onUndo?: () => void }) {
  const t = useT();
  const additions = files.reduce((count, file) => count + file.additions, 0);
  const deletions = files.reduce((count, file) => count + file.deletions, 0);
  return (
    <div className="mt-3 overflow-hidden rounded-[10px] border bg-(--card-surface) text-xs">
      <details className="group/turn-changes" open>
        <summary className="flex min-h-9 cursor-pointer list-none flex-wrap items-center gap-x-1.5 gap-y-1 ps-3 pe-1.5 py-1 [&::-webkit-details-marker]:hidden">
          <FileDiffIcon className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="font-medium text-[13px]">{t("changes.pill", { n: files.length })}</span>
          <ChevronRightIcon className="me-1.5 size-3 shrink-0 text-muted-foreground group-open/turn-changes:rotate-90" />
          <Counts additions={additions} deletions={deletions} />
          <span className="flex-1" />
          {onUndo ? <Button size="xs" variant="ghost-muted" onClick={(event) => { event.preventDefault(); onUndo(); }}>{t("changes.undo")}</Button> : null}
          <Button size="xs" variant="ghost-muted" onClick={(event) => { event.preventDefault(); actions.openChangesDrawer(turnId); }}>{t("changes.view")}</Button>
        </summary>
        <ul className="max-h-48 overflow-auto px-1.5 pb-1.5">
          {files.map((file) => (
            <li key={file.path}>
              <button type="button" title={file.path} onClick={() => actions.openChangesDrawer(turnId, file.path)}
                className="flex min-h-7.5 w-full min-w-0 items-center gap-1.5 rounded-md px-1.5 text-start hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring">
                <FileIcon className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="shrink-0 truncate text-[13px] max-sm:shrink">{basename(file.path)}</span>
                <span className="min-w-0 flex-1 truncate text-muted-foreground max-sm:hidden">{splitPath(file.path).dir.replace(/[\\/]$/, "")}</span>
                <span className="flex-1 sm:hidden" />
                <Counts additions={file.additions} deletions={file.deletions} />
              </button>
            </li>
          ))}
        </ul>
      </details>
    </div>
  );
}

function splitPath(path: string) {
  const index = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return index < 0 ? { dir: "", name: path } : { dir: path.slice(0, index + 1), name: path.slice(index + 1) };
}

function FileRow({
  path,
  additions,
  deletions,
  open,
  onToggle,
  openCwd,
}: {
  path: string;
  additions: number | null;
  deletions: number | null;
  open: boolean;
  onToggle: () => void;
  openCwd: string | null;
}) {
  const { dir, name } = splitPath(path);
  return (
    <div
      role="button"
      tabIndex={0}
      aria-expanded={open}
      onClick={onToggle}
      onKeyDown={(event) => {
        if (event.target === event.currentTarget && (event.key === "Enter" || event.key === " ")) {
          event.preventDefault();
          onToggle();
        }
      }}
      title={path}
      className="group/file flex h-8 cursor-pointer select-none items-center gap-2 rounded-md px-2 text-sm outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
    >
      <ChevronRightIcon className={cn("size-3.5 shrink-0 text-muted-foreground transition-transform", open && "rotate-90")} />
      <span className="flex min-w-0 flex-1 items-baseline font-mono text-xs">
        <span className="truncate text-muted-foreground">{dir}</span>
        <span className="shrink-0 text-foreground">{name}</span>
      </span>
      <Counts additions={additions} deletions={deletions} />
      <OpenFileButton cwd={openCwd} path={path} className="opacity-0 group-hover/file:opacity-100 focus-visible:opacity-100 pointer-coarse:opacity-100" />
    </div>
  );
}

function Expanded({ children }: { children: React.ReactNode }) {
  return <div className="mx-2 mt-0.5 mb-2 overflow-hidden rounded-lg border bg-muted/60 dark:bg-white/[0.02]">{children}</div>;
}

/** Read-only view of what changed in the thread's folder: Git's working tree, or this thread's own
 * edits when the folder is not a repository. */
export function ChangesPanel({ threadId, turnId, path }: { threadId: string; turnId?: string; path?: string }) {
  const t = useT();
  const cwd = useStore((s) => (s.threads[threadId] ?? s.open[threadId]?.summary)?.cwd ?? null);
  const git = useStore((s) => cwd ? s.gitStatus[cwd] : undefined);
  const gitPaths = useMemo(() => new Map((git?.files ?? []).map((file) =>
    [normalizePathKey(`${git?.root}/${file.path}`), file.path])), [git]);
  const edited = useEditedFiles(threadId, turnId);
  const [open, setOpen] = useState<Record<string, boolean>>(() => path ? { [`e:${path}`]: true } : {});
  const [selected, setSelected] = useState(path);
  const [treeVisible, setTreeVisible] = useState(true);
  const rows = useRef(new Map<string, HTMLDivElement>());
  const treeControl = t(treeVisible ? "changes.hideTree" : "changes.showTree");
  const showTree = edited.length > 0;

  function revealFile(filePath: string) {
    setSelected(filePath);
    const key = `e:${filePath}`;
    setOpen((current) => current[key] ? current : { ...current, [key]: true });
    requestAnimationFrame(() => rows.current.get(filePath)?.scrollIntoView({ block: "start" }));
  }

  return (
    <>
      <div className="flex h-(--workspace-topbar-height) shrink-0 items-center gap-2 border-b ps-4 pe-2">
        <FileDiffIcon className="size-4 shrink-0 text-muted-foreground" />
        <span className="text-sm font-medium">{t(turnId ? "changes.turn" : "changes.title")}</span>
        <span className="flex-1" />
        {showTree ? (
          <Button size="icon-sm" variant="ghost" aria-label={treeControl} title={treeControl} aria-expanded={treeVisible} onClick={() => setTreeVisible(!treeVisible)}>
            {treeVisible ? <PanelRightCloseIcon /> : <PanelRightOpenIcon />}
          </Button>
        ) : null}
        <Tip label={t("common.close")}>
          <Button size="icon-sm" variant="ghost" aria-label={t("common.close")} onClick={actions.closeDrawer}>
            <XIcon />
          </Button>
        </Tip>
      </div>
      <ThreadCwdContext value={cwd}>
        <div className="flex min-h-0 flex-1">
          <div className="min-h-0 min-w-0 flex-1 overflow-y-auto p-2">
            {edited.length === 0 ? (
              <p className="px-2 py-6 text-center text-sm text-muted-foreground">{t(cwd ? "changes.notRepoEmpty" : "changes.noFolder")}</p>
            ) : (
              <>
                <div className="mb-1 px-2 pt-1 pb-1.5 text-xs text-muted-foreground">
                  {turnId ? t("changes.pill", { n: edited.length }) : t("changes.notRepo")}
                </div>
                {edited.map((file) => {
                  const absolute = !cwd || /^(?:[a-z]:[\\/]|[\\/])/i.test(file.path) ? file.path : `${cwd}/${file.path.replace(/^\.[\\/]/, "")}`;
                  const gitPath = gitPaths.get(normalizePathKey(absolute));
                  const key = `e:${file.path}`;
                  return (
                    <div key={file.path} ref={(element) => {
                      if (element) rows.current.set(file.path, element);
                      else rows.current.delete(file.path);
                    }}>
                      <FileRow
                        path={file.path}
                        additions={file.additions}
                        deletions={file.deletions}
                        open={!!open[key]}
                        onToggle={() => {
                          setSelected(file.path);
                          setOpen((current) => ({ ...current, [key]: !current[key] }));
                        }}
                        openCwd={cwd}
                      />
                      {open[key] ? (
                        <Expanded>
                          {gitPath ? (
                            <div className="flex justify-end border-b px-2 py-1">
                              <Button size="xs" variant="ghost-muted" onClick={() => actions.openChangesDrawer(undefined, gitPath)}>
                                {t("changes.gitContext")}
                              </Button>
                            </div>
                          ) : null}
                          {file.blocks.map((block, index) => (
                            <div key={index} className={cn(index > 0 && "border-t")}>
                              <DiffBlock block={block} bare />
                            </div>
                          ))}
                        </Expanded>
                      ) : null}
                    </div>
                  );
                })}
              </>
            )}
          </div>
          {showTree ? (
            <aside data-edited-tree className={cn("w-[clamp(8rem,28%,19rem)] shrink-0 flex-col border-s", treeVisible ? "flex" : "hidden")}>
              <div className="shrink-0 border-b px-3 py-2 text-xs font-medium">{t("changes.pill", { n: edited.length })}</div>
              <div className="min-h-0 flex-1 overflow-auto p-2">
                <ChangedFilesTree files={edited} cwd={cwd} selected={selected} onSelect={revealFile} />
              </div>
            </aside>
          ) : null}
        </div>
      </ThreadCwdContext>
    </>
  );
}
