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

/// The top of a code block: its language with the icon of such a file, and a quiet button that
/// copies the code and confirms with a check for 1.2 seconds. The code follows on the same
/// surface.
pub(super) fn code_header(ui: &mut Ui<'_>, language: &str, text: &str) {
    let (name, file) = crate::syntax::named(language);
    ui.row()
        .w_fill()
        .h(34)
        .pl(CODE_PAD)
        .pr(5)
        .gap(7)
        .items_center()
        .children(|ui| {
            let icon = file
                .and_then(|file| assets::file_icon(ui, file, 14., 0.))
                .unwrap_or_else(|| {
                    assets::icon_color_at(ui, "code", false, ui.theme().muted_foreground, 14.)
                });
            ui.image(&icon).size(14, 14);
            let shown = ui
                .text(name)
                .font_medium()
                .text_size(12.)
                .muted()
                .w_fill()
                .truncate()
                .response();
            let font = cpui::Font::ui(ui.theme().text_size(12.)).weight(cpui::FontWeight::MEDIUM);
            assets::tooltip_if_clipped(ui, &shown, name, font, shown.rect().w);
            copy_code(ui, text);
        });
}

/// Where code starts in its card.
pub(crate) const CODE_PAD: f32 = 13.;
/// The room under a line of code, beside its leading. The last line of a block that still streams
/// has the room of the block's end, so nothing moves when that arrives.
pub(crate) fn under_code(line: CodeLine) -> f32 {
    if line == CodeLine::Last {
        code_blocks::END
    } else {
        1.
    }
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
        BlockStyle::Reasoning => reasoning::TEXT_SIZE,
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
    fn paragraph_size(&self, relative: f32) -> f32 {
        // A thought's headings stay at body size, including their list markers.
        match self.style {
            BlockStyle::Reasoning => self.size,
            _ => relative * self.size / typography::BODY,
        }
    }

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
                let em = self.paragraph_size(*relative);
                return message_paragraph(ui, text, em, self.math, font).map(PaintAction::Link);
            }
            Block::Answered(rows) => user_message::answered_card(ui, rows, None),
            Block::User(text) => {
                return user_message::bubble(ui, text, size, font, None).map(PaintAction::Link);
            }
            Block::Highlighted(text) => return highlighted(ui, text, size, self.math, self.line),
            Block::CodeHeader(language, text) => {
                code_card(ui, true, false, |ui| code_header(ui, language, text))
            }
            Block::CodeEnd => code_end(ui),
            Block::Thought(text) => thought(ui, text),
            Block::Table(cells, header) => {
                return plain_table(ui, cells, *header, size, self.math, font);
            }
            Block::Formula(src) => formula(ui, src, size, self.math),
            Block::Diagram(source) => return diagram(ui, source, size),
            Block::Image(pic) => {
                let act = attachment(ui, self.images, pic)?;
                return Some(PaintAction::Picture(inline_images::Opening {
                    copy: act == inline_images::Act::Copy,
                    ..pic.clone().into()
                }));
            }
            Block::Request(_) | Block::TurnEnd | Block::From(_) => {}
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
            Block::Paragraph(runs, relative) if !layout.markers.is_empty() => {
                runs.metrics().line(self.paragraph_size(*relative), font)
            }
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
    let most = (inline_images::across(ui).min(max_w), max_h);
    let (preview, key) = images.reply(cwd, path);
    let size = match preview {
        // The text left the picture out, so its link stands in where there is none.
        inline_images::Preview::Link | inline_images::Preview::Failed(_) => {
            let link = Run {
                text: document::image_name(path).to_owned(),
                link: Some(path.to_owned()),
                ..Default::default()
            };
            return runs(ui, &[link], size, false, math, font).map(PaintAction::Link);
        }
        inline_images::Preview::Loading(size) => size,
        inline_images::Preview::Picture(picture) => {
            // The worker wakes the window once. Paint the frame that consumes its result.
            let frame = picture.borrow_mut().frame(Instant::now(), ui.waker());
            if frame.is_some() || !picture.borrow().loading() {
                if let Some((bitmap, _)) = &frame {
                    images.takes(ui, inline_images::room(ui, bitmap.size(), most).1);
                }
                let act = draw_picture_frame(ui, &picture, frame, false, max_h, Some(max_w))?;
                return Some(PaintAction::Picture(images.opening(&key?, picture, act)));
            }
            if let Some(retry) = picture.borrow().retry() {
                ui.request_repaint_after(retry);
            }
            images.known_size(key.as_ref()?)
        }
    };
    // Keep the picture's room until it can be drawn.
    let (w, h) = size.map_or((160., 90.), |size| inline_images::room(ui, size, most));
    images.takes(ui, h);
    let surface = ui.theme().muted;
    ui.column().w(w).h(h).rounded(8).bg(surface).children(|ui| {
        ui.text("").aria_label(alt);
    });
    None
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
    // Syntax highlighting tests whether all runs fit on one line. Seed that
    // test with the padded code width when this row enters a virtual list.
    let inner = ui.available_width() - 2. * (CODE_PAD + 1.);
    code_card(ui, false, last, |ui| {
        ui.column()
            .w_fill()
            .px(CODE_PAD)
            .pb(under_code(line))
            .children(|ui| {
                link = ui.with_width_estimate(inner, |ui| {
                    runs(ui, text, size * 0.9, false, math, cpui::FontKind::Mono)
                });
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
    let theme = ui.theme();
    let (em, scale) = Math::metrics(ui, size);
    let image = math.get(src, em, scale, theme.foreground, true);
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
        // The card's border and the margins on each side.
        let room = (measured - 2. * CODE_PAD - 2.).max(1.);
        let shown = crate::diagrams::get(ui, source, room);
        if let crate::diagrams::Shown::Failed = shown {
            ui.column().w_fill().px(CODE_PAD).pb(10).children(|ui| {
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
            .px(CODE_PAD)
            .pt(4)
            .pb(14)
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
            let act = attachment(ui, images, &picture)?;
            Some(PaintAction::Picture(images.opening(&key, picture, act)))
        }
        inline_images::Preview::Loading(size) => {
            let (w, h) = size.map_or(ATTACHMENT, |size| inline_images::room(ui, size, ATTACHMENT));
            images.takes(ui, h + 2.);
            let theme = ui.theme();
            ui.row().w_fill().justify_end().children(|ui| {
                ui.column()
                    .w(w + 2.)
                    .h(h + 2.)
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

fn attachment(
    ui: &mut Ui<'_>,
    images: &mut inline_images::Images,
    pic: &Rc<RefCell<Picture>>,
) -> Option<inline_images::Act> {
    let palette = assets::current_palette();
    let frame = pic.borrow_mut().frame(Instant::now(), ui.waker());
    let size = frame
        .as_ref()
        .map(|(bitmap, _)| bitmap.size())
        .or_else(|| pic.borrow().size())
        .or_else(|| pic.borrow().stored_size())
        .unwrap_or((224, 20));
    let limit = (inline_images::across(ui) - 2.).clamp(1., ATTACHMENT.0);
    let (width, height) = inline_images::room(ui, size, (limit, ATTACHMENT.1));
    images.takes(ui, height + 2.);
    ui.row().w_fill().justify_end().children(|ui| {
        ui.column()
            .w(width + 2.)
            .h(height + 2.)
            .rounded(12)
            .border(1, assets::color(&palette["border"]))
            .overflow_hidden()
            .children(|ui| draw_picture_frame(ui, pic, frame, false, ATTACHMENT.1, Some(limit)))
    })
}
/// The history that a message brought along from the model before.
pub(crate) fn quoted_history(text: &str) -> Option<&str> {
    text.strip_prefix("Handoff · quoted history\n")
}

/// Says that a message carries it. Opened, it shows who said what, or the lines as they were sent.
pub(crate) fn handoff(ui: &mut Ui<'_>, lines: &str, agents: &[arco_proto::AgentInfo]) {
    const PAGE: usize = 4;
    let zh = assets::t("common.close") == "关闭";
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let label = tr("已带上之前的对话", "Earlier conversation included");
    ui.collapsible(label).children(|ui| {
        let (page, raw) = ui.local("handoff-page", || (0usize, false));
        let mut next = (page, raw);
        let mut rows = lines.lines().skip(page * PAGE);
        for row in rows.by_ref().take(PAGE) {
            let quote = (!raw).then(|| serde_json::from_str::<[String; 3]>(row));
            let Some(Ok([source, kind, body])) = quote else {
                ui.text(row).text_sm().muted().selectable().w_fill();
                continue;
            };
            let who = if kind == "User" {
                tr("你", "You").to_owned()
            } else {
                let (agent, model) = source.split_once(" / ").unwrap_or((&source, ""));
                let model = (model != "unknown model").then(|| model.to_owned());
                let agent = agent.to_owned();
                let name = crate::continuity::Speaker { agent, model }.name(agents, &[]);
                if kind.starts_with("Assistant") {
                    name
                } else {
                    [&name, tr("执行记录", "Step")].join(" · ")
                }
            };
            ui.text([&who, tr("：", ": "), &body].concat())
                .text_sm()
                .selectable()
                .w_fill();
        }
        let more = rows.next().is_some();
        ui.row().gap(6).items_center().children(|ui| {
            if page > 0 || more {
                if ui.button("←").ghost().small().disabled(page == 0).clicked() {
                    next.0 = page.saturating_sub(1);
                }
                ui.text((page + 1).to_string()).text_sm().muted();
                if ui.button("→").ghost().small().disabled(!more).clicked() {
                    next.0 = page + 1;
                }
            }
            let other = if raw {
                tr("按对话查看", "Show as conversation")
            } else {
                tr("查看原文", "Show original")
            };
            if ui.button(other).ghost().small().clicked() {
                next.1 = !raw;
            }
        });
        if next != (page, raw) {
            ui.local_mut("handoff-page", || (0usize, false), |value| *value = next);
        }
    });
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::test_driver::Driver;
    use cpui::accesskit::Role;

    struct Page(Block, inline_images::Images);

    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            assets::set_current(&serde_json::Value::Null, false);
            self.1.begin(true, false, 1.);
            paint_block_sized(
                ui,
                &self.0,
                &mut Math::default(),
                &mut self.1,
                "C:/work",
                BlockStyle::Reasoning,
                CodeLine::Inside,
            );
        }
    }

    #[test]
    fn reasoning_list_heading_and_number_share_the_scaled_line() {
        let block = document::markdown("> 1. # Heading").remove(0);
        let mut d = Driver::new(Page(block, Default::default()));
        for scale in [1., 1.5] {
            d.ctx.set_system_text_scale(scale);
            d.frame();
            let bounds = |text: &str| {
                d.nodes()
                    .into_iter()
                    .find(|(_, node)| node.role() == Role::Label && node.value() == Some(text))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap()
            };
            let (number, heading) = (bounds("1."), bounds("Heading"));
            assert!((number.y0 - heading.y0).abs() < 0.65);
            assert!((number.height() - heading.height()).abs() < 0.65);
            let expected = f64::from(reasoning::TEXT_SIZE * scale * 1.38);
            assert!((heading.height() - expected).abs() < 0.65);
        }
    }

    #[test]
    fn inline_picture_is_drawn_on_the_decoder_wakeup() {
        use arco_proto::rpc::FilePreviewContent;
        use base64::{Engine, engine::general_purpose::STANDARD};
        let block = Block::InlineImage {
            path: "picture.png".into(),
            alt: String::new(),
        };
        let mut d = Driver::new(Page(block, Default::default()));
        let images = &mut d.app.1;
        let key = images.requests().pop().unwrap();
        images.finish(
            key,
            Some(FilePreviewContent::Image {
                mime_type: "image/png".into(),
                base64: STANDARD.encode(assets::APP_MARK),
                full_size: None,
            }),
        );
        let picture = images.get("C:/work", "picture.png").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = cpui::Waker::new(move || {
            let _ = tx.send(());
        });
        picture.borrow_mut().frame(Instant::now(), wake);
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        d.frame();
        d.node(Role::Button, assets::t("native.previewImage"));
    }
}
