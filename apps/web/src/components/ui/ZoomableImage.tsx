import { Dialog as DialogPrimitive } from "@base-ui/react/dialog";
import { createContext, type ReactNode, useContext, useEffect, useRef, useState } from "react";
import { ChevronLeftIcon, ChevronRightIcon, XIcon } from "~/components/icons";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { type ImageSource, type LoadedImage, copyOf, loadImage, pictureKey } from "../chat/inlineImages";
import { Spinner } from "./primitives";

/** A picture that the viewer can show: at hand, or read when it is its turn. */
export interface Slide {
  key: string;
  alt: string;
  image?: LoadedImage;
  source?: ImageSource;
}

/** Lists the pictures of the conversation around it, for the arrows of the viewer. */
export const PicturesContext = createContext<(() => Slide[]) | null>(null);

/** `whole` names the picture itself where `src` is a smaller copy. It is read once the image opens.
 * `slide` is its key among the conversation's pictures, if an item carries it. */
export function ZoomableImage({ src, alt, className, whole, fullSize, slide, trigger, children }: {
  src: string;
  alt: string;
  className?: string;
  whole?: ImageSource;
  fullSize?: [number, number];
  slide?: string;
  /** The class of the trigger, when it holds `children` instead of the image alone. */
  trigger?: string;
  children?: ReactNode;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const first: Slide = {
    key: slide ?? (whole ? pictureKey(whole) : src),
    alt,
    image: { src, fullSize },
    source: fullSize ? whole : undefined,
  };
  return (
    <DialogPrimitive.Root open={open} onOpenChange={setOpen}>
      <DialogPrimitive.Trigger aria-label={`${t("open.preview")} ${alt}`} title={children ? undefined : alt}
        className={cn("cursor-zoom-in focus-visible:outline-2 focus-visible:outline-ring", trigger ?? "inline-flex max-w-full rounded-lg")}>
        {children ?? <img src={src} alt={alt} loading="lazy" decoding="async" className={className} />}
      </DialogPrimitive.Trigger>
      <DialogPrimitive.Portal>
        <DialogPrimitive.Backdrop className="fixed inset-0 z-50 bg-[#0b0c12]/80 transition-opacity duration-150 data-ending-style:opacity-0 data-starting-style:opacity-0" />
        <Viewer first={first} onClose={() => setOpen(false)} />
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  );
}

const control = "inline-flex h-8 min-w-8 cursor-pointer items-center justify-center rounded-[9px] px-1.5 text-[13px] tabular-nums outline-none hover:bg-white/12 focus-visible:ring-2 focus-visible:ring-white/60 disabled:pointer-events-none disabled:opacity-35";
const line = <span aria-hidden className="mx-1.5 h-4.5 w-px bg-white/16" />;
const SWIPE = 48;

/** One picture on the darkened page, with its controls below it. */
function Viewer({ first, onClose }: { first: Slide; onClose: () => void }) {
  const t = useT();
  const list = useContext(PicturesContext);
  // The pictures there are when it opens. A reply that goes on does not move them under the reader.
  const [slides] = useState(() => {
    const all = list?.() ?? [];
    return all.some((slide) => slide.key === first.key) ? all.map((slide) => slide.key === first.key ? first : slide) : [first];
  });
  const [at, setAt] = useState(() => slides.findIndex((slide) => slide.key === first.key));
  const [actual, setActual] = useState(false);
  const [read, setRead] = useState<{ key: string; image: LoadedImage | null }>();
  const touch = useRef<{ x: number; y: number } | null>(null);
  const popup = useRef<HTMLDivElement>(null);
  const slide = slides[at]!;
  useEffect(() => slide.source && loadImage(slide.source, "whole", (image) => setRead({ key: slide.key, image })), [slide]);

  const answer = read?.key === slide.key ? read.image : undefined;
  // Until the picture is here its copy fills the same frame, so that nothing jumps.
  const waiting = !!slide.source && answer === undefined;
  const image = answer ?? slide.image ?? (slide.source && copyOf(slide.source));
  const [width, height] = waiting ? (image?.fullSize ?? []) : [];
  const go = (to: number) => {
    if (to < 0 || to >= slides.length || to === at) return;
    setAt(to);
    setActual(false);
  };
  // The focus can leave with a control that the next picture has no use for.
  useEffect(() => {
    if (!popup.current?.contains(document.activeElement)) popup.current?.focus();
  }, [at]);
  const outside = (event: React.MouseEvent) => event.target === event.currentTarget && onClose();

  return (
    <DialogPrimitive.Popup
      ref={popup}
      className="fixed inset-0 z-50 flex flex-col items-center justify-center gap-3 p-4 pt-[calc(1rem+env(safe-area-inset-top))] pb-[calc(1rem+env(safe-area-inset-bottom))] outline-none transition-opacity duration-150 data-ending-style:opacity-0 data-starting-style:opacity-0"
      onClick={outside}
      onKeyDown={(event) => {
        // Zoomed in the keys scroll instead.
        if (actual) return;
        const to = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: slides.length - 1 }[event.key];
        if (to === undefined) return;
        event.preventDefault();
        go(to);
      }}
      onTouchStart={(event) => {
        const { clientX: x, clientY: y } = event.touches[0]!;
        touch.current = actual || event.touches.length > 1 ? null : { x, y };
      }}
      onTouchEnd={(event) => {
        const from = touch.current;
        touch.current = null;
        if (!from) return;
        const { clientX, clientY } = event.changedTouches[0]!;
        const [dx, dy] = [clientX - from.x, clientY - from.y];
        if (Math.abs(dx) > SWIPE && Math.abs(dx) > 2 * Math.abs(dy)) go(at + (dx < 0 ? 1 : -1));
      }}
    >
      <DialogPrimitive.Title className="sr-only">{slide.alt}</DialogPrimitive.Title>
      <div className="flex min-h-0 max-w-full overflow-auto overscroll-contain rounded-lg">
        {image ? (
          <button type="button" aria-label="100%" aria-pressed={actual} onClick={() => setActual(!actual)}
            className={cn("block outline-none focus-visible:ring-2 focus-visible:ring-white/60 focus-visible:ring-inset", actual ? "m-auto w-max cursor-zoom-out" : "max-w-full cursor-zoom-in")}>
            <img src={image.src} alt={slide.alt} width={width} height={height}
              className={cn("rounded-lg", actual ? "max-w-none" : "max-h-[calc(var(--arco-viewport-height,100dvh)-6.5rem)] max-w-full object-contain")} />
          </button>
        ) : (
          <div className="grid h-40 w-64 place-items-center text-sm text-[#c3c6d4]">
            {waiting ? <Spinner aria-label={t("common.loading")} className="size-5" /> : t("native.imageUnavailable")}
          </div>
        )}
      </div>
      <div className="flex h-11 max-w-full shrink-0 items-center rounded-[15px] border border-white/10 bg-[#1b1c24]/96 px-1.5 text-[#f4f5fa]">
        {slides.length > 1 ? (
          <>
            <button type="button" className={control} aria-label={t("native.previousImage")} disabled={at === 0} onClick={() => go(at - 1)}>
              <ChevronLeftIcon className="size-4.5" />
            </button>
            <span aria-live="polite" className="min-w-14 text-center text-[13px] tabular-nums">{at + 1}/{slides.length}</span>
            <button type="button" className={control} aria-label={t("native.nextImage")} disabled={at === slides.length - 1} onClick={() => go(at + 1)}>
              <ChevronRightIcon className="size-4.5" />
            </button>
            {line}
          </>
        ) : null}
        <button type="button" className={cn(control, "px-2.5")} disabled={!image} onClick={() => setActual(!actual)}>
          {actual ? t("native.fitImage") : "100%"}
        </button>
        {waiting && image ? <Spinner aria-label={t("common.loading")} className="mx-2 size-4" /> : null}
        {line}
        <DialogPrimitive.Close aria-label={t("common.close")} className={control}>
          <XIcon className="size-4.5" />
        </DialogPrimitive.Close>
      </div>
    </DialogPrimitive.Popup>
  );
}
