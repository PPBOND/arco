import type { Item } from "~/api/types";
import type { Translate } from "~/i18n";
import type { Slide } from "../ui/ZoomableImage";
import { isImageStep, pictureName, pictureOf } from "./ImageStep";
import { carriedKey, pictureKey } from "./inlineImages";
import { replyPictures } from "./Markdown";

/** The pictures of a conversation's loaded items, in the order they come. A file that a step made
 * and the reply shows again is one picture. */
export function conversationPictures(items: Item[], cwd: string | null, t: Translate): Slide[] {
  const slides = new Map<string, Slide>();
  const add = (slide: Slide) => {
    if (!slides.has(slide.key)) slides.set(slide.key, slide);
  };
  for (const item of items) {
    if (item.type === "user_message") {
      item.content.filter((block) => block.type === "image").forEach((block, index) => {
        const src = block.data ? `data:${block.mimeType};base64,${block.data}` : block.uri;
        if (src) add({ key: carriedKey(item.id, index), alt: t("item.image"), image: { src } });
      });
    } else if (item.type === "agent_message") {
      for (const { source, alt } of replyPictures(item.text, cwd)) add({ key: pictureKey(source), alt, source });
    } else if (item.type === "tool_call" && isImageStep(item)) {
      const picture = pictureOf(item, cwd ?? "");
      const alt = pictureName(item, t);
      if (picture?.inline) add({ key: carriedKey(item.id, 0), alt, image: picture.inline });
      else if (picture?.source) add({ key: pictureKey(picture.source), alt, source: picture.source });
    }
  }
  return [...slides.values()];
}
