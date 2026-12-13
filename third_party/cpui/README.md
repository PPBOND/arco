# Native UI notices

CPUI is based on upstream commit
`4da1047e52188abc401ef2c61330541dffafb34a` from
https://github.com/DEEIX-AI/cpui. Arco applies the adjacent
`animated-gif.patch`, `native-document.patch`, `taskbar-icon.patch` and, from Arco 1.1.0,
`rustfmt.patch` and `scroll.patch`. The formatting patch covers Rust path dependencies
visited by the workspace formatter. The pinned 1.1 tree in
`apps/windows-cpui/prepare-sdk.mjs` is
`f5e1349b346f4f8811269198d0f7938f3a2d07e6`.
For the 1.0 build, preserve the prepared 1.1 SDK and follow the
[Windows SDK rollback instructions](../../apps/windows-cpui/README.md#sdk-and-product-assets).

The scroll patch changes wheel onset, Windows frame pacing and optional timing diagnostics.
The taskbar patch passes the window icon to both Windows icon slots.
The native patch pauses animation clocks and repaint timers while minimized,
retains the last layout and pending repaint, and invalidates one restored frame.
Occlusion is tracked separately from minimization and application visibility.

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
