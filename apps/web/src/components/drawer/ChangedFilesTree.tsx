import { ChevronRightIcon, FileDiffIcon, FolderIcon } from "~/components/icons";
import { useEffect, useMemo, useState } from "react";
import { relativeToCwd } from "~/lib/format";
import { cn } from "~/lib/utils";

type Entry = {
  path: string;
  additions: number | null;
  deletions: number | null;
  status?: string;
};
type Node = { folders: Map<string, Node>; files: { file: Entry; name: string }[] };
const branch = (): Node => ({ folders: new Map(), files: [] });

function displayPath(path: string, cwd?: string | null) {
  if (cwd === undefined) return path;
  return relativeToCwd(path, cwd).replaceAll("\\", "/").replace(/^(?:\.\/|\/+)/, "");
}

function changeTree(files: readonly Entry[] | undefined, cwd?: string | null) {
  const root = branch();
  for (const file of files ?? []) {
    const parts = displayPath(file.path, cwd).split("/");
    const name = parts.pop() || file.path;
    let current = root;
    for (const folderName of parts) {
      let folder = current.folders.get(folderName);
      if (!folder) {
        folder = branch();
        current.folders.set(folderName, folder);
      }
      current = folder;
    }
    current.files.push({ file, name });
  }
  return root;
}

const STATUS: Record<string, [string, string]> = {
  modified: ["M", "text-warning-foreground"], replaced: ["M", "text-warning-foreground"],
  added: ["A", "text-success-foreground"], untracked: ["U", "text-success-foreground"],
  deleted: ["D", "text-destructive-foreground"], renamed: ["R", "text-info-foreground"],
};

type Selection = { selected?: string; selectedDisplay: string; onSelect: (path: string) => void };

/** Folders holding only one folder show as one row, `apps/web/src`, so deep paths keep room for file names. */
function compact(name: string, node: Node): [string, Node] {
  while (node.files.length === 0 && node.folders.size === 1) {
    const [child, next] = node.folders.entries().next().value!;
    name = `${name}/${child}`;
    node = next;
  }
  return [name, node];
}

function Folder({ name, prefix, node, ...selection }: Selection & { name: string; prefix: string; node: Node }) {
  const active = selection.selectedDisplay.startsWith(prefix);
  const [open, setOpen] = useState(active);
  useEffect(() => { if (active) setOpen(true); }, [active]);
  return (
    <div>
      <button type="button" aria-expanded={open} title={prefix} onClick={() => setOpen(!open)}
        className="flex h-7 w-full items-center gap-1.5 rounded-md px-1.5 text-start text-xs hover:bg-accent">
        <ChevronRightIcon className={cn("size-3 shrink-0 text-muted-foreground", open && "rotate-90")} />
        <FolderIcon className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="truncate" dir="rtl"><bdi>{name}</bdi></span>
      </button>
      {open ? <div className="ms-3 border-s ps-0.5"><Tree node={node} prefix={prefix} {...selection} /></div> : null}
    </div>
  );
}

function Tree({ node, prefix, ...selection }: Selection & { node: Node; prefix: string }) {
  return (
    <>
      {[...node.folders].map(([key, folder]) => {
        const [name, child] = compact(key, folder);
        return <Folder key={key} name={name} node={child} prefix={`${prefix}${name}/`} {...selection} />;
      })}
      {node.files.map(({ file, name }) => {
        const active = selection.selected === file.path;
        const style = file.status ? STATUS[file.status] ?? ["?", "text-muted-foreground"] : null;
        return (
          <button type="button" key={file.path} title={file.path} aria-current={active || undefined}
            onClick={() => selection.onSelect(file.path)}
            className={cn("flex h-7 w-full min-w-0 items-center gap-1.5 rounded-md px-1.5 text-start text-xs hover:bg-accent", active && "bg-accent")}>
            {style ? <span className={cn("w-3 shrink-0 font-mono font-semibold", style[1])} aria-hidden>{style[0]}</span>
              : <FileDiffIcon className="size-3.5 shrink-0 text-muted-foreground" />}
            <span className="min-w-0 flex-1 truncate font-mono">{name}</span>
            <Counts additions={file.additions} deletions={file.deletions} />
          </button>
        );
      })}
    </>
  );
}

export function ChangedFilesTree({ files, cwd, selected, onSelect }: {
  files?: readonly Entry[];
  cwd?: string | null;
  selected?: string;
  onSelect: (path: string) => void;
}) {
  const tree = useMemo(() => changeTree(files, cwd), [files, cwd]);
  return <Tree node={tree} prefix="" selected={selected} selectedDisplay={selected ? displayPath(selected, cwd) : ""} onSelect={onSelect} />;
}

export function Counts({ additions, deletions }: { additions: number | null; deletions: number | null }) {
  if (!additions && !deletions) return null;
  return (
    <span className="shrink-0 font-mono text-xs tabular-nums">
      {additions ? <span className="text-diff-addition-foreground">+{additions}</span> : null}
      {additions && deletions ? " " : null}
      {deletions ? <span className="text-diff-deletion-foreground">−{deletions}</span> : null}
    </span>
  );
}
