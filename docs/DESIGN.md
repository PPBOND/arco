# Designing the Arco interface

The first things a reader should see are the active conversation, the latest answer and anything that needs a decision. A user must be able to switch agents, review a change or answer an approval without losing their place.

Start with the [product rules](../AGENTS.md) and inspect the surrounding surface in the target client. Windows uses [CPUI](../apps/windows-cpui/src). Paired browsers use [React](../apps/web/src). Keep actions, wording and permission semantics consistent while respecting each platform's input and layout conventions.

## Conversation and navigation

- Keep the project hierarchy legible. Indent sessions under their project, align icons to the text and distinguish the active row from hover and keyboard focus. Show project and file names in labels. Offer full paths through explicit inspection or copy actions.
- Keep the header stable when titles are long. Limit the conversation title to two thirds of the space left after breadcrumbs and actions. Truncate on one line and show the full title on hover when clipped. Clip scrolling messages to the viewport between header and composer. Avoid repeating visible text in hover hints.
- Use a readable text measure and consistent paragraph spacing. Align user bubbles and their actions together. Preserve line breaks, lists, code, tables, formulas and mixed CJK and Latin text. A wide code block must not narrow the next paragraph.
- Show the newest messages on open. Loading earlier pages must preserve the first visible content and its offset. Follow new output only while the reader is at the end. Place the return-to-latest action near the bottom of the conversation, above the composer.
- Keep the pictures that an agent makes or looks at in its steps. A step shows its picture as a thumbnail at the end of its row, and a folded group shows the last three beside its summary. Only a picture that the reply itself contains shows large.
- Keep reasoning, tool output, related sessions and raw logs inspectable on demand. Make pending approvals and recoverable errors visible where the user can act on them.
- Say what was done and what is happening in two different places. The line of a folded group names the finished steps in plain words. A lone file or command goes by its name and the rest are counted. The line above the composer names the step under way and its time, and opens that step. The timeline does not repeat it.
- Move one mark per running conversation in the sidebar and one in the conversation. The star says that an agent works. The turning arc says that Arco waits for data. In the sidebar the first visible row of a conversation has the star, and a row that saves a change shows the arc in its place. Use [`activity.rs`](../apps/windows-cpui/src/activity.rs) and [`Activity.tsx`](../apps/web/src/components/ui/Activity.tsx) for both marks. CPUI's own spinner redraws the window on every display frame.
- Never show the raw marks of unfinished Markdown in a streaming reply. Draw an open code block, table or emphasis as if it were closed. A large piece of text flows in within a moment, and small pieces show as they arrive.

## Composer and approvals

Use the agent's advertised capabilities and confirmed values. Keep access controls together, model choices near their reasoning and speed options, and send or stop easy to reach. Reserve space for essential actions before measuring variable labels. At narrow widths, shorten labels or move secondary actions into a menu. Keep their accessible names and current values available.

Planning describes how an agent works. Sandbox scope and approval policy describe what it can do. If the protocol exposes independent choices, preserve them independently. If it exposes a single mode, show only valid combinations. Leaving a planning mode must never silently enable automatic approval.

A settings change should update the relevant control in place. Preserve unsent text, attachments, focus and the visible conversation if it fails. Prevent Enter from sending while an IME composition is active. Verify commit, cancellation, multiline input and keyboard navigation through open menus.

## Files, Git and SSH

- When opening a workspace split, start the conversation at half its previously visible content width, subject to minimum pane sizes. Respect a user-adjusted divider. Restore the reading position on close and use a compact view when two usable panes no longer fit.
- Give file selection a quiet theme-aware background with legible icons, labels and focus indicators. Preserve the file, revision, diff side and selected line range when attaching a review note. Show a stale note honestly after the source changes.
- Keep Windows SSH sessions independent. A terminal with focus owns its keyboard input. Switching sessions, resizing the panel or closing a tab must leave other connections and the chat draft intact.

## Visual language and settings

Reuse theme tokens, icon shapes, typography and spacing from adjacent controls. Use clear surface boundaries without backdrop blur. Pair color with text or an icon for destructive choices, warnings and connection state. Keep focus visible on both light and dark surfaces.

Prefer a sensible default. Place a new setting with the feature it affects and keep related settings together. List agents under Settings → Agents and the programs behind them under Settings → Harness. A row says what matters most about its item, such as the account, a missing sign-in or a newer version, and opens a page with the rest. The agents list leaves out programs that are not installed. The Harness list has them in a group of their own. Offer a sign-in where it is missing, in the composer as well as in Settings, and show it going on in the same place. Say in plain words that the agent's own program signs in. Use the existing Arco component as the primary reference. T3 Code can inform spacing and interaction patterns when a reference is available. Preserve [third-party notices](../apps/web/THIRD_PARTY_NOTICES.md) and avoid copying branding.

## Review a rendered change

| Exercise | Look for |
| --- | --- |
| Empty, loading, populated, failed and retry states | No blank dead ends, stale controls or unexpected layout jumps |
| Narrow, normal, split, maximized and restored windows | Stable alignment, hit targets, menus and scroll anchors |
| Light and dark themes, scaled displays and fractional font sizes such as 15.5 px | Text contrast, baselines, line wrapping, clipping and focus rings |
| Mouse, keyboard, touch where supported, Chinese IME and selection across blocks | Correct focus, composition, copy and dismissal behavior |
| Long history, rapid switches, streaming and large diffs | Responsive input, bounded work per frame and no cross-session updates |

Use matching content and dimensions for before-and-after screenshots. Check a real window for OS input and lifecycle behavior. Follow the [performance guide](performance.md) for timing and process measurements.
