use super::{ComposerFrame, ContentBlock, Conversation, Key, Ui, assets};
impl Conversation {
    pub(super) fn show_attachments(&mut self, ui: &mut Ui<'_>, frame: &mut ComposerFrame) {
        if frame.attachments.len() <= frame.sent_attachments {
            return;
        }
        ui.row()
            .w_fill()
            .px(12)
            .pt(12)
            .gap(8)
            .flex_wrap()
            .children(|ui| {
                // Thumbnails are generated in order for the visible draft.
                // The hidden prefix belongs to the previous submission.
                let mut images = 0;
                for (i, attachment) in frame
                    .attachments
                    .iter()
                    .enumerate()
                    .skip(frame.sent_attachments)
                {
                    ui.key(("attachment", i), |ui| {
                        ui.row().gap(2).items_center().children(|ui| {
                            if let ContentBlock::Image {
                                mime_type,
                                data,
                                uri,
                            } = attachment
                            {
                                let bytes =
                                    data.as_deref().filter(|v| !v.is_empty()).or_else(|| {
                                        let (prefix, data) = uri.as_deref()?.split_once(',')?;
                                        (prefix.strip_prefix("data:")?.strip_suffix(";base64")?
                                            == mime_type)
                                            .then_some(data)
                                    });
                                let bitmap = self.product.composer.attachments.thumbnails.get(
                                    ui,
                                    &frame.selected,
                                    images,
                                    mime_type,
                                    bytes.unwrap_or_default(),
                                );
                                images += 1;
                                let (open, copy) =
                                    image_chip(ui, bitmap.as_ref(), images, bytes.is_some());
                                if open || copy {
                                    if let Some(data) = bytes {
                                        let picture = crate::document::Picture::Encoded {
                                            mime: mime_type.clone(),
                                            data: data.to_owned(),
                                        };
                                        if copy {
                                            self.viewer.copy_attachment(ui, picture)
                                        } else {
                                            frame.preview = Some(picture)
                                        }
                                    } else {
                                        self.report(assets::t("native.imageUnavailable").to_owned())
                                    }
                                }
                            } else {
                                attachment_label(ui, attachment);
                            }
                            if assets::button(ui, "x", assets::t("composer.removeAttachment")) {
                                frame.remove_attachment = Some(i);
                            }
                        })
                    });
                }
            });
    }

    pub(super) fn draft_editor(
        &mut self,
        ui: &mut Ui<'_>,
        frame: &mut ComposerFrame,
        max_rows: u32,
    ) -> (bool, bool) {
        let placeholder = self.draft_placeholder(&frame.selected);
        ui.column()
            .w_fill()
            .px(16)
            .pt(15)
            .pb(3)
            .min_h(if frame.switching || self.low_pane() {
                50
            } else {
                76
            })
            .children(|ui| {
                self.route_panel(ui);
                let (enter, alternate) = self.editor_enter(ui, &frame.draft);
                let mut pasted = None;
                let calls = self.draft_calls(&frame.draft);
                let offset = self.call_chip(ui, &frame.draft, &calls);
                // All editor APIs, including IME, voice and completion, use the same suffix.
                let address = (offset > 0).then(|| frame.draft.drain(..offset).collect::<String>());
                let wash = crate::completions::wash(&ui.theme());
                let mut input = ui.text_input(&mut frame.draft);
                for (range, _) in &calls {
                    if range.start >= offset {
                        input = input.highlight(range.start - offset..range.end - offset, wash);
                    }
                }
                let response = input
                    .image_paste(&mut pasted)
                    .multiline(1)
                    .max_rows(max_rows)
                    .unframed()
                    .w_fill()
                    .placeholder(&placeholder)
                    .aria_label(assets::t("native.messageLabel"))
                    .aria_description(self.told_apart())
                    .response();
                if self.product.composer.request_focus {
                    ui.focus(&response);
                    self.product.composer.request_focus = false;
                }
                self.product.composer.focused = response.focused();
                frame.draft_changed |= response.changed();
                if let Some(image) = pasted {
                    self.paste_attachment(&image, frame);
                } else if response.pasted() && !response.changed() {
                    #[cfg(windows)]
                    self.paste_files(ui, &response, frame);
                }
                #[cfg(windows)]
                self.voice_insert(ui, &response, &frame.draft);
                self.completion_ui(ui, &response, &frame.draft);
                if let Some(address) = address {
                    frame.draft.insert_str(0, &address);
                }
                let text = frame.draft.trim_start();
                let has_text = !text.is_empty();
                let side_command = has_text && crate::side_questions::command_tail(text).is_some();
                frame.send = enter && (frame.can_send || side_command);
                if frame.send && alternate && self.can_steer() {
                    frame.send_mode = Some(
                        if self.default_send_mode() == "queue" {
                            "steer"
                        } else {
                            "queue"
                        }
                        .to_owned(),
                    );
                }
                if self.calls_in_vain(&frame.draft) {
                    self.calls_off(ui, &response);
                }
                frame.composer_input = Some(response);
                (has_text, side_command)
            })
    }
    pub(super) fn paste_attachment(
        &mut self,
        image: &cpui::ClipboardImage,
        frame: &mut ComposerFrame,
    ) {
        if self.attach_pasted(image, &mut frame.attachments) {
            frame.image_added = true;
            frame.draft_changed = true;
            self.product.composer.request_focus = true;
        }
    }

