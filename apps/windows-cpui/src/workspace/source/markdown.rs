use super::*;

use crate::document::Block;

const PAGE_PAD: f32 = 20.;
const BLOCK_GAP: f32 = 10.;
const NOTE_LEFT: f32 = 10.;
const NOTE_RIGHT: f32 = 20.;

type SelectionGroup = (&'static str, (u64, usize));
struct Preview<'a> {
    blocks: &'a [Block],
    width: f32,
    group: SelectionGroup,
    base: &'a str,
    info: cpui::Color,
    accent: cpui::Color,
    note_icon: std::cell::OnceCell<cpui::Bitmap>,
    last_line: Option<u64>,
    menu_row: Option<usize>,
}

#[test]
fn markdown_new_rich_text_uses_the_pane_and_note_insets_in_one_pass() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column()
                .w(320)
                .h(160)
                .children(|ui| self.0.markdown_preview(ui));
        }
    }
    for annotated in [false, true] {
        let mut app = Conversation::default();
        app.workspace.preview_width = Some(320.);
        if annotated {
            app.workspace.file["review"]["lastLine"] = serde_json::json!(1);
        }
        // Warm the row height without asking CPUI for the paragraph's width.
        (app.workspace.markdown, app.workspace.markdown_ranges) =
            crate::document::markdown_with_ranges("one two");
        let mut d = crate::test_driver::Driver::new(Page(app));
        d.app.0.workspace.markdown = crate::document::markdown("one **two**");
        d.frame();
        assert_eq!(d.ctx.frame_times().passes, 1, "annotated={annotated}");
    }
}

#[test]
fn scrolling_single_line_markdown_does_not_rebuild_the_window_for_new_rows() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.markdown_preview(ui);
        }
    }
    for text in ["正文段落", "Body paragraph"] {
        let mut app = Conversation::default();
        let source = (0..100)
            .map(|i| format!("{text} {i}\n\n"))
            .collect::<String>();
        (app.workspace.markdown, app.workspace.markdown_ranges) =
            crate::document::markdown_with_ranges(&source);
        app.workspace.file["review"]["lastLine"] = serde_json::json!(200);
        let mut d = crate::test_driver::Driver::new(Page(app));
        d.ctx.input.pointer = Some((4., 150.));
        d.frame();
        for _ in 0..5 {
            d.ctx.input.scroll = 48.;
            d.frame();
            assert_eq!(d.ctx.frame_times().passes, 1, "{text}");
        }
        assert!(
            d.nodes()
                .iter()
                .any(|(_, n)| n.value() == Some(&format!("{text} 12")))
        );
    }
}

