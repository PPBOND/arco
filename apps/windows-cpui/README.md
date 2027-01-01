# Native CPUI desktop

Windows, macOS and Linux share this crate. See the [build guide](../../docs/desktop.md) for platform-specific packaging. The [arco-desktop entry](../desktop/src/lib.rs) calls [`arco_windows_cpui::run`](src/lib.rs). CPUI draws the window on the CPU. The [backend](src/backend.rs) talks to the embedded Rust core through an authenticated in-process connector. Paired browsers use the separate [web client](../web). Node.js is a development dependency for preparing assets and replaying test data.

## Images in conversations

The desktop can preview local PNG, JPEG, GIF and WebP files outside the project.
Images larger than 4 MiB and up to 64 MiB use a reduced still preview.
The original file stays unchanged. Network images never load automatically.

Focus the composer and press Ctrl+V or choose **+ → Paste files or image** on Windows.
Clipboard pixels take priority over accompanying text. Files copied in Explorer
follow the file picker rules in local conversations. Images go inline for
agents that accept them. Other files appear as editable `@path` references.
The existing draft and its selection survive an image paste.

Click a thumbnail to preview it. Right-click an attached or displayed image to
copy it, or press Ctrl+C with the viewer open. Copy uses the original pixel
dimensions regardless of zoom. For animations, copy exports one frame as PNG.
Remove a draft image with its adjacent ×. Thumbnails use the shared background
decoder and cache up to 32 previews, each at most 144 pixels on its longest side.

## Build outputs in messages

Click a local build output such as a ZIP, APK or shared library to select it in
the system file manager. Right-click a file link to show the file or copy its
path. Source links with line numbers still open at the requested line.

When viewing a paired computer, click a build output or choose **Download to
this computer** from a file link or the file preview. **Show on that computer**
selects the file on the other screen instead. Both computers must
support `workspace.downloadFile`. Choose a new filename on the receiving
computer. The source must be a regular file on the host. Arco checks each chunk
against the same file snapshot, discards partial downloads on cancellation or
failure, and leaves existing files untouched.

Keep working while the file downloads. The progress card's × hides it without
interrupting the transfer. **Cancel** stops the download. When the file is saved,
click the completion card to locate it in the receiving computer's file manager,
or dismiss the card with ×.

## Mermaid diagrams

