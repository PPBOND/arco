/** A coarse display label. Never send the user agent or hardware fingerprints. */
export function devicePlatform(): "android" | "ios" | "windows" | undefined {
  const ua = navigator.userAgent;
  if (/Android/i.test(ua)) return "android";
  if (/iPhone|iPad|iPod/i.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1)) return "ios";
  if (/Windows/i.test(ua)) return "windows";
  return undefined;
}
