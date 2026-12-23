use super::*;

pub(super) fn paint_block(
    ui: &mut Ui<'_>,
    block: &Block,
    math: &mut Math,
    images: &mut inline_images::Images,
    cwd: &str,
) -> Option<PaintAction> {
    paint_block_sized(
        ui,
        block,
        math,
        images,
        cwd,
        BlockStyle::Message,
        CodeLine::Inside,
    )
}

/// The original's header strip of a code block: the language in small muted monospace ("text"
/// when the fence names none), a border line under it, and a quiet 24-pixel copy button that
/// confirms with a check for 1.2 seconds.
pub(super) fn code_header(ui: &mut Ui<'_>, language: &str, text: &str) {
    let border = assets::color(&assets::current_palette()["border"]);
    ui.row()
        .w_fill()
        .h(32)
        .pl(12)
        .pr(4)
        .items_center()
        .children(|ui| {
            let label = if language.is_empty() {
                "text"
            } else {
                language
            };
            let shown = ui
                .text(label)
                .mono()
                .text_size(12.)
                .muted()
                .w_fill()
                .truncate()
                .response();
            let font = cpui::Font::new(cpui::FontKind::Mono, ui.theme().text_size(12.));
            assets::tooltip_if_clipped(ui, &shown, label, font, shown.rect().w);
            copy_code(ui, text);
            ui.column()
                .absolute()
                .inset_x(0)
                .bottom(0)
                .h(1)
                .bg(border)
                .children(|_| {});
        });
    // Room between that line and the first line of code, which brings its own leading.
    ui.column().w_fill().h(4).children(|_| {});
}

pub(super) fn copy_code(ui: &mut Ui<'_>, text: &str) {
    let copied = ui.local("copied", || None::<Instant>);
    let since = copied.map(|at| at.elapsed());
    let confirming = since.is_some_and(|since| since < std::time::Duration::from_millis(1200));
    if let Some(since) = since.filter(|_| confirming) {
        ui.request_repaint_after(std::time::Duration::from_millis(1200) - since);
    }
    let (name, color) = if confirming {
        ("check", work_header::token("successForeground"))
    } else {
        ("copy", ui.theme().muted_foreground.alpha(0.7))
    };
    let icon = assets::icon_color_at(ui, name, false, color, 14.);
    let mut theme = ui.theme();
    theme.control_height_sm = 24.;
    theme.radius = 6.;
    // Lit with `accent` as the original's ghost buttons, not the card's own color.
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    let label = assets::t(if confirming {
        "common.copied"
    } else {
        "common.copy"
    });
    let clicked = ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_size(14.)
            .icon_only()
            .ghost()
            .small()
            .tooltip(label)
            .clicked()
    });
    if clicked {
        ui.copy_text(text);
        ui.local_mut("copied", || None, |at| *at = Some(Instant::now()));
    }
}