A closed ```` ```mermaid ```` fence in a finished reply shows as a diagram under
its code header, whose button still copies the source. A reply that is still
streaming, an unclosed fence and a reviewed Markdown file show the code. One
background thread lays out and draws each diagram at the width it is shown, so
scrolling copies pixels instead of scaling them. Until it is drawn, the card
keeps the diagram's size. Text uses Segoe UI and Microsoft YaHei, loaded on
first use. Up to 48 drawn diagrams or 24 MiB stay cached, and a source the
renderer cannot draw, or one over 16 KiB, shows as code.

## Another computer in this window

A paired computer has the same settings, menus and dialogs here as in its own window. Its name is
beside the title of the settings. The host does the work: it checks MCP servers, runs Git and the
agents' programs and reads their files, so nothing of that may run in this process. File dialogs
of this PC know nothing about the other one's files, so [a list from the host](src/remote_project/computer.rs)
takes their place. What opens on the other screen says so. [A test](src/settings/account_tests.rs)
compares every settings page with that of the host's own window. The theme, layout and terminals
belong to this PC, and so does the list of computers. A host with an older Arco (`fullAccess` is
missing in its `AppInfo`) shows its settings without the controls.

Disconnecting one ends its circuit at once and lets [its drafts](src/relay/closing.rs) be written in
the background. If that fails, its row in the device list says so and offers to try again. It opens
again, its card is removed and Arco quits only after the drafts are saved.

When a sign-in page sends the browser back to `localhost`, [this window](src/callback.rs) waits on
that port for as long as the sign-in takes and passes the request on to the host.

## Several conversations in one window

Right-click a conversation in the sidebar and choose **Open in split view**, or click it with Ctrl
held, to show it beside the open one. The menu of a conversation starts a new one there. Up to four
fit, in columns of one or two. Drag the gap between two to resize them and double-click it to make
all equal. The × in a header, **Close split** in the sidebar and Ctrl+W take one off the screen. It
goes on working, and the focus returns to the one that had it before. Ctrl+1 to Ctrl+4 move the
focus. The [layout](src/split/memory.rs) is kept beside the drafts, for each computer that this
window shows.

`Conversation` stays the window and holds the state of one conversation, the one with the focus.
[`Pane`](src/split.rs) lists the fields that belong to a single conversation. The other panes wait
in `split.parked`, and `with_pane` exchanges them with the fields of the view to draw them, to give
them their replies and events, and for their timers. So no code needs to know which pane it runs
for, as long as every such field is in that list. What is kept by the ID of a conversation, such as
drafts, attachments and pending sends, is shared by all, and so are the connection, the catalogue
and the settings.

- Request IDs and generations carry the ID of their pane above bit 40. A reply finds its pane by
  that, also after the focus has moved. IDs of panes are never used again.
- A conversation is open in one pane at most. `open` goes to the pane that already shows it.
- While the panes are drawn, the view holds the state of the one being drawn. What starts, closes or
  adds a pane from there waits for the end of the frame (`Choice` in [`split.rs`](src/split.rs)).
- `with_panel` runs for the conversation whose side panel shows, which need not have the focus.
- Global widget keys carry the pane too, see [`instance.rs`](src/instance.rs).
- [`grid.rs`](src/split/grid.rs) decides where a new pane goes and what a small window hides.

## MCP settings

**Settings → MCP** has two lists. **Added** shows each server once, with the agents that use it
and what it still lacks, and below it the names from the agents' own files. **Marketplace** is a
bundled catalogue in seven categories. A server has a page of its own in both.

The [catalogue](assets/mcp-catalog.json) names who makes each server, its website, how to reach it
and which keys it reads. Packages have a fixed version. Opening a card starts and sends nothing.
A search looks through the catalogue on this computer. The public MCP Registry is asked only after
an edit on the Marketplace tab with online search enabled. After a 260 ms pause, a query of at
least three characters is sent. Enter searches immediately, including shorter terms. The switch
beside the search field keeps searches local when off. Only search terms and pagination
parameters go to the public registry. Its entries are untrusted.
Arco builds only versioned npx and uvx commands and HTTPS addresses from them, and
leaves out variables that decide which code runs.

**Add** saves a server for the agents chosen on its page. Codex and Claude Code, including added
accounts, support general MCP entries. Hindsight also works with Pi and ACP agents through the
installed DevSessionArchive connector. A disabled agent can be configured without turning it on.
Each agent keeps its own list and switch. An agent whose own file already has a server of
that name is left out. A server of the user's own is a command as in a terminal, an HTTPS address
(HTTP on loopback) or a pasted `mcpServers` configuration, which can hold several servers.

**Keys** never become a part of the settings, which hold only the names of variables. A key goes
to `service-keys.json` in Arco's folder and from there into the environment of the agents that use
the server. Without one, the variable of the system is used. Commands and arguments are visible in
launch settings, so never put secrets there. Removing a server forgets its keys.

**Sign in** runs in the agent's own program, one agent at a time: `codex mcp login`, or Claude
Code's `mcp_authenticate` request. The browser opens on the computer you are using, and the program
keeps what it gets.

**Check** connects once from the host, lists the tools with their descriptions and
calls none. It uses the same keys as the agents. A server that agents sign in to refuses Arco's
own attempt, which only shows that it answers. Arco checks a server after adding it or changing its
key, and otherwise on a click. For the VM connector the local tunnel is reported separately.
Reaching its port does not prove that the remote memory service can answer.

Codex receives a configuration override for each server and Claude Code receives `--mcp-config`.
The agents' own files stay untouched. A change restarts the idle conversations of the agents it
affects, so the next message uses it, and is refused while one of them works. After a lost reply
Arco reads the saved lists before it accepts another change. On Windows, Claude Code needs a native
executable for JSON arguments. Batch launchers are rejected before the change is saved.

If DevSessionArchive is installed, **Hindsight · VM** reuses its local connector and SSH tunnel.
The other Hindsight entry expects a local HTTP service. Neither installs a backend.

## Harness updates on Windows

In **Settings → Harness**, the Codex update button opens the verified version manager with the
stable release already selected. Install and switch there to keep the existing system copy.
For a manually selected Magpie executable, confirm the old path before switching. Arco checks
the Windows asset size and SHA-256 against the GitHub release and removes the confirmed old
executable only after a successful switch. It leaves the containing folder and session data alone.

## Sending messages

A message sent to an idle conversation appears at its end at once, marked Sending…. The editor clears on submission so you can start typing the next message while the agent connects. The agent's copy replaces the pending message. If delivery fails, the original text returns above any new draft. A message still being saved when the connection drops stays unsent even after a reconnect. During a turn the message appears in the queue or in the turn it steers. A new conversation keeps its composer in place and shows the first message when it opens.

## Switching agents

The model control shows the next destination. Its menu and the × beside it cancel the switch and keep the draft. Send is all it takes: the message goes out with the history of the conversation, also of earlier agents in it, and with its access, plan mode, effort and speed. Another account of the same agent gets the same settings, and full access in place of a custom Codex profile that it does not have. If Arco cannot tell what the conversation may do, the destination gets full access, too. Another agent gets the nearest level that does no more without asking, so full access becomes its mode without questions ([access.rs](../../crates/arco-core/src/access.rs), [permissions.rs](../../crates/arco-core/src/conversation/permissions.rs)). Only a destination that would be allowed more and cannot be changed, a used-up budget, a missing sign-in or a model that is gone keeps the message back, with one line in the message box. If the conversation, its access or the list of models changed meanwhile, [the desktop](src/application/switching.rs) tries again up to three times. A message that may have arrived is never sent again.

Opening an existing conversation's model menu refreshes the choices in the background. Repeat opens within a minute reuse successful results. If an upgrade invalidates a saved selection, the composer reads the models again and goes on only with the same conversation, account and model. A changed draft stays unsent.

During an active Codex turn, Steer inserts a queued message into that turn. A definite rejection keeps the message queued. If the provider loses the receipt, check native history before sending the message again.

Older conversation segments use the same Markdown rendering and file links as current replies. Each segment shows its model once. Older messages remain read-only.

## Reviewing a turn

After a turn ends, choose **Review** or a file below the answer. The right panel shows a directory tree and line counts for that turn's recorded patches. The arrows beside a file name step through repeated edits to that file. Counts add up the edits reported by completed tools. Shell commands that report no diff contribute no files.

Click a line number on the old or new side of the diff, or drag across a range, and save a comment. It joins the conversation draft for you to review before sending. This panel uses only the recorded changes. Open the Git panel separately to inspect the current worktree.

**Undo** and **Commit & create PR** ask for confirmation, and the host carries them out. Arco verifies the recorded edits against HEAD and the current files using a temporary Git index. Staged edits to those paths or additional changes in the same files block the operation. Undo removes files added by the turn. Choose **Commit locally** to keep the commit on the current branch without publishing.

Creating a PR requires an authenticated GitHub CLI, a GitHub origin and HEAD at the tip of its default branch. Arco switches to a new `arco/` branch, commits the verified paths, pushes that branch and opens a pull request. If publication fails after the commit, the local commit remains available.

## Markdown preview and comments

Open a Markdown file from a conversation link or the file tree. The preview follows saves to the open file. Use **Source** to see the original markup and the eye button to return to the preview. The native renderer supports common README HTML such as headings, links and emphasis. It does not run scripts, fetch remote images or apply arbitrary CSS.

In a Markdown file preview, drag across a passage or hover over a block and click its comment icon. A right-click offers the same for the block or the selected words, and in the source of a file and in a diff for the line under the pointer. Save attaches the comment to the corresponding source lines and adds it to the open conversation's draft. The message stays unsent. If the document changes while you are commenting, reload the preview and check the line range before saving.

## Built-in browser

Each conversation has its own tabs and selection. A window keeps up to eight live WebView2 pages across its conversations and connected computers. Opening another page can release the least recently shown idle page. Arco keeps its address and reloads it when selected. In-page state and the back stack can be lost. Arco skips pages with detected edits, audio, pending work, an external window or an AI grant. If no page can be released, close one and retry.

After five seconds in the background, Arco asks WebView2 to reduce memory use and suspend quiet pages. Returning to a suspended tab resumes it without navigation. After 60 seconds in the background, Arco can release a suspended page if the document is unchanged, its edit check passed and it has no audio, pending work, external window or AI grant. This also applies while Arco is in the tray. The last released controller frees the shared browser environment. Reopening the tab reloads its address and can lose in-page state and navigation history. A menu or dialog temporarily covering a page starts neither timer.

Use **Browser tools** on a loaded page to preview a 390 × 844 phone or 768 × 1024 tablet with touch input. Choose **Desktop** to restore normal input. On an HTTP or HTTPS site the menu can also launch an installed Chrome or Edge in a separate temporary window. This starts a fresh profile with its own local debugging connection, limited to the new target. It does not attach to a personal browser. Save your work before closing the window. The × on the target row closes just the temporary window. Closing the owning tab closes both. Arco asks for confirmation in either case. Arco removes the temporary profile on normal closure. Files can remain after an abrupt shutdown or if another process keeps them open.

Open the side panel from the top-right corner of the conversation and choose Web, Files, Git, or Side question when the session supports it. The same button brings back the chooser while a tool is open. Escape returns to the previous view. The sidebar globe and Ctrl+Shift+L still toggle the browser directly. Drag the divider to resize it, or double-click to reset. Folding the pane retains tabs and revokes AI control. Closing the final tab releases the browser runtime. Choose a browser when first opening a site from chat. General settings offer the system browser, the built-in browser and Ask every time. A remembered choice applies to the registrable domain, including subdomains. Localhost and loopback addresses default to Arco. Right-click any web link to choose either browser once, copy the link or forget a saved choice. Ctrl-click switches the destination for one visit. Shift-click selects Arco. Agent authentication stays in the system browser.

Arco stores up to 500 known sites and 500 explicit choices in desktop preferences. Clearing these records leaves cookies and browser data intact. A blank tab uses only CPUI. The first navigation checks the system WebView2 runtime and creates a Wry child view. If the runtime is unavailable, the user can open Microsoft's download page. The installer does not redistribute Chromium.

Hiding Arco in the tray revokes AI control, asks quiet pages to suspend and leaves temporary Chrome and Edge windows open. Losing the debugging connection also leaves those windows open. When a conversation's last member is deleted or its computer disconnects, you can still save your work and close the temporary window in Chrome or Edge. Exiting Arco closes all remaining temporary windows.

The built-in browser has its own profile under `ARCO_HOME/browser` (default `~/.arco/browser`). Tabs share website data. Exiting Arco releases the built-in controllers and leaves the profile on disk. Pages have no Arco IPC bridge. Browser pop-ups, downloads and permission requests are disabled. Use the external browser button for sites needing those features.

### Comment on a webpage

Right-click anywhere in a page and choose **Add comment**. It is about the selected words, the image or the part of the page under the pointer, and about the whole page where there is nothing to name. That works in an online document too, which is editable as a whole. Some pages have a right-click menu of their own. For those the comment button in the toolbar marks the parts of the page under the pointer until one is clicked. The page sees neither the marks nor the click. Escape ends it. The card appears just below the selection in the same window and flips above it near the bottom. Staged comments appear as removable chips inside the message box. Press Enter to add it to the draft, Shift+Enter for a new line or Escape to dismiss. Hover a comment chip above the message box to preview the source, click it to edit or use × to remove it. The comment joins the active draft alongside code comments. It is sent only when you send the message. Page and image references omit query strings and fragments. Text quotes keep up to 8,192 characters.

For agents that accept images, Arco offers an optional, separately removable attachment for a cached PNG, JPEG, GIF or WebP up to 6 MiB. If the image is unavailable, the dialog shows that only the source and comment will be included. This action requires no AI browser pairing.

### Optional AI control over MCP

The Windows executable doubles as a local MCP stdio server. Add it explicitly to a trusted MCP client. Substitute the actual path to the installed executable or the extracted portable executable.

```json
{
  "mcpServers": {
    "arco-browser": {
      "command": "C:/Path/To/Arco/arco-desktop.exe",
      "args": ["--browser-mcp"]
    }
  }
}
```

1. Visit an HTTP or HTTPS page in Arco. To control a temporary Chrome or Edge window, open it through **Browser tools** first. Select the sparkle icon (**Connect AI assistant**) beside the intended target and give the displayed pairing code to your chosen client.
2. Ask it to call `browser_connect` with the code. The code is a single-session credential. Keep it out of logs and public messages. The first response reports that approval is pending. Verify the current page and code, then click **Allow scripts**. No page content is returned before approval.
3. Use `browser_snapshot` to obtain visible text and numbered controls in the viewport. The client can call `browser_click` with an index, `browser_fill` with an index and text, or `browser_scroll` with signed pixels. Request a new snapshot after scrolling or when controls change. Replaced controls are rejected. These helpers operate on the main document.
4. Use `browser_evaluate` with a `code` string for arbitrary page JavaScript. For example, `{"code":"await Promise.resolve(document.title)"}` returns the title in `value`. A function body can use `return`. Results must be JSON-serializable. Requests and replies each have a 64 KiB transport limit. The evaluation timeout is eight seconds. The client receives no general DevTools endpoint.

5. `browser_set_device` accepts a `preset` of `phone`, `tablet` or `desktop`. The first call to `browser_network_requests` or `browser_console_messages` starts monitoring that domain. Repeat to read totals and up to 32 recent summaries. Set `enabled` to false to stop and clear that domain. Summaries omit URLs, headers, bodies and console argument values. Each domain parses at most 512 events per second, and reports skipped events.

Only approve a trusted client on a page you intend to share. An approved client can see personal content and perform actions in the signed-in session, including submitting forms. Keep sensitive pages out of scope and treat page content as untrusted. There is no per-click confirmation. Once approved, the agent stays on that tab while you browse other built-in tabs in the same conversation. Use **View AI tab** to return to it. **Take over** stops new calls and clears monitoring. **Hand back** requires a fresh snapshot for numbered controls. Refused requests are never replayed. The × in the control bar revokes access. Leaving the conversation, hiding the pane, navigating away, closing the target, client disconnection and a ten-minute timeout also end the pairing. Hiding the target in an external browser revokes access. Revocation cannot undo a request or script already started. Arco never edits agent configuration.

## Build from source

Run the following commands from the repository root on the build host. Use Git, Node.js 24, pnpm 10, Rust 1.100 or newer and the Windows MSVC x64 toolchain. Prepare the browser bundle before Cargo embeds it for remote access.

```sh
node apps/windows-cpui/prepare-sdk.mjs
pnpm --dir apps/web install --frozen-lockfile
pnpm --dir apps/web build
cargo build --locked --release --target x86_64-pc-windows-msvc -p arco-desktop
```

The default product output is `target/x86_64-pc-windows-msvc/release/arco-desktop.exe`. Use this executable for startup, window, tray, SSH and installer checks. See [desktop packaging](../../docs/desktop.md#build).

Windows x64 builds (MSVC and GNU) load the pinned Microsoft `WebView2Loader.dll` beside the executable on demand. Both the loader and the Edge WebView2 Runtime are optional. Without them HTML files open as source and web links can still use the system browser. For real browser tests, place the x64 DLL from `webview2-com-sys` under `out/x64` beside the native test executable.

The x64 MSVC build resolves memory and exception helpers from the system Universal CRT on Windows 10 and 11. Packaging checks for Visual C++ runtime imports. The installer and portable ZIP include the verified loader from the Cargo build output. For cross-builds, copy it beside the EXE or pass its path with `-WebView2Loader`.

### Package on Windows

Install NSIS 3 and run PowerShell 7 from the repository root. The executable must include Arco's product name and version. For a cross-build, copy the compiled executable to the packaging host first.

```powershell
./apps/windows-cpui/installer/package.ps1 -Executable target/x86_64-pc-windows-msvc/release/arco-desktop.exe -MakeNsis "${env:ProgramFiles(x86)}/NSIS/makensis.exe"
```

The installer and portable ZIP both include `DeskDive.zip`. Keep it and `WebView2Loader.dll` beside the executable when extracting the portable build. The packaging host needs Node.js, tar and curl. To package offline, pass `-DeskDiveArchive <path>` with the [pinned Windows archive](../../crates/arco-core/src/computer/releases.json). Arco verifies and extracts the included archive on first use without a network request. See [Computer Use](../../docs/ARCHITECTURE.md#computer-use).

The script writes the executable, portable ZIP, per-user installer and SHA-256 checksums to `target/windows-bundle`. Pass `-OutputDirectory` to choose another directory. An optional `-CertificateThumbprint` enables Windows SDK Authenticode signing of the application, uninstaller and installer. The native resource build uses `windres` or the Windows SDK resource compiler.

For an upgrade smoke test, use two Arco builds and a disposable directory.
The harness uses a unique instance name and data directory. It exercises
the installer hooks without writing the user's uninstall or shortcut entries.

```powershell
./apps/windows-cpui/installer/tests/upgrade.ps1 -OldExecutable $old -NewExecutable $new -TestRoot $temp -MakeNsis $compiler
```

### SDK and product assets

[prepare-sdk.mjs](prepare-sdk.mjs) pins [CPUI v0.3.0](https://github.com/DEEIX-AI/cpui/releases/tag/v0.3.0) at commit `6987c46fff839ce23111bcb3754d167e0b4d6978`. It applies the [upstream performance fixes](../../third_party/cpui/upstream-0.3.patch), [Arco integration](../../third_party/cpui/arco-0.3.patch), [caret painting](../../third_party/cpui/caret-0.3.patch), [initial sticky list measurements](../../third_party/cpui/sticky-list-0.3.patch), [link menus](../../third_party/cpui/link-menu-0.3.patch), [inline web references](../../third_party/cpui/reference-0.3.patch), [image paste](../../third_party/cpui/image-paste-0.3.patch), [formatting](../../third_party/cpui/format-0.3.patch), [native child overlay bounds](../../third_party/cpui/overlay-bounds-0.3.patch), [document selection menus](../../third_party/cpui/selection-menu-0.3.patch), [scroll damage](../../third_party/cpui/scroll-damage-0.3.patch), [rich text layout reuse](../../third_party/cpui/rich-layout-0.3.patch), [layout-only containers](../../third_party/cpui/layout-damage-0.3.patch), [scroll coverage](../../third_party/cpui/covered-scroll-0.3.patch), [scroll extent rounding](../../third_party/cpui/scroll-extent-0.3.patch), [initial row widths](../../third_party/cpui/width-0.3.patch) and [scrolling text](../../third_party/cpui/scroll-text-0.3.patch) in order. The expected tree under `.orchestra/cpui-sdk` is `2000cdaff44e8d45d573ca39acb244c7d20c5380`. The SDK includes the CPUI 0.3 test harness for integration tests. The app tests retain their [direct frame driver](src/test_driver.rs) for precise input control.

A clean, recognized 0.1.4 SDK is moved to a sibling directory ending in `-previous` only after the replacement is verified. Keep this backup for rollback. On a mismatch, preserve the entire modified SDK before preparing a fresh one. To build an older release use a separate checkout with its own preparation script. The [notices](../../third_party/cpui/README.md) describe the patches and licenses.

Use `CPUI_TRACE=1` to diagnose frame timing and the source of Windows redraws. An application frame may skip presentation only when the window is valid and undamaged. Native paint, restore and DPI transitions still need a valid frame. Leave tracing off for ordinary timing comparisons.

Normal builds consume the checked-in [product assets](assets/product.json). Changes to shared themes, translations or icons may require regeneration with [sync-assets.mjs](sync-assets.mjs). That script also expects unpacked icon and theme packages under `.orchestra/native-assets/`. Check its input paths before running it and review the resulting diff.

## Native tests

This directory has its own Cargo workspace and lockfile. Build the native library test harness separately from root workspace tests.

For local `x86_64-pc-windows-gnu` builds, put LLVM-MinGW's `bin` on `PATH` for the C compiler, `dlltool` and `windres`. The repository selects Rust's bundled `rust-lld` for this target. GNU ld 2.44 can omit imports when multiple Rust libraries use `raw-dylib` for the same DLL, causing an access violation even with `--list`. Check that the test executable starts and lists the requested tests before running them.

```sh
cargo test --locked --release --no-run --target x86_64-pc-windows-msvc --manifest-path apps/windows-cpui/Cargo.toml --lib
```

Use the test executable path printed by Cargo. On Windows, set `$testExe` to the path of that executable and use PowerShell 7 to list or filter cases.

```powershell
& $testExe --list
& $testExe history_worker_limit_changes_at_six_available_cpus --test-threads=1
& $testExe late_history_success_and_failure_cannot_replace_the_new_thread_state --test-threads=1
```

Check the number of tests that actually ran. For tests that export frames, set `ARCO_SNAPSHOT_DIR` to a fresh output directory. Inspect the images at the tested size. The [recorded native checks](../../docs/evidence/windows-cpui/native-050/README.md) apply only to their stated revision and fixtures.

## Remote project folders on Windows

Choose **Add project → Remote folder**, select a trusted SSH alias, browse or
enter a POSIX path, then choose **Open folder**. The picker uses Windows OpenSSH
in batch mode with strict host verification and a Rust SFTP v3 reader.
Configure key authentication and verify the fingerprint first. The picker
reuses the connection, skips links and limits each listing to 50,000 entries
or 10,000 subdirectories.

A separate window connects to a Linux x86-64 helper over SSH standard streams.
No drive mapping, filesystem driver or port forwarding is required. The remote
account needs gzip, sha256sum, standard shell utilities, compatible libraries
and its own configured agents. Files, Git and agent tools run on the host.
The starting directory does not restrict access. The window can see other
projects and history available to the account. Use a dedicated account for
isolation. Closing the SSH window or losing connectivity may stop running
tasks. Reopen from the local window and verify receipts before resending.

For an existing repository, the helper uses gitoxide for status, diffs, history,
blame, branches and listing worktrees. Creating a worktree still requires Git
on the host. Agent commands such as `git commit` or `git push` also require a
remote Git executable. Regular directories can be opened without a repository.

The first open caches a digest-verified executable under ~/.cache/arco/ssh.
Each directory gets separate state under ~/.arco-ssh. The helper exits with
the SSH connection. Local drafts are separated by host and directory under
%LOCALAPPDATA%/Arco/ssh-drafts.

### Building with the Linux helper

On a Linux x86-64 cross-build host, run these commands from the project root.

~~~sh
export ARCO_SSH_PAYLOAD="$(sh apps/windows-cpui/build-ssh-helper.sh)"
cargo build --release --locked --target x86_64-pc-windows-msvc -p arco-desktop
~~~

For native Windows builds, transfer arco-remote.gz and arco-remote.sha256
together and set ARCO_SSH_PAYLOAD to the archive path. Use the same source
revision for both builds. Builds without the payload support local projects only.

## Side chat

Use **Side question** in the conversation menu, **Ctrl+Shift+B**, or type
`/btw` followed by a question in the main composer. An empty `/btw` opens the
panel. The side composer can send while the main task is running. Quote adds a
completed answer to the main draft for review. Clear deletes the local side
transcript. Switching conversations keeps the side chat running. Returning to
the conversation restores the question, answer and unsent draft. Arco keeps up
to 12 side chats per connection, including the visible one. A new question at
capacity releases the oldest idle background chat or waits for the user to
retry if all 12 are busy. Closing a panel releases its native chat. A reopened
panel shows up to 12 previous exchanges for reference. Arco keeps the 12 most
recent closed panels in memory and retains unsent drafts separately by
conversation until exit. The next side chat starts with fresh native context.

During an answer, Enter uses the running send preference. For Codex, use
Ctrl+Enter (Cmd+Enter on macOS) or the send menu to choose the other action.
Other providers queue follow-ups. The panel holds up to eight. Each keeps
its context mode and inference options. Only a successful answer advances the
queue. A stop, failure, panel close or disconnect pauses it until the user sends
the head again. Codex can steer the current side turn. Magpie and Claude Code
offer **Stop and send** instead. This submits the replacement as a new question
after cancellation of the current side request, leaving the main task alone.

The divider starts at approximately 60/40 on wide windows. On narrow windows,
the side chat sits below the main chat. It shows only side questions and their
answers. Codex reads current progress on each explicit question or uses a fixed
snapshot. A fixed selection before the first question takes effect when that
question is sent. Switching back to live continues from the last synchronized
main progress. If the temporary context is lost, the composer and context controls
are hidden and **Start new side chat** appears beside the status message, near the
top even of a short panel. The new chat, or a
reopened panel, restores the failed question as an unsent draft. Claude Code's
native side request uses live context.
The side chat inherits the main model, reasoning effort and speed. When Codex
advertises choices for that model, the two controls in the side composer can
override effort and Standard or Fast independently. Other agents inherit the
main settings. Fast may use additional quota. Each
selection applies to the next side turn, including retries. Choose **Follow
main chat** to reset one control. A new or cleared panel resets both.
The Files or Git view pauses underneath it and refreshes once its watcher resumes.

Run the CPUI tests with the native test executable. The light and dark examples
save `btw-wide-light.png` and `btw-narrow-dark.png` under `ARCO_SNAPSHOT_DIR`.
Compare the timing case across identical builds and settings with tracing off.

```powershell
& $testExe side_questions::tests --test-threads=1
& $testExe side_chat_frame_performance --ignored --nocapture --test-threads=1
```

The fake Codex app-server fixture covers the first running turn, follow-ups,
parent isolation and cancellation without sending a provider prompt.

```sh
cargo test --locked -p arco-core --features codex --test websocket -- --codex-side-chat-fixture
```

## Run the replay fixture

Build the standalone executable on the build host using the native manifest.

```sh
cargo build --locked --release --target x86_64-pc-windows-msvc --manifest-path apps/windows-cpui/Cargo.toml
```

On Windows x64, pass the resulting executable to [start-demo.ps1](start-demo.ps1) from the repository root. Adjust the path if you copied it from another machine.

```powershell
./apps/windows-cpui/start-demo.ps1 -Executable ./apps/windows-cpui/target/x86_64-pc-windows-msvc/release/arco-windows-cpui.exe
```

The script creates a disposable Codex profile, workspace and Arco home in a fresh temporary directory. Launching the executable directly uses the ordinary home unless you supply your own environment.

1. Open **Benchmark text** with 3,000 messages. Check the animated GIF, open it at **100%** and close it.
2. Send `selection replay`. Scroll up and select an earlier sentence during the reply. Check that the selection stays anchored. Use **跳到最新** to reach the end marker.
3. Open **Benchmark heavy** with 30,000 messages. Scroll to the beginning of the loaded page and choose **加载更早的消息**. Verify that the reading position survives the prepend.

## Signed Windows updates

The desktop checks the latest GitHub release for `latest.json`. The installer URL must match the repository, tag and x64 filename. The desktop verifies the signed version and installer bytes against [the public key](updater.pub) before displaying the final restart confirmation. Dismissing the dialog cancels installation. Windows Authenticode signing is a separate operation.

The embedded Windows client checks a few seconds after startup and every six hours thereafter. Failed checks retry after one minute, then five minutes, then every 30 minutes. A transient network interruption allows one fresh download within the original 15-minute limit. A retry truncates the partial file and follows a new redirect from the same release URL. Write failures and signature failures stop the update. Arco never automatically retries an installation or restart.

Use [sign.ps1](installer/sign.ps1) with Minisign and the maintainer’s Ed25519 key to sign the finished installer locally. The script verifies the signature against the public key and writes a base64-encoded `.sig` file. The trusted comment binds both the installer name and version.

```powershell
./apps/windows-cpui/installer/sign.ps1 -Installer target/windows-bundle/Arco-1.1.0-windows-x64-setup.exe -KeyFile $HOME/.minisign/minisign.key
```

Use the version being released in the installer path. Publish the installer, detached signature and manifest together. The manifest uses the `windows-x86_64` platform with the absolute GitHub release asset URL and detached signature string. Keep the private key on the maintainer's local machine. Forks need their own updater key and repository URL.

The ignored `signed_windows_release_matches_the_embedded_key_and_rejects_tampering` test reads downloaded assets from `ARCO_SIGNED_RELEASE_DIR`. It checks the signature, version and rejection of a one-byte change in memory without executing the installer.
