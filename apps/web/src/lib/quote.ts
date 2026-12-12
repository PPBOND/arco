export function quoteBlock(text: string) {
  const normalized = text.replace(/\r\n?/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
  if (!normalized) return "";
  return normalized.split("\n")
    .map((line) => line.trim() ? `> ${line}` : ">").join("\n");
}
