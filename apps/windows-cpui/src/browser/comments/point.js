// Finds the element at a point of the window, also in shadow trees and frames of the same site.
(x, y, describe) => {
  let left = 0, top = 0, at = document.elementFromPoint(x, y);
  while (at) {
    let inner = at.shadowRoot;
    if (!inner && at.tagName === "IFRAME") {
      try {
        inner = at.contentDocument;
      } catch {
        // A frame of another site is one thing.
      }
      if (inner) {
        const box = at.getBoundingClientRect();
        left += box.left + at.clientLeft;
        top += box.top + at.clientTop;
      }
    }
    const next = inner?.elementFromPoint(x - left, y - top);
    if (!next || next === at) break;
    at = next;
  }
  return at ? describe(at, x, y) : null;
}