    #[cfg(windows)]
    pub(super) fn paste_files(
        &mut self,
        ui: &mut Ui<'_>,
        input: &cpui::Response,
        frame: &ComposerFrame,
    ) -> bool {
        #[cfg(test)]
        let paths = super::super::COPIED_FILES
            .with_borrow_mut(Option::take)
            .unwrap_or_else(|| ui.clipboard_files());
        #[cfg(not(test))]
        let paths = ui.clipboard_files();
        if paths.is_empty() {
            return false;
        }
        if self.remote_files() {
            self.report(assets::t("composer.filesNeedDesktop").to_owned());
            return true;
        }
        // The editor owns the draft until commit_composer. Replace through
        // it so a paste is one undo step and follows the current selection.
        let hints = self.attach_paths(paths);
        if !hints.is_empty() {
            let end = frame.draft.len();
            let range = ui
                .text_selection(input)
                .map(|s| s.range())
                .unwrap_or(end..end);
            let mut text = String::new();
            if frame
                .draft
                .get(..range.start)
                .and_then(|s| s.chars().next_back())
                .is_some_and(|c| !c.is_whitespace())
            {
                text.push(' ');
            }
            let mentioned = self
                .product
                .composer
                .mentioned
                .entry(frame.selected.clone())
                .or_default();
            for path in hints {
                super::super::append_path_hint(&mut text, &path);
                mentioned.insert(path);
            }
            ui.replace_text(input, range, &text);
        }
        ui.focus(input);
        true
    }
    fn editor_enter(&mut self, ui: &mut Ui<'_>, draft: &str) -> (bool, bool) {
        // Sending an exact /btw opens the side pane even if its
        // completion is still highlighted. Prefixes keep normal completion.
        let enter_pressed = ui.input().keys.contains(&Key::Enter)
            && !ui.input().shift
            && ui.input().preedit.is_empty()
            && self.composer_owns_keys(ui);
        let side_enter = enter_pressed
            && crate::side_questions::command_tail(draft.trim_start()).is_some()
            && ui.take_key(Key::Enter);
        self.completion_keys(ui);
        let alternate = ui.input().command;
        let enter = side_enter || (enter_pressed && ui.take_key(Key::Enter));
        (enter, alternate)
    }
}
fn attachment_label(ui: &mut Ui<'_>, attachment: &ContentBlock) {
    let label = match attachment {
        ContentBlock::File { name, path } => name
            .as_deref()
            .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or(path)),
        ContentBlock::Text { text } => text,
        ContentBlock::Image { .. } => "",
    };
    let font = cpui::Font::ui(ui.theme().font_size_sm);
    let width = (ui.font_system().measure(font, label).ceil() + 1.).min(200.);
    ui.text(label).text_sm().w(width).truncate();
}

fn image_chip(
    ui: &mut Ui<'_>,
    bitmap: Option<&cpui::Bitmap>,
    images: usize,
    available: bool,
) -> (bool, bool) {
    let label = format!("{} {images}", assets::t("item.image"));
    let border = ui.theme().border;
    let target = ui
        .column()
        .size(74, 60)
        .center()
        .rounded(10)
        .border(1, border)
        .overflow_hidden()
        .children(|ui| {
            if let Some(bitmap) = bitmap {
                let (w, h) = bitmap.size();
                let scale = (70. / w as f32).min(56. / h as f32);
                ui.image(bitmap)
                    .size((w as f32 * scale).max(1.), (h as f32 * scale).max(1.))
                    .button(&label)
                    .tooltip(assets::t("native.previewImage"))
                    .response()
            } else {
                let icon = assets::icon(ui, "image", false);
                ui.button(&label).icon(&icon).ghost().small().response()
            }
        });
    let mut open = target.clicked();
    let mut copy = false;
    ui.context_menu(&target).children(|ui| {
        open |= assets::context_action(
            ui,
            "image",
            assets::t("native.previewImage"),
            available,
            false,
        );
        copy = assets::context_action(
            ui,
            "copy",
            crate::image_viewer::copy_label(),
            available,
            false,
        );
    });

    (open, copy)
}
