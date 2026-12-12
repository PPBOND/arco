import { type ReviewBlock, type ReviewPage, reviewPages } from "./markdownReviewPages";

let pages: ReviewBlock[][] = [];
self.onmessage = ({ data }: MessageEvent<{ text?: string; page?: number }>) => {
  if (data.text !== undefined) pages = reviewPages(data.text);
  if (data.page === undefined) return;
  const page: ReviewPage = { page: data.page, total: pages.length, blocks: pages[data.page] ?? [] };
  self.postMessage(page);
};
