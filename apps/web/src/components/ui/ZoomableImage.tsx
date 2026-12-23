import { type ReactNode, useEffect, useState } from "react";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { type ImageSource, type LoadedImage, loadImage } from "../chat/inlineImages";
import { Dialog, DialogPopup, DialogTitle, DialogTrigger } from "./overlay";
import { Spinner } from "./primitives";

/** `whole` names the picture itself where `src` is a smaller copy. It is read once the image opens. */
export function ZoomableImage({ src, alt, className, whole, fullSize, trigger, children }: {
  src: string;
  alt: string;
  className?: string;
  whole?: ImageSource;
  fullSize?: [number, number];
  /** The class of the trigger, when it holds `children` instead of the image alone. */
  trigger?: string;
  children?: ReactNode;
}) {
  const t = useT();
  return (
    <Dialog>
      <DialogTrigger aria-label={`${t("open.preview")} ${alt}`} title={children ? undefined : alt}
        className={cn("cursor-zoom-in focus-visible:outline-2 focus-visible:outline-ring", trigger ?? "inline-flex max-w-full rounded-lg")}>
        {children ?? <img src={src} alt={alt} loading="lazy" decoding="async" className={className} />}
      </DialogTrigger>
      <DialogPopup className="w-fit max-w-[calc(100vw-2rem)] p-3 pt-10">
        <DialogTitle className="sr-only">{alt}</DialogTitle>
        <Zoomed src={src} alt={alt} whole={whole} fullSize={fullSize} />
      </DialogPopup>
    </Dialog>
  );
}

function Zoomed({ src, alt, whole, fullSize }: { src: string; alt: string; whole?: ImageSource; fullSize?: [number, number] }) {
  const t = useT();
  const [actualSize, setActualSize] = useState(false);
  const [read, setRead] = useState<LoadedImage | null>();
  const source = fullSize ? whole : undefined;
  useEffect(() => source && loadImage(source, "whole", setRead), [source]);
  const fittedHeight = "max-h-[calc(100dvh-9rem)]";
  // Until the picture is here its copy fills the same frame, so that nothing jumps.
  const waiting = !!source && read === undefined;
  const [width, height] = waiting ? fullSize! : [];
  return (
    <>
      {waiting ? <Spinner aria-label={t("common.loading")} className="absolute top-3 left-3.5 size-4" /> : null}
      <div className={cn(fittedHeight, "overflow-auto overscroll-contain")}>
        <button type="button" aria-label="100%" aria-pressed={actualSize}
          onClick={() => setActualSize(!actualSize)}
          className={cn("block focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-[-2px]", actualSize ? "w-max cursor-zoom-out" : "max-w-full cursor-zoom-in")}>
          <img src={read?.src ?? src} alt={alt} width={width} height={height}
            className={actualSize ? "max-w-none" : cn(fittedHeight, "max-w-full object-contain")} />
        </button>
      </div>
    </>
  );
}
