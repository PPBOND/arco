# Workspace file and Git review

> The reference comparison and implementation plan below describe the original browser client. For current Windows work, start with [the native workspace](../apps/windows-cpui/src/workspace.rs) and the [Windows verification steps](#windows-release-entry-point).

## Reference checkout

Paths in the following table are relative to `src/renderer/src/` in Kettu.

| Interaction | Kettu behavior and source |
| --- | --- |
| File tree and quick find | The Files rail opens a file on click and pins its preview tab on double-click. The menu advertises `Mod+P` for Find File. The rail has filename and content modes, with virtualized results. A content hit opens the file at its source line. See `features/files/files-panel.tsx` at lines 122, 639, 685, 845, 997, and 1340. |
| Source review | Press a line number for one line or drag the gutter for an inclusive range. Kettu highlights the range during drag, normalizes the endpoints in either direction, and opens a comment popover on release. See `features/files/code-editor.tsx` at line 621 and `features/files/file-preview.tsx` at line 442. |
| Markdown review | Markdown opens rendered by default. A link to a source line opens source mode. In preview, selected text uses the enclosing Markdown blocks' source spans. See `features/files/file-preview.tsx` at line 554 and `features/files/markdown-reader.tsx` at line 165. |
| Git review | The Git changes list opens a per-file preview or an inline diff. Review uses the selected old or new side and that side's path and line numbers. In the local edits, a gutter button opens the comment card for a selected range or one line. A range spanning two sides is rejected. The draft keeps the displayed snapshot until the card closes. See `features/git/open-change-diff.ts`, `features/git/pane/changes-page.tsx` at line 643, and the untracked `features/files/reviewable-diff.tsx` and `features/files/diff-comment.tsx`. |
| Comment markers and drafts | `stores/file-reviews.ts` keeps panel-local notes and draft text in memory. In a session, `features/files/file-note-send.ts` stages comments in the composer. `features/session/composer/drafts.ts` uses local storage for session drafts. Arco needs saved review comments that survive reopening the file and restarting the app. |

No screenshot was attached to this step. Searches for named screenshots in the
Kettu checkout, local Kettu attachments, and the desktop screenshot folder
found no matching image. The interaction descriptions above come from source.

## Arco entry points and scope

The main checkout and the workflow branch started at `72332ed` (0.5.6).
Arco commits `99a10f0` and `197ca45` introduced its existing read-only preview.
Commits `ac18148` and `ffe41fc` cover file clicks and ranked file matches.
The local T3 Code checkout at `.orchestra/ref/t3code` was absent in both Arco
worktrees. Use the current Arco header, drawer, and control styles.

| Area | Current entry point and required change |
| --- | --- |
| Open and browse | Add a visible **Open file** button to the upper-right thread header, alongside the existing actions. It must work in a clean Git project and a plain folder. The current **Open** menu launches an external editor, terminal, or folder. Open a workspace-rooted Files panel with an expandable directory tree. Load child entries when a folder expands. A file row opens the existing read-only viewer. See [ThreadHeader](../apps/web/src/components/chat/ThreadView.tsx#L313) and [RightDrawer](../apps/web/src/components/RightDrawer.tsx#L84). |
| Quick find | Open or focus workspace find from the file panel and a keyboard shortcut. Reuse the Rust ranking in `fs.find` for file names and paths. The composer currently uses this RPC for `@` mentions. The command palette already uses `Mod+K` and chat find uses `Mod+F`. The Kettu reference also has a separate content-search mode. If exposed, run the search in Rust and open results at their source lines. See [files.rs](../crates/arco-core/src/files.rs#L84), [Composer](../apps/web/src/components/chat/Composer.tsx#L224), and [Shell](../apps/web/src/components/Shell.tsx#L176). |
| Source and Markdown | Preserve existing file links, line jumps, and supported image previews. Use the same file identity for Markdown source and preview. Source uses the line-number gutter. Preview needs a source line or source range for the rendered selection. On reopen, show the saved note at that source location. See [PreviewPanel](../apps/web/src/components/drawer/PreviewPanel.tsx#L52), [Markdown](../apps/web/src/components/chat/Markdown.tsx#L193), and [workspace.readFile](API.md#L66). |
| Git changes | Extend the existing Changes drawer and its per-file load. The current Git RPC compares HEAD with the working tree, including the net effect of staged and unstaged edits. `GitDiffResult` contains capped text for both sides and a unified patch. The UI strips patch headers and does not keep hunk line counters. The status parser also drops the old path of a rename. Preserve the old and new paths, where applicable, and return real line numbers with diff rows from Rust. Keep Git review distinct from provider tool output, which can lack file offsets. See [ChangesPanel](../apps/web/src/components/drawer/ChangesPanel.tsx#L142), [ToolDetails](../apps/web/src/components/chat/ToolDetails.tsx#L38), [workspace.rs](../crates/arco-core/src/workspace.rs#L230), and [GitDiffResult](../crates/arco-proto/src/rpc.rs#L792). |
| Saved notes | Store notes under `ARCO_HOME` through the Rust core. Keep one source of truth for save and reopen, with an atomic write or a transaction. Use the relevant workspace or worktree, normalized relative path, inclusive line range, note text, and snapshot identity. Git notes also bind to the comparison, side, and side-specific path. If a newer snapshot makes an anchor ambiguous, retain the note and show that the location changed. Saving a note is a local review action independent of sending a chat message. See [Home](../crates/arco-core/src/home.rs#L529) and [Architecture](ARCHITECTURE.md#data-directory). |

The existing `fs.list` RPC serves a general folder picker. The workspace tree
needs to stay within its selected root. Reuse the current read and Git checks
for canonical paths, relative paths, known remote roots, and opened-file
validation. A remote client must receive only the workspace data it could
already read. Use the existing Git command wrapper, which disables optional
locks, filesystem monitors, external diffs, text conversion, and configured
filters on the review path. Keep source files and the index read-only.

The existing workspace methods run through [RPC dispatch](../crates/arco-core/src/server/rpc.rs#L403).
If the review needs new wire types, record the contract with the workflow
owner and update the Rust types, generated TypeScript bindings, client mapping,
and API docs together. [Arco's verification rules](../AGENTS.md#verify-the-changed-behavior) govern
`arco-proto` changes.

## Acceptance cases

| Case | Evidence to capture |
| --- | --- |
| Real entry points | Open a workspace from a running Arco thread. Click the upper-right **Open file** button in a clean checkout and in a plain folder. Expand a nested directory, open a file, and repeat with keyboard find. Open the same file from a chat link with a line number. Check a narrow window and the neighboring Changes and external-open controls. |
| Text notes | Click a gutter line, then drag a range in both directions. Confirm the highlighted lines and saved note text. Reopen the panel, then restart with the same `ARCO_HOME` and confirm both notes. Check the same relative path in a second workspace. Include CRLF, a Unicode file name, and a file with no final newline. |
| Markdown notes | Add a source note and a rendered selection spanning two blocks. Check the source line range, switch modes, and reopen after restart. Cover a heading, a list, and a fenced block. Check that the rendered range maps back to the expected source lines. |
| Git anchors | Use staged and unstaged changes, an untracked addition, a deletion, and a staged rename with an edited line. Use a hunk below line 1 and different old and new line numbers. Save on each side, including context on both sides, then reopen. Check that the source path, actual line range, and selected side match. Check a cross-side drag, a binary file, a refresh while editing the note, and a changed snapshot after save. |
| Errors and access | Check an unreadable or missing file, a truncated preview, and a workspace with no changes. Verify that stale search and diff requests cannot replace the current view. Exercise the real local connection and the existing paired-device boundaries for traversal, a symlink escape, and an unrelated checkout. |

## Response-time checks

- `fs.find` currently walks and sorts on every request. It stops after 100,000
  yielded entries and caps output at 500 paths. Measure cold and repeated
  finds in a large workspace before adding a path cache. Debounce typing and
  use the latest query's result. Request tree children for expanded folders.
- `workspace.readFile` caps text at 256 KiB and images at 4 MiB. The current
  source view highlights and mounts every line. A 256 KiB file can still
  contain thousands of rows. Bound work by rendered rows as well as bytes.
  Measure Markdown parse time and first rendered blocks, including previews
  with many short blocks and a long code fence.
- Git status caps the returned file list at 500, but porcelain and numstat
  are captured before that limit. Per-file diff uses several Git processes
  and can send three capped text bodies. Start with the current on-demand
  load and measure Git time, Rust parse time, response bytes, and time to
  first usable rows. Use hunk offsets and independent old and new counters.
  Keep incomplete rows unselectable. Avoid rebuilding the patch or all
  row decorations during a gutter drag, and bound the number of mounted rows.
- Reuse the local `kettu-global-perf-fixture` as a reference for many changed
  files. A single read-only `git --no-optional-locks diff --no-ext-diff
  --no-textconv --numstat HEAD --` run found 500 files with 500 added lines
  and 500 deleted lines in 319 ms. This is one Git command sample. The Arco
  check should use one many-line file near and above the preview cap and one
  multi-hunk large diff. Record input sizes, cold and warm open times, request
  time and bytes, mounted rows, and the longest main-thread task during open,
  scroll, and drag. Hold input and build conditions fixed when comparing.

## Windows release entry point

Build the shipping `arco-desktop` target using the [Windows guide](../apps/windows-cpui/README.md#build-from-source). The core embeds the remote browser assets. CPUI renders the desktop file tree, previews and Git panes.

Run the product executable on Windows with a disposable `ARCO_HOME`. Test both a plain folder and a Git worktree. Open a file, navigate to a search hit, switch between the old and new sides of a diff, attach a note to a line range and reopen the file. Check the note after a restart and after the source changes. Include a large diff and verify that the conversation keeps its scroll position when the pane closes.

Record the product revision, window size, display scaling, input sizes and [interaction timings](performance.md). Test the paired browser separately when changing a shared RPC or browser behavior.

The original review covered source only.