pub(super) fn paint_block_sized(
    ui: &mut Ui<'_>,
    block: &Block,
    math: &mut Math,
    images: &mut inline_images::Images,
    cwd: &str,
    style: BlockStyle,
    line: CodeLine,
) -> Option<PaintAction> {
    let (default_size, font) = assets::chat_style();
    let size = match style {
        BlockStyle::Message => default_size,
        BlockStyle::Preamble => 12.,
        BlockStyle::Reasoning => 14.,
    };
    BlockPainter {
        math,
        images,
        cwd,
        style,
        line,
        size,
        font,
    }
    .paint(ui, block)
}
struct BlockPainter<'a> {
    math: &'a mut Math,
    images: &'a mut inline_images::Images,
    cwd: &'a str,
    style: BlockStyle,
    line: CodeLine,
    size: f32,
    font: cpui::FontKind,
}
impl BlockPainter<'_> {
    fn paint(&mut self, ui: &mut Ui<'_>, block: &Block) -> Option<PaintAction> {
        let size = self.size;
        let font = self.font;
        match block {
            Block::Markup { layout, block } => return self.markup(ui, layout, block),
            Block::InlineImage { path, alt } => {
                return paint_inline(
                    ui,
                    self.images,
                    self.math,
                    self.cwd,
                    path,
                    alt,
                    (size, font),
                );
            }
            Block::Paragraph(text, relative) => {
                let em = *relative * size / typography::BODY;
                if matches!(self.style, BlockStyle::Message) {
                    return message_paragraph(ui, text, em, self.math, font).map(PaintAction::Link);
                }
                return runs(ui, text, em, false, self.math, font).map(PaintAction::Link);
            }
            Block::Answered(rows) => user_message::answered_card(ui, rows, None),
            Block::User(text) => {
                return user_message::bubble(ui, text, size, font, None).map(PaintAction::Link);
            }
            Block::Highlighted(text) => return highlighted(ui, text, size, self.math, self.line),
            Block::CodeHeader(language, text) => {
                code_card(ui, true, false, |ui| code_header(ui, language, text))
            }
            Block::CodeEnd => code_card(ui, false, true, |ui| {
                ui.column().w_fill().h(8).children(|_| {});
            }),
            Block::Thought(text) => thought(ui, text),
            Block::Table(cells, header) => {
                return plain_table(ui, cells, *header, size, self.math, font);
            }
            Block::Formula(src) => formula(ui, src, size, self.math),
            Block::Diagram(source) => return diagram(ui, source, size),
            Block::Image(pic) => {
                let act = attachment(ui, pic)?;
                return Some(PaintAction::Picture(inline_images::Opening {
                    copy: act == inline_images::Act::Copy,
                    ..pic.clone().into()
                }));
            }
            Block::Request(_) | Block::TurnEnd => {}
            Block::Note(text) if text.starts_with("Handoff · quoted history\n") => {
                handoff(ui, text);
            }
            Block::Note(text) | Block::Tool(text) => {
                ui.text(text).text_sm().muted().w_fill().selectable();
            }
            Block::Notice(level, text) => notice_row(ui, *level, text),
            Block::Live(text) if text.is_empty() => {}
            Block::Live(text) => {
                let height = typography::prose(size, font, std::iter::once(text.as_str()));
                ui.text(text)
                    .font(font)
                    .text_size(size)
                    .line_height(height)
                    .w_fill()
                    .selectable();
            }
            Block::Rule => {
                let border = ui.theme().border;
                ui.column().w_fill().h(1).bg(border).children(|_| {});
            }
            Block::CodeFold(hidden) => {
                code_fold(ui, *hidden);
            }
        }
        None
    }

    fn markup(
        &mut self,
        ui: &mut Ui<'_>,
        layout: &document::Markup,
        block: &Block,
    ) -> Option<PaintAction> {
        let size = self.size;
        let font = self.font;
        let mut action = None;
        let marker_line = match block.content() {
            Block::Paragraph(runs, relative) if !layout.markers.is_empty() => runs
                .metrics()
                .line(*relative * size / typography::BODY, font),
            _ => size * typography::LATIN_LEADING,
        };
        document_view::markup_with_line(ui, layout, size, marker_line, |ui| {
            action = if let (Some(table), Block::Table(cells, header)) =
                (&layout.table, block.content())
            {
                let table_style = document_table::TableStyle {
                    size,
                    font,
                    fill: self.style == BlockStyle::Reasoning,
                };
                document_table::row(ui, table, cells, *header, table_style, self.math)
                    .map(PaintAction::Link)
            } else {
                self.paint(ui, block)
            };
        });
        action
    }
}
fn thought(ui: &mut Ui<'_>, text: &str) {
    ui.collapsible(crate::assets::t("item.thought"))
        .children(|ui| {
            ui.text(text).text_sm().muted().w_fill().selectable();
        });
}
fn paint_inline(
    ui: &mut Ui<'_>,
    images: &mut inline_images::Images,
    math: &mut Math,
    cwd: &str,
    path: &str,
    alt: &str,
    (size, font): (f32, cpui::FontKind),
) -> Option<PaintAction> {
    let (max_w, max_h) = inline_images::REPLY;
    let (preview, key) = images.reply(cwd, path);
    match preview {
        // The text left the picture out, so its link stands in where there is none.
        inline_images::Preview::Link | inline_images::Preview::Failed(_) => {
            let link = Run {
                text: document::image_name(path).to_owned(),
                link: Some(path.to_owned()),
                ..Default::default()
            };
            runs(ui, &[link], size, false, math, font).map(PaintAction::Link)
        }
        inline_images::Preview::Picture(picture) => {
            let act = draw_picture(ui, &picture, false, max_h, Some(max_w))?;
            Some(PaintAction::Picture(images.opening(&key?, picture, act)))
        }
        inline_images::Preview::Loading(size) => {
            // Its room is kept where its size is known, so that the text below stays put.
            let (w, h) = size.map_or((0., 0.), |(w, h)| (w as f32, h as f32));
            let factor = (ui.available_width().min(max_w) / w.max(1.))
                .min(max_h / h.max(1.))
                .min(ui.scale_factor().recip());
            let surface = ui.theme().muted;
            let (w, h) = size.map_or((160., 90.), |_| (w * factor, h * factor));
            ui.column().w(w).h(h).rounded(8).bg(surface).children(|ui| {
                ui.text("").aria_label(alt);
            });
            None
        }
    }
}
fn highlighted(
    ui: &mut Ui<'_>,
    text: &[Run],
    size: f32,
    math: &mut Math,
    line: CodeLine,
) -> Option<PaintAction> {
    let mut link = None;
    let last = line == CodeLine::Last;
    code_card(ui, false, last, |ui| {
        ui.column()
            .w_fill()
            .px(12)
            .pt(2)
            // The frame's bottom edge takes a pixel, so the row keeps its height when
            // the next line arrives.
            .pb(if last { 1. } else { 2. })
            .children(|ui| {
                link = runs(ui, text, size * 0.9, false, math, cpui::FontKind::Mono);
            });
        if line == CodeLine::Fading {
            let surface = code_surface();
            ui.column()
                .absolute()
                .inset(0)
                .bg_gradient(cpui::Gradient::linear(
                    180.,
                    surface.alpha(0.),
                    surface.alpha(0.85),
                ))
                .children(|_| {});
        }
    });
    link.map(PaintAction::Link)
}
fn plain_table(
    ui: &mut Ui<'_>,
    cells: &[Vec<Run>],
    header: bool,
    size: f32,
    math: &mut Math,
    font: cpui::FontKind,
) -> Option<PaintAction> {
    let palette = assets::current_palette();
    // Rows without the shared Markdown table layout still need explicit
    // column widths. An unbroken token otherwise sizes the entire row.
    let mut link = None;
    let column = (ui.available_width() / cells.len().max(1) as f32).max(6. * size * 0.9 + 24.);
    ui.scroll()
        .flex_row()
        .w_fill()
        .gap(0)
        .bg(if header {
            assets::color(&palette["muted"])
        } else {
            assets::color(&palette["background"])
        })
        .children(|ui| {
            for cell in cells.iter() {
                ui.column().w(column).px(12).py(6.4).children(|ui| {
                    if let Some(clicked) = runs(ui, cell, size * 0.9, header, math, font) {
                        link = Some(clicked);
                    }
                });
            }
        });
    ui.separator();
    link.map(PaintAction::Link)
}
fn formula(ui: &mut Ui<'_>, src: &str, size: f32, math: &mut Math) {
    let scale = ui.scale_factor() * ui.zoom();
    let color = ui.theme().foreground;
    let image = math.get(src, size * 1.21, scale, color, true);
    match image {
        // A formula wider than the answer scrolls sideways rather than leaving the view.
        Some(image) if image.width > ui.available_width() => {
            ui.scroll()
                .flex_row()
                .w_fill()
                .h(image.height + 10.)
                .children(|ui| {
                    ui.image(&image.bitmap)
                        .size(image.width, image.height)
                        .aria_label(src);
                });
        }
        image => {
            ui.column().w_fill().items_center().children(|ui| {
                if let Some(image) = image {
                    ui.image(&image.bitmap)
                        .size(image.width, image.height)
                        .aria_label(src);
                } else {
                    ui.text(src)
                        .mono()
                        .w_fill()
                        .text_align(cpui::Align::Center)
                        .selectable();
                }
            });
        }
    }
}
/// A Mermaid diagram in a code card under the fence's header, which keeps its source one click
/// from the clipboard. The diagram is drawn at its own size, or narrower to fit the answer, and
/// opens in the image viewer when clicked. Until it is drawn the card keeps the diagram's room,
/// so the rows below stay put; a source the renderer cannot draw shows as code.
fn diagram(ui: &mut Ui<'_>, source: &str, size: f32) -> Option<PaintAction> {
    let mut action = None;
    code_card(ui, true, true, |ui| {
        code_header(ui, "mermaid", source);
        let measured = ui.available_width();
        // Before its first layout a row reports the window's width and is built again within the
        // frame; asking then would draw the diagram for a width it is never shown at.
        if measured >= ui.window_size().0 - 0.5 {
            ui.column().w_fill().h(160.).children(|_| {});
            return;
        }
        // The card's border and the 12-pixel margins on each side.
        let room = (measured - 26.).max(1.);
        let shown = crate::diagrams::get(ui, source, room);
        if let crate::diagrams::Shown::Failed = shown {
            ui.column().w_fill().px(12).pt(2).pb(8).children(|ui| {
                ui.text(source)
                    .mono()
                    .text_size(size * 0.9)
                    .w_fill()
                    .selectable();
            });
            return;
        }
        // A diagram comes drawn for this width; only one drawn for a wider window, standing in
        // while it is drawn again, is shown smaller.
        let fit = |width: f32, height: f32| {
            let factor = (room / width.max(1.)).min(1.);
            if factor > 0.999 {
                (width, height)
            } else {
                (width * factor, height * factor)
            }
        };
        ui.column()
            .w_fill()
            .px(12)
            .pt(4)
            .pb(12)
            .items_center()
            .children(|ui| match shown {
                crate::diagrams::Shown::Ready {
                    bitmap,
                    width,
                    height,
                } => {
                    let (w, h) = fit(width, height);
                    let target = ui
                        .image(&bitmap)
                        .size(w, h)
                        .button(assets::t("native.previewImage"))
                        .response();
                    if let Some(act) = image_viewer::picture_act(ui, &target) {
                        let picture = Rc::new(RefCell::new(Picture::Still(bitmap)));
                        action = Some(PaintAction::Picture(inline_images::Opening {
                            copy: act == inline_images::Act::Copy,
                            ..picture.into()
                        }));
                    }
                }
                crate::diagrams::Shown::Pending { size: laid_out, .. } => {
                    let (w, h) = laid_out.map_or((room, 160.), |(w, h)| fit(w, h));
                    ui.column().w(w).h(h).children(|_| {});
                }
                crate::diagrams::Shown::Failed => {}
            });
    });
    action
}
/// The largest attachment in a message, in logical pixels.
const ATTACHMENT: (f32, f32) = (224., 160.);

