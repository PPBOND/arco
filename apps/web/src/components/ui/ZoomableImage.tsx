import { useState } from "react";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { Dialog, DialogPopup, DialogTitle, DialogTrigger } from "./overlay";

export function ZoomableImage({ src, alt, className }: { src: string; alt: string; className?: string }) {
  const t = useT();
  const [actualSize, setActualSize] = useState(false);
  const fittedHeight = "max-h-[calc(100dvh-9rem)]";
  return (
    <Dialog onOpenChange={(open) => { if (!open) setActualSize(false); }}>
      <DialogTrigger aria-label={`${t("open.preview")} ${alt}`} className="inline-flex max-w-full cursor-zoom-in rounded-lg focus-visible:outline-2 focus-visible:outline-ring">
        <img src={src} alt={alt} loading="lazy" decoding="async" className={className} />
      </DialogTrigger>
      <DialogPopup className="w-fit max-w-[calc(100vw-2rem)] p-3 pt-10">
        <DialogTitle className="sr-only">{alt}</DialogTitle>
        <div className={cn(fittedHeight, "overflow-auto overscroll-contain")}>
          <button type="button" aria-label="100%" aria-pressed={actualSize}
            onClick={() => setActualSize(!actualSize)}
            className={cn("block focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-[-2px]", actualSize ? "w-max cursor-zoom-out" : "max-w-full cursor-zoom-in")}>
            <img src={src} alt={alt} className={actualSize ? "max-w-none" : cn(fittedHeight, "max-w-full object-contain")} />
          </button>
        </div>
      </DialogPopup>
    </Dialog>
  );
}
