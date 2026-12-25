import { useEffect, useState } from "react";

export { type FileRefToken, type MathToken, isClosedFence, isMathCodeLang, lexMarkdown, parseRefTag, stripRefTagsToMarkdown, tokensContainMath, walkTokens } from "./markdownLexer";

export type MathRenderFn = (tex: string, displayMode: boolean) => string | null;

let loaded: MathRenderFn | null = null;
let loading: Promise<MathRenderFn | null> | null = null;

function ensureMath(): Promise<MathRenderFn | null> {
  if (loaded) return Promise.resolve(loaded);
  loading ??= import("./mathRenderer")
    .then((mod) => {
      loaded = mod.renderMath;
      return loaded;
    })
    .catch(() => {
      loading = null;
      return null;
    });
  return loading;
}

export function useMathRenderer(enabled: boolean): MathRenderFn | null {
  const [fn, setFn] = useState<MathRenderFn | null>(() => loaded);
  useEffect(() => {
    if (!enabled || fn) return;
    let active = true;
    void ensureMath().then((ready) => {
      if (active && ready) setFn(() => ready);
    });
    return () => {
      active = false;
    };
  }, [enabled, fn]);
  return fn;
}