/// An attachment that a page left out, which is read in the size of its frame.
pub(super) fn left_out_attachment(
    ui: &mut Ui<'_>,
    images: &mut inline_images::Images,
    source: inline_images::Source,
) -> Option<PaintAction> {
    let key = inline_images::Key {
        cwd: String::new(),
        source,
        size: inline_images::Size::Attachment,
    };
    match images.look(&key) {
        inline_images::Preview::Picture(picture) => {
            let act = attachment(ui, &picture)?;
            Some(PaintAction::Picture(images.opening(&key, picture, act)))
        }
        inline_images::Preview::Loading(size) => {
            let (w, h) = size.map_or(ATTACHMENT, |(w, h)| (w as f32, h as f32));
            let factor = (ATTACHMENT.0 / w.max(1.))
                .min(ATTACHMENT.1 / h.max(1.))
                .min(1.);
            let theme = ui.theme();
            ui.row().w_fill().justify_end().children(|ui| {
                ui.column()
                    .w(w * factor)
                    .h(h * factor)
                    .rounded(12)
                    .border(1, theme.border)
                    .bg(theme.muted)
                    .children(|_| {});
            });
            None
        }
        inline_images::Preview::Failed(_) | inline_images::Preview::Link => {
            user_message::attachment(ui, assets::t("native.imageUnavailable"));
            None
        }
    }
}

