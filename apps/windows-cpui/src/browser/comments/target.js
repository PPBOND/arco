// What a comment on a part of the page is about. It runs only after one of Arco's own commands.
// `node` lies under the pointer, which is at (x, y) in the top page if that is known. Returns the
// left, top and bottom edge in device pixels, and the words. No words mean the whole page.
(node, x, y) => {
  const words = text => (text ?? "").trim();
  let at = node.nodeType === 1 ? node : node.parentElement;
  if (!at) return null;
  at = at.closest("svg") ?? at;
  const page = at.ownerDocument, view = page.defaultView;
  // Bold words and links belong to their paragraph.
  const alone = ["IMG", "CANVAS", "VIDEO", "INPUT", "TEXTAREA", "SELECT", "BUTTON", "IFRAME", "EMBED", "OBJECT"];
  while (!alone.includes(at.tagName) && at.parentElement
    && ["inline", "contents"].includes(view.getComputedStyle(at).display)) at = at.parentElement;
  const box = at.getBoundingClientRect();
  const whole = at === page.body || at === page.documentElement || box.height > view.innerHeight * 1.2;
  let left = 0, top = 0;
  try {
    for (let inner = view; inner.frameElement; inner = inner.parent) {
      const frame = inner.frameElement, edge = frame.getBoundingClientRect();
      left += edge.left + frame.clientLeft;
      top += edge.top + frame.clientTop;
    }
  } catch {
    // A page of another site keeps its place to itself.
  }
  let text = "";
  if (!whole) {
    const shown = words(at.innerText ?? at.textContent);
    text = shown || ["aria-label", "alt", "title", "placeholder"].map(name => words(at.getAttribute(name))).find(Boolean)
      || `<${at.localName}${at.id && "#" + at.id}${[...at.classList].slice(0, 2).map(name => "." + name).join("")}>`;
    if (shown) {
      // Shows what the comment quotes.
      const range = page.createRange(), selection = view.getSelection();
      range.selectNodeContents(at);
      selection.removeAllRanges();
      selection.addRange(range);
    }
  }
  const scale = devicePixelRatio;
  let place = [left + box.left, top + box.top, top + box.bottom];
  // The bottom of something tall can be far from where the user looks.
  if (whole || box.height > 160) place = y === undefined ? [place[0], place[1], place[1] + 24] : [x, y - 12, y + 12];
  return [...place.map(value => value * scale), text.slice(0, 2000)];
}
