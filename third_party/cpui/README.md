# Native UI notices

Arco uses [CPUI v0.3.0](https://github.com/DEEIX-AI/cpui/releases/tag/v0.3.0), commit
`6987c46fff839ce23111bcb3754d167e0b4d6978`. Prepare it with
`node apps/windows-cpui/prepare-sdk.mjs`. The patched Git tree is
`cf7cff26f0fbbd07370be14a94cde70abf3468c6`.

1. `upstream-0.3.patch` applies [anchored overlays and scroll limits](https://github.com/DEEIX-AI/cpui/commit/638eed7) and [unchanged Windows frames](https://github.com/DEEIX-AI/cpui/commit/6139787) from upstream, excluding changelog changes. The release already contains [allocation and icon optimizations](https://github.com/DEEIX-AI/cpui/commit/2f02506) and [DPI handling](https://github.com/DEEIX-AI/cpui/commit/28ac22a).
2. `arco-0.3.patch` carries Arco's document selection, rich text, native window and taskbar behavior, GIF and audio support, controls, wheel onset and diagnostics. Windows application wakes use the frame clock. The watchdog falls back to a timer after repeated near-instant compositor ticks. Occlusion, minimization and visibility are tracked separately.

3. `caret-0.3.patch` extends the painted caret into the vertical padding without widening it.
4. `sticky-list-0.3.patch` measures the tail of a new variable-height list that follows the end. Existing scroll positions and explicit row requests take precedence.
5. `link-menu-0.3.patch` reports secondary clicks on individual rich text links and anchors their shared menu at the pointer.
6. `reference-0.3.patch` draws a leading icon and a hover-sensitive underline on a web reference without adding characters to the selection.
7. `image-paste-0.3.patch` adds opt-in clipboard image handling before text edits, Windows Explorer file lists and bounded bitmap thumbnails.
8. `format-0.3.patch` aligns the patched code with the workspace rustfmt check.
9. `overlay-bounds-0.3.patch` lets a native child stay visible under unrelated menus while yielding to overlapping panels and modal dialogs.
10. `selection-menu-0.3.patch` enables Copy for selected document blocks and uses compact, labelled rows with built-in icons in the text menu.
11. `scroll-damage-0.3.patch` keeps the strip exposed by a scroll separate from narrow rails when combining them would repaint a large unchanged area. The renderer still draws each damaged pixel at most once. It also updates the shadow tests for the patched canvas API.
12. `rich-layout-0.3.patch` reuses measured widths and line geometry across adjacent layout passes while resolving links, colors, selection and bitmap content on every pass. Oversized paragraphs and duplicate widget keys skip reuse.
13. `layout-damage-0.3.patch` omits unpainted layout boxes from damage calculations. Clipping boxes keep their bounds so partial redraws can still reach their children.
14. `covered-scroll-0.3.patch` skips copies covered by the final redraw region and keeps adjacent plain boxes and canvases from extending into a scrolling viewport. Adding or removing a control preserves the unchanged trailing nodes.
15. `scroll-extent-0.3.patch` avoids another layout pass when remeasuring a virtual list changes its extent by one floating-point step within the same pixel. Scroll offsets and thumb drags keep their exact values.
16. `width-0.3.patch` lets a virtual list estimate the width of new rows from its column. Measured widths take precedence and the layout checks each estimate before painting.
17. `scroll-text-0.3.patch` caches repeated scrolling labels within a renderer, clips their ink to the current damage and avoids registering unrelated context menu targets. Editors and parallel blending keep their existing text path.

18. `document-copy-0.3.patch` registers a text menu for selectable rich paragraphs and syntax spans, lets a selected link use that menu, and preserves the document selection while a custom file menu handles the click. Select All uses the same block coordinates as drag selection.

The remaining 0.1.4 patches are historical inputs for earlier Arco checkouts.
The 0.3.0 preparation script preserves a recognized 0.1.4 checkout for rollback.
Arco's offscreen driver in `apps/windows-cpui/src/test_driver.rs` is adapted from
`crates/cpui/tests/integration/common.rs` at upstream commit
`4da1047e52188abc401ef2c61330541dffafb34a`.

`LICENSE` and `NOTICE` are unmodified upstream texts. The notice retains
the rendering layer's Winc attribution under Apache-2.0. The Winc application
is not bundled; no Winc application source or logos were copied. The retained
project names identify their authors and sources.

The Windows installer places these files in `licenses/cpui`, and the
following font notices in `licenses/fonts`:

- Inter: `fonts/Inter-LICENSE.txt`, copied from the same pinned CPUI
  `assets/fonts/Inter-LICENSE.txt`. The native UI embeds Inter-Regular.ttf
  in `apps/windows-cpui/src/assets.rs`.
- STIX Two Math: `fonts/STIXTwoMath-LICENSE.txt`, copied from
  `latex-rust` 3.0.3's `fonts/stix-two-math/OFL.txt`. The native math
  renderer uses that crate's embedded STIX font via `MathFont::stix_two_math`.
  The crate records upstream revision
  `b0759a07fcd8d6225bf9f78a9a323df881bf8d22`.

Both font notices preserve their authors' complete SIL Open Font License 1.1.
