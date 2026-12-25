import { type ReactNode, useMemo, useState } from "react";
import type { Item, ItemOf } from "~/api/types";
import { ImageIcon } from "~/components/icons";
import { type Translate, useT } from "~/i18n";
import { formatDuration } from "~/lib/format";
import { useNow } from "../hooks";
import { ZoomableImage } from "../ui/ZoomableImage";
import { type ImageSource, type LoadedImage, carriedKey, useImage } from "./inlineImages";
import { linkPath } from "./Markdown";
import { useThreadCwd } from "./threadContext";
import { WorkLogRow } from "./WorkLog";

type ToolCall = ItemOf<"tool_call">;

/** How many pictures a group shows beside its summary. */
const SHOWN = 3;
const TILE = "flex h-[26px] w-[38px] shrink-0 overflow-hidden rounded-[5px] border bg-muted";

export function isImageStep(item: ToolCall) {
  return item.name === "imageGeneration" || item.name === "imageView" ||
    (item.kind === "read" && item.title === "View image" && item.locations.length > 0);
}

const isGenerated = (item: ToolCall) => item.name === "imageGeneration";

/** Where the picture of a step is: in the call itself, or a file that it names. */
export function pictureOf(item: ToolCall, cwd: string): { inline?: LoadedImage; source?: ImageSource } | null {
  if (item.status !== "completed") return null;
  const inline = item.content.find((part) => part.type === "image");
  if (inline?.data && /^image\/(png|jpeg|webp|gif)$/i.test(inline.mimeType))
    return { inline: { src: `data:${inline.mimeType};base64,${inline.data}` } };
  const named = item.locations[0]?.path ?? "";
  const path = /^file:/i.test(named) ? linkPath(named, false)?.path.replaceAll("\\", "/") ?? "" : named;
  const usable = path && path.length <= 4096 && /\.(png|jpe?g|webp|gif)$/i.test(path)
    && !/^(?:\\|\/\/)|[?#\x00-\x1f]/.test(path) && !path.split(/[\\/]/).includes("..")
    && !path.replace(/^[a-z]:[\\/]/i, "").includes(":");
  return usable ? { source: { cwd, path, tool: true } } : null;
}

/** The file's own name. A generated file is named after its ID, which says nothing. */
export function pictureName(item: ToolCall, t: Translate) {
  const path = item.locations[0]?.path;
  return (!isGenerated(item) && path?.split(/[\\/]/).pop()) || t("item.image");
}

function usePicture(item: ToolCall) {
  const cwd = useThreadCwd() ?? "";
  const picture = useMemo(() => pictureOf(item, cwd), [item, cwd]);
  const read = useImage<HTMLSpanElement>(picture?.source ?? null, "thumbnail");
  return {
    ...read,
    source: picture?.source,
    image: picture ? picture.inline ?? read.image : null,
  };
}

const Tile = ({ image }: { image: LoadedImage | undefined }) => (
  <span className={TILE}>
    {image ? <img src={image.src} alt="" decoding="async" className="size-full object-cover" /> : null}
  </span>
);

/** Generating an image can take minutes, so its row counts the time. */
function GeneratingLabel({ startedAt }: { startedAt: number | null }) {
  const t = useT();
  const elapsed = useNow(1000) - (startedAt ?? Infinity);
  const label = t("item.generatingImage");
  return <span className="tabular-nums">{elapsed >= 1000 ? `${label} · ${formatDuration(elapsed)}` : label}</span>;
}

/** A step that made or looked at a picture: one row like every other step, which opens it. */
export function ImageStep({ item, running, trailing }: { item: ToolCall; running: boolean; trailing: ReactNode }) {
  const t = useT();
  const name = pictureName(item, t);
  const { anchor, image, source, retry } = usePicture(item);
  const generated = isGenerated(item);
  const label = running && generated ? <GeneratingLabel startedAt={item.ts} />
    : generated ? t("item.generatedImage") : `${t("item.viewedImage")} ${name}`;
  const row = (end: ReactNode) => (
    <WorkLogRow
      icon={<ImageIcon className={running ? "text-info-foreground" : undefined} />}
      label={<span title={item.locations[0]?.path}>{label}</span>}
      trailing={<>{end}{trailing}</>}
    />
  );
  if (item.status !== "completed") return row(null);
  if (image) {
    return (
      <ZoomableImage src={image.src} fullSize={image.fullSize} whole={source} alt={name} slide={source ? undefined : carriedKey(item.id, 0)}
        trigger="block w-full rounded-md hover:bg-foreground/[0.035]">
        {row(<Tile image={image} />)}
      </ZoomableImage>
    );
  }
  return row(
    <span ref={anchor} className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
      {image === undefined ? <Tile image={undefined} /> : t("native.imageUnavailable")}
      {image === null && source ? (
        <button type="button" onClick={retry} className="cursor-pointer hover:text-foreground hover:underline">{t("common.retry")}</button>
      ) : null}
    </span>,
  );
}

function GroupImage({ item, onMissing }: { item: ToolCall; onMissing: (id: string) => void }) {
  const name = pictureName(item, useT());
  const { anchor, image, source } = usePicture(item);
  if (image === null) {
    // Leaves its place to an earlier picture, after this render.
    queueMicrotask(() => onMissing(item.id));
    return null;
  }
  if (!image) return <span ref={anchor}><Tile image={undefined} /></span>;
  return (
    <ZoomableImage src={image.src} fullSize={image.fullSize} whole={source} alt={name} slide={source ? undefined : carriedKey(item.id, 0)} trigger="shrink-0 rounded-[5px]">
      <Tile image={image} />
    </ZoomableImage>
  );
}

const NONE: ReadonlySet<string> = new Set();

/** The last pictures that the steps of a folded group made or looked at. */
export function GroupImages({ items }: { items: Item[] }) {
  const [missing, setMissing] = useState(NONE);
  const pictures = useMemo(() => items.filter((item): item is ToolCall =>
    item.type === "tool_call" && item.status === "completed" && isImageStep(item)), [items])
    .filter((item) => !missing.has(item.id));
  const shown = pictures.slice(-SHOWN);
  const more = pictures.length - shown.length;
  if (!shown.length) return null;
  const onMissing = (id: string) => setMissing((known) => known.has(id) ? known : new Set(known).add(id));
  return (
    <div className="flex shrink-0 items-center gap-1">
      {shown.map((item) => <GroupImage key={item.id} item={item} onMissing={onMissing} />)}
      {more > 0 ? <span className="ms-0.5 text-xs tabular-nums text-muted-foreground">+{more}</span> : null}
    </div>
  );
}