fn attachment(ui: &mut Ui<'_>, pic: &Rc<RefCell<Picture>>) -> Option<inline_images::Act> {
    let palette = assets::current_palette();
    let frame = pic.borrow_mut().frame(Instant::now(), ui.waker());
    let (width, height) = frame
        .as_ref()
        .map(|(bitmap, _)| bitmap.size())
        .or_else(|| pic.borrow().size())
        .unwrap_or((224, 20));
    let limit = (ui.available_width() - 2.).clamp(1., ATTACHMENT.0);
    let factor = (limit / width.max(1) as f32)
        .min(ATTACHMENT.1 / height.max(1) as f32)
        .min(1.);
    ui.row().w_fill().justify_end().children(|ui| {
        ui.column()
            .w(width as f32 * factor + 2.)
            .h(height as f32 * factor + 2.)
            .rounded(12)
            .border(1, assets::color(&palette["border"]))
            .overflow_hidden()
            .children(|ui| draw_picture_frame(ui, pic, frame, false, ATTACHMENT.1, Some(limit)))
    })
}
fn handoff(ui: &mut Ui<'_>, text: &str) {
    let label = if assets::t("common.close") == "关闭" {
        "交接记录"
    } else {
        "Quoted handoff"
    };
    ui.collapsible(label).children(|ui| {
        let page = ui.local("handoff-page", || 0usize);
        let mut next = page;
        let mut lines = text.lines().skip(1 + page * 4);
        for row in lines.by_ref().take(4) {
            if let Ok([source, kind, body]) = serde_json::from_str::<[String; 3]>(row) {
                ui.text(format!("{source} · {kind}"))
                    .text_sm()
                    .muted()
                    .w_fill();
                ui.text(body).text_sm().selectable().w_fill();
            }
        }
        let more = lines.next().is_some();
        if page > 0 || more {
            ui.row().gap(6).items_center().children(|ui| {
                if ui.button("←").ghost().small().disabled(page == 0).clicked() {
                    next = page.saturating_sub(1);
                }
                ui.text((page + 1).to_string()).text_sm().muted();
                if ui.button("→").ghost().small().disabled(!more).clicked() {
                    next = page + 1;
                }
            });
        }
        if next != page {
            ui.local_mut("handoff-page", || 0usize, |value| *value = next);
        }
    });
}
