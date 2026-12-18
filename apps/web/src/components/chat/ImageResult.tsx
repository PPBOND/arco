import { useEffect, useRef, useState } from "react";
import type { ItemOf } from "~/api/types";
import { useT } from "~/i18n";
import { ZoomableImage } from "../ui/ZoomableImage";
import { loadInlineImage } from "./inlineImages";
import { useThreadCwd } from "./threadContext";

export function isImageResult(item: ItemOf<"tool_call">) {
  return item.name === "imageGeneration" || item.name === "imageView" ||
    (item.kind === "read" && item.title === "View image" && item.locations.length > 0);
}

function SavedImage({ path, cwd }: { path: string; cwd: string }) {
  const t = useT();
  const element = useRef<HTMLDivElement>(null);
  const [src, setSrc] = useState<string | null>();
  const [revision, retry] = useState(0);
  const name = path.split(/[\\/]/).pop() || t("item.image");
  useEffect(() => {
    const node = element.current;
    if (!node) return;
    let cancel: (() => void) | undefined;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry?.isIntersecting) return;
      observer.disconnect();
      cancel = loadInlineImage(cwd, path, setSrc, true);
    }, { rootMargin: "160px" });
    observer.observe(node);
    return () => { observer.disconnect(); cancel?.(); };
  }, [cwd, path, revision]);
  return (
    <div ref={element} className="my-2 min-h-16">
      {src ? <ZoomableImage src={src} alt={name} className="max-h-80 max-w-full rounded-lg border object-contain" />
        : src === null ? <button className="text-xs text-muted-foreground hover:underline"
          onClick={() => { setSrc(undefined); retry((n) => n + 1); }}>{t("native.imageUnavailable")} · {t("common.retry")}</button>
        : <span className="text-xs text-muted-foreground">{t("common.loading")}</span>}
      <div className="truncate text-xs text-muted-foreground">{name}</div>
    </div>
  );
}

export function ImageResult({ item }: { item: ItemOf<"tool_call"> }) {
  const t = useT();
  const cwd = useThreadCwd() ?? "";
  const path = item.locations[0]?.path;
  const inline = item.content.find((part) => part.type === "image");
  if (item.status === "pending" || item.status === "in_progress") return <span>{t("common.loading")}</span>;
  if (item.status === "completed") {
    if (inline?.data && /^image\/(png|jpeg|webp|gif)$/i.test(inline.mimeType)) {
      return <ZoomableImage alt={t("item.image")} src={"data:" + inline.mimeType + ";base64," + inline.data}
        className="my-2 max-h-80 max-w-full rounded-lg border object-contain" />;
    }
    if (path && path.length <= 4096 && /\.(png|jpe?g|webp|gif)$/i.test(path)
      && !/^(?:\\|\/\/)|[?#\x00-\x1f]/.test(path) && !path.split(/[\\/]/).includes("..")
      && !path.replace(/^[a-z]:[\\/]/i, "").includes(":")) {
      return <SavedImage key={JSON.stringify([cwd, path])} cwd={cwd} path={path} />;
    }
  }
  return <span className="text-sm text-muted-foreground">{t("native.imageUnavailable")}</span>;
}