#[test]
fn markdown_table_keeps_the_review_menu_after_the_secondary_click() {
    use cpui::accesskit::Role;
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.markdown_preview(ui);
        }
    }
    let mut app = Conversation::default();
    (app.workspace.markdown, app.workspace.markdown_ranges) =
        crate::document::markdown_with_ranges("| A | B |\n|---|---|\n| left | right |");
    app.workspace.file["review"]["lastLine"] = serde_json::json!(3);
    let mut d = crate::test_driver::Driver::new(Page(app));
    let bounds = d
        .nodes()
        .into_iter()
        .find(|(_, n)| n.value() == Some("right"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    d.ctx.input.pointer = Some((bounds.x0 as f32 + 5., ((bounds.y0 + bounds.y1) / 2.) as f32));
    d.ctx.input.secondary = true;
    d.frame();
    d.frame();
    d.click(Role::MenuItem, assets::t("review.add"));
    assert_eq!(d.app.0.workspace.selection, Some(("source".into(), 1, 3)));
}

#[test]
fn copying_later_markdown_blocks_keeps_the_selected_utf8_offsets() {
    let blocks = crate::document::markdown("skip\n\none 甲\n\n乙 two\n\nskip");
    let point = |part, byte| cpui::SelectionPoint {
        order: [0, part, 0],
        byte,
    };
    let range = cpui::SelectionRange {
        start: point(1, "one ".len()),
        end: point(2, "乙".len()),
    };
    assert_eq!(crate::Timeline::selected_blocks(&blocks, range), "甲\n乙");
}

struct Annotation {
    range: Option<(u32, u32)>,
    active: bool,
    marked: bool,
    head: Option<(u32, u32)>,
    shown: bool,
}
impl Conversation {
    pub(super) fn markdown_preview(&mut self, ui: &mut Ui<'_>) {
        let blocks = std::mem::take(&mut self.workspace.markdown);
        let group = ("workspace-markdown", self.workspace.selection_generation());
        self.markdown_selection(ui, group, &blocks);
        let base = self.workspace.markdown_base();
        let mut clicked_link = None;
        let palette = assets::current_palette();
        let width = self
            .workspace
            .preview_width
            .unwrap_or_else(|| ui.available_width());
        let mut preview = Preview {
            blocks: &blocks,
            width: width - crate::code_view::PREVIEW_GUTTER - 2. * PAGE_PAD,
            group,
            base: &base,
            info: assets::color(&palette["info"]),
            accent: assets::color(&palette["accent"]),
            note_icon: Default::default(),
            last_line: self.workspace.file["review"]["lastLine"].as_u64(),
            menu_row: ui.local(("markdown-menu", group), || None),
        };
        // CPUI rebuilds the frame when a newly measured row changes the scroll
        // extent. Match ordinary one-line paragraphs, including their gap, and
        // avoid building a screenful of extra rows on a large wheel step.
        let (size, font) = assets::chat_style();
        let line = ui.local(("preview-line", group, size.to_bits(), font), || {
            blocks
                .iter()
                .take(32)
                .find_map(|block| match block.content() {
                    Block::Paragraph(runs, _) if !runs.metrics().heading() => {
                        Some(runs.metrics().line(size, font))
                    }
                    _ => None,
                })
                .unwrap_or(size * crate::typography::LATIN_LEADING)
        });
        let height = line * ui.theme().text_scale + BLOCK_GAP;
        let mut texts = Vec::new();
        let mut hover = None;
        let list = crate::code_view::preview_list(ui, blocks.len())
            .estimated_row_height_px(height)
            .show(|ui, i| {
                if self.markdown_row(ui, i, &mut preview, &mut clicked_link, &mut texts) {
                    hover = Some(i);
                }
            });
        if ui.input().secondary {
            ui.local_mut(
                ("markdown-menu", group),
                || None,
                |row| *row = preview.menu_row,
            );
        }
        if hover != self.workspace.markdown_hover {
            self.workspace.markdown_hover = hover;
            ui.request_repaint();
        }
        self.workspace.markdown = blocks;
        if let Some(anchor) = self.workspace.markdown_anchor.as_deref() {
            let input = ui.input();
            let scrolling = crate::history_load::ScrollInput::for_list(ui, &list, false).wheel
                != 0.
                || (input.pressed || input.touch_scroll)
                    && ui
                        .pointer()
                        .is_some_and(|(x, y)| list.rect().contains(x, y));
            // A cached heading can move. Locate it once in each version until confirmed.
            let pending = self.workspace.file_unsettled();
            if !scrolling
                && (!pending
                    || !ui.local_mut(
                        ("preview-anchor", group),
                        || false,
                        |seen| std::mem::replace(seen, true),
                    ))
                && let Some(row) = self.workspace.heading_row(anchor)
            {
                ui.set_top_row(&list, row, 0.);
            }
            if scrolling || !pending {
                self.workspace.markdown_anchor = None;
            }
        }
        if let Some(link) = clicked_link
            && !self.web_link(ui, &link)
            && let Some(row) = self.follow_preview_link(ui, &link, &base)
        {
            ui.set_top_row(&list, row, 0.);
        }
    }
    fn annotation(&self, i: usize, last_line: Option<u64>) -> Annotation {
        let range = self
            .workspace
            .markdown_ranges
            .get(i)
            .copied()
            .filter(|(start, end)| *start > 0 && last_line.is_some_and(|last| *end as u64 <= last));
        let active = range.is_some_and(|(start, end)| {
            self.workspace
                .selection
                .as_ref()
                .is_some_and(|(side, a, b)| {
                    side == "source" && start <= (*a).max(*b) && (*a).min(*b) <= end
                })
        });
        let marked = range
            .is_some_and(|(start, end)| self.workspace.note_marks.overlaps("source", start, end));
        // A list, table or code fence can span more than a viewport. Keep the
        // action beside the hovered row even when the block starts offscreen.
        let hovered = self.workspace.markdown_hover == Some(i);
        let head = range.filter(|_| {
            hovered || i == 0 || self.workspace.markdown_ranges.get(i - 1).copied() != range
        });
        let shown = marked || hovered;
        Annotation {
            range,
            active,
            marked,
            head,
            shown,
        }
    }
    fn markdown_row(
        &mut self,
        ui: &mut Ui<'_>,
        i: usize,
        preview: &mut Preview<'_>,
        clicked_link: &mut Option<String>,
        texts: &mut Vec<cpui::Response>,
    ) -> bool {
        let Annotation {
            range,
            active,
            marked,
            head,
            shown,
        } = self.annotation(i, preview.last_line);
        let Preview { blocks, info, .. } = *preview;
        let content = blocks[i].content();
        let (top, bottom) = Self::block_spacing(content, i, blocks.len());
        // Seed new rows only. CPUI keeps measured widths and corrects nested indents.
        let mut width = preview.width;
        if range.is_some() {
            width -= NOTE_LEFT + NOTE_RIGHT;
        }
        // Keep the clicked row's targets through menu dismissal and fade-out.
        // Ordinary scrolling needs no response buffer or menu per table cell.
        let menus = ui.input().secondary || preview.menu_row == Some(i);
        let row = ui
            .column()
            .w(cpui::Sizing::Percent(1.))
            .px(PAGE_PAD)
            .pt(top)
            .pb(bottom);
        let paint = |ui: &mut Ui<'_>| {
            let mut draw = || {
                ui.with_width_estimate(width, |ui| {
                    self.paint_markdown(ui, i, preview, clicked_link)
                });
            };
            if menus {
                crate::rich_text::with_texts(texts, draw);
            } else {
                draw();
            }
            if active || marked {
                ui.column()
                    .absolute()
                    .left(0)
                    .top(0)
                    .bottom(0)
                    .w(2)
                    .bg(info.alpha(if active { 1. } else { 0.6 }))
                    .children(|_| {});
            }
            if let Some((start, end)) = head {
                self.markdown_note_button(ui, start, end, shown, preview);
            }
        };
        // Only an annotatable row needs a separate inset highlight and hover target.
        let (_, block) = if range.is_some() {
            row.children(|ui| {
                ui.column()
                    .w_fill()
                    .pl(NOTE_LEFT)
                    .pr(NOTE_RIGHT)
                    .when(active, |row| row.rounded(4).bg(info.alpha(0.15)))
                    .children_with_response(paint)
            })
        } else {
            row.children_with_response(paint)
        };
        if menus {
            for target in texts.iter().chain([&block]) {
                if target.secondary_clicked() {
                    preview.menu_row = Some(i);
                }
                self.markdown_menu(ui, target, range, preview);
            }
        }
        if range.is_none() {
            return false;
        }
        if active
            && let Some((start, end)) = range
            && self
                .workspace
                .selection
                .as_ref()
                .is_some_and(|(_, a, b)| (start..=end).contains(&(*a).max(*b)))
        {
            self.workspace.note_anchor = Some(block);
        }
        // Selectable text and the comment button can own the pointer.
        ui.pointer()
            .is_some_and(|(x, y)| block.rect().contains(x, y))
    }
    fn markdown_menu(
        &mut self,
        ui: &mut Ui<'_>,
        target: &cpui::Response,
        range: Option<(u32, u32)>,
        preview: &Preview<'_>,
    ) {
        ui.context_menu(target).children(|ui| {
            if let Some((start, end)) = range {
                self.comment_action(ui, "source", start, end);
            }
            let selected = ui.document_selection(preview.group).map(|(range, _)| range);
            let copy = assets::t("common.copy");
            if assets::context_action(ui, "copy", copy, selected.is_some(), false)
                && let Some(range) = selected
            {
                ui.copy_text(crate::Timeline::selected_blocks(preview.blocks, range));
            }
        });
    }
    fn block_spacing(content: &Block, i: usize, count: usize) -> (f32, f32) {
        // Web's body is `px-5 py-4` with about 10 px between blocks. A code block's
        // rows join into one framed card, so only its last row keeps the gap.
        let gap = match content {
            Block::CodeHeader(..) | Block::Highlighted(_) | Block::CodeFold(_) => 0.,
            _ => BLOCK_GAP,
        };
        let top = if i == 0 { 16. } else { 0. };
        let bottom = if i + 1 == count { 16. } else { gap };
        (top, bottom)
    }
    fn paint_markdown(
        &mut self,
        ui: &mut Ui<'_>,
        i: usize,
        preview: &Preview<'_>,
        clicked_link: &mut Option<String>,
    ) {
        let Preview {
            blocks,
            group,
            base,
            ..
        } = *preview;
        let action = ui.selection_block(group, [0, i as u64, 0], |ui| {
            crate::paint_block(
                ui,
                &blocks[i],
                &mut self.math,
                &mut self.inline_images,
                base,
            )
        });
        if let Some(action) = action {
            match action {
                crate::PaintAction::Picture(picture) => {
                    self.viewer.open(ui, picture);
                }
                crate::PaintAction::Link(link) => *clicked_link = Some(link),
            }
        }
    }
    fn markdown_note_button(
        &mut self,
        ui: &mut Ui<'_>,
        start: u32,
        end: u32,
        shown: bool,
        preview: &Preview<'_>,
    ) {
        let label = format_args!("{} · {}–{}", assets::t("review.add"), start, end);
        let icon = preview.note_icon.get_or_init(|| {
            assets::icon_color_at(
                ui,
                "message-square-text",
                false,
                ui.theme().muted_foreground,
                14.,
            )
        });
        let mut theme = ui.theme();
        theme.control_height_sm = 24.;
        theme.muted = preview.accent;
        let clicked = ui
            .row()
            .absolute()
            .top(0)
            .right(0)
            .opacity(if shown { 1. } else { 0. })
            .focus_within(|style| style.opacity(1.))
            .children(|ui| {
                ui.with_theme(theme, |ui| {
                    ui.button(&label)
                        .icon(icon)
                        .icon_only()
                        .icon_size(14.)
                        .ghost()
                        .small()
                        .tooltip(&label)
                        .clicked()
                })
            });
        if clicked && !self.defer_review_click(ui, "source", start, end) {
            self.workspace.selection = Some(("source".into(), start, end));
        }
    }
    fn markdown_selection(&mut self, ui: &mut Ui<'_>, group: SelectionGroup, blocks: &[Block]) {
        if let Some(range) = ui.take_selection_copy(group) {
            ui.copy_text(crate::Timeline::selected_blocks(blocks, range));
        }
        // CPUI finishes the drag after layout, after this frame's UI has run.
        // Consume the release once, against the same file snapshot, on the next pass.
        let released = ui.input().released && !ui.input().cancel;
        let snapshot = self.workspace.file["review"]["snapshot"].as_str();
        let finished = ui.local_mut(
            (group, snapshot),
            || false,
            |pending| std::mem::replace(pending, released),
        );
        if released {
            ui.request_repaint();
        }
        if finished
            && !ui.input().pressed
            && !ui.input().cancel
            && let Some((selection, false)) = ui.document_selection(group)
            && let Some((start, end)) = review::markdown_selection_range(
                &self.workspace.markdown_ranges,
                self.workspace.file["review"]["lastLine"]
                    .as_u64()
                    .unwrap_or(0) as u32,
                selection,
            )
            && !self.defer_review_click(ui, "source", start, end)
        {
            self.workspace.selection = Some(("source".into(), start, end));
        }
    }
    fn follow_preview_link(&mut self, ui: &mut Ui<'_>, link: &str, base: &str) -> Option<usize> {
        if reqwest::Url::parse(link)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https" | "mailto"))
        {
            self.open_link(link);
        } else {
            let (raw, anchor) = link.split_once('#').unwrap_or((link, ""));
            let anchor = crate::inline_images::decode(anchor).filter(|anchor| !anchor.is_empty());
            let path = match reqwest::Url::parse(raw) {
                _ if raw.is_empty() => None,
                Ok(url) if url.scheme() == "file" && url.host_str().is_none_or(str::is_empty) => {
                    url.to_file_path()
                        .ok()
                        .map(|path| path.to_string_lossy().into_owned())
                }
                Ok(url) if url.scheme().len() != 1 => None,
                _ => crate::inline_images::decode(raw)
                    .map(|path| markdown_target(&self.workspace.cwd, base, &path)),
            };
            if let Some(path) = path {
                if self.file_path_action(
                    ui,
                    &path,
                    Some(&self.workspace.cwd.clone()),
                    anchor.is_some(),
                ) {
                    return None;
                }
                self.read_file(path);
                self.workspace.markdown_anchor = anchor;
            } else if raw.is_empty()
                && let Some(row) = anchor.and_then(|a| self.workspace.heading_row(&a))
            {
                return Some(row);
            }
        }
        None
    }
}
