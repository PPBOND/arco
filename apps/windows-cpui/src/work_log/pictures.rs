//! A step that made or looked at a picture. It is one row like every other step, with the picture at
//! its end, so a gallery stays out of the conversation. The folded group shows its last few.

use super::{Tools, tool_header};
use crate::{
    assets,
    document::Picture,
    inline_images::{self, Act, Images, Key, Opening, Preview, Size},
    tool_log::Tool,
    work_header::Header,
};
use arco_proto::ToolStatus;
use cpui::Ui;
use std::{cell::RefCell, rc::Rc};

/// How many pictures a group shows beside its summary.
const SHOWN: usize = 3;
/// The room a thumbnail takes at the end of a row.
const TILE: f32 = 44.;
/// How many of its steps it looks through for them. A file can be gone.
const LOOK: usize = 12;

enum Thumb {
    Picture(Rc<RefCell<Picture>>, Option<Key>),
    Loading,
    Missing(String, Option<Key>),
}

impl Thumb {
    fn opening(self, images: &Images, act: Act) -> Option<Opening> {
        match self {
            Self::Picture(picture, Some(key)) => Some(images.opening(&key, picture, act)),
            Self::Picture(picture, None) => Some(Opening {
                copy: act == Act::Copy,
                ..picture.into()
            }),
            _ => None,
        }
    }
}

impl Tools<'_> {
    fn thumb(&self, tool: &Tool, ordinal: u64, images: &mut Images) -> Thumb {
        if let Some(picture) = &tool.picture {
            return Thumb::Picture(picture.clone(), None);
        }
        let Some(source) = inline_images::tool_source(&tool.call, self.selected, ordinal) else {
            return Thumb::Missing(String::new(), None);
        };
        let key = Key {
            cwd: self.cwd.to_owned(),
            source,
            size: Size::Thumbnail,
        };
        match images.look(&key) {
            Preview::Picture(picture) => Thumb::Picture(picture, Some(key)),
            Preview::Loading(_) => Thumb::Loading,
            Preview::Failed(reason) => Thumb::Missing(reason, Some(key)),
            Preview::Link => Thumb::Missing(String::new(), None),
        }
    }

    /// The last pictures of the group that starts at `start`, and how many more it has.
    pub(crate) fn group_pictures(
        &self,
        ui: &mut Ui<'_>,
        start: u64,
        total: usize,
        projection: &crate::work_projection::Projection,
        images: &mut Images,
    ) -> Option<Opening> {
        let mut shown = Vec::with_capacity(SHOWN);
        let mut missing = 0;
        for ordinal in projection.pictures(start).take(LOOK) {
            let Some(tool) = self
                .at(ordinal)
                .and_then(|(at, _)| self.tools.get(&self.rows[at].1))
            else {
                continue;
            };
            match self.thumb(tool, ordinal, images) {
                Thumb::Missing(..) => missing += 1,
                thumb => shown.push((ordinal, thumb, name(tool))),
            }
            if shown.len() == SHOWN {
                break;
            }
        }
        let more = total.saturating_sub(missing + shown.len());
        let mut opened = None;
        ui.row().gap(4).items_center().children(|ui| {
            for (ordinal, thumb, name) in shown.into_iter().rev() {
                ui.key(ordinal, |ui| match &thumb {
                    Thumb::Picture(picture, _) => {
                        if let Some(act) = inline_images::thumbnail(ui, picture, &name) {
                            opened = thumb.opening(images, act);
                        }
                    }
                    _ => inline_images::blank_tile(ui),
                });
            }
            if more > 0 {
                ui.text(format!("+{more}"))
                    .text_size(12.)
                    .tabular_nums(true)
                    .muted();
            }
        });
        opened
    }

    pub(super) fn picture_step(
        &self,
        ui: &mut Ui<'_>,
        tool: &Tool,
        ordinal: u64,
        (running, step): (bool, bool),
        images: &mut Images,
    ) -> Option<Opening> {
        let caption = caption(ui, tool, running);
        let failed = tool.call.status == ToolStatus::Failed;
        let path = tool.call.locations.first().map(|at| at.path.as_str());
        let header = Header {
            hint: path,
            name: &caption,
            icon: step.then(|| {
                (
                    "image",
                    tool_header::icon_ink(ui, tool.call.status, running),
                )
            }),
            expanded: None,
            clock: tool.clock.as_deref(),
        };
        let label = |ui: &mut Ui<'_>, ink| tool_header::caption_label(ui, &caption, failed, ink);
        let status = |ui: &mut Ui<'_>| {
            tool_header::status(ui, tool.call.status, tool.duration.as_deref());
        };
        let after = tool_header::status_room(tool);
        if tool.call.status != ToolStatus::Completed {
            header.show(ui, after, label, status);
            return None;
        }
        let thumb = self.thumb(tool, ordinal, images);
        match &thumb {
            Thumb::Picture(picture, _) => {
                let row = header.action(ui, after + TILE, label, |ui| {
                    status(ui);
                    inline_images::still_thumbnail(ui, picture);
                });
                let act = crate::image_viewer::picture_act(ui, &row)?;
                thumb.opening(images, act)
            }
            Thumb::Loading => {
                header.show(ui, after + TILE, label, |ui| {
                    status(ui);
                    inline_images::blank_tile(ui);
                });
                None
            }
            Thumb::Missing(reason, key) => {
                let mut retry = false;
                header.show(ui, 180., label, |ui| {
                    retry = missing(ui, reason, key.is_some())
                });
                if retry && let Some(key) = key {
                    images.retry(key);
                    ui.request_repaint_after(std::time::Duration::ZERO);
                }
                None
            }
        }
    }
}

/// The file's own name. A generated file is named after its ID, which says nothing.
fn name(tool: &Tool) -> String {
    let path = tool.call.locations.first().map(|at| at.path.as_str());
    path.filter(|_| !generated(tool)).map_or_else(
        || assets::t("item.image").to_owned(),
        |path| crate::document::image_name(path).to_owned(),
    )
}

fn generated(tool: &Tool) -> bool {
    tool.call.name.as_deref() == Some("imageGeneration")
}

/// Generating an image can take minutes, so its row counts the time.
fn caption(ui: &mut Ui<'_>, tool: &Tool, running: bool) -> String {
    if !generated(tool) {
        return format!("{} {}", assets::t("item.viewedImage"), name(tool));
    }
    if !running {
        return assets::t("item.generatedImage").to_owned();
    }
    ui.request_repaint_after(std::time::Duration::from_secs(1));
    let label = assets::t("item.generatingImage");
    let elapsed = tool
        .started
        .and_then(|at| u64::try_from(crate::wall_time::now_ms().checked_sub(at)?).ok())
        .filter(|ms| (1_000..86_400_000).contains(ms));
    match elapsed {
        Some(ms) => {
            let time = crate::history_actions::format_duration(ms / 1000 * 1000);
            format!("{label} · {time}")
        }
        None => label.to_owned(),
    }
}

/// Tells that there is no picture. Returns whether to look for it again.
fn missing(ui: &mut Ui<'_>, reason: &str, retry: bool) -> bool {
    let unavailable = assets::t("native.imageUnavailable");
    let reason = if reason.is_empty() {
        unavailable
    } else {
        reason
    };
    ui.text(unavailable).text_size(11.5).muted().tooltip(reason);
    retry
        && ui
            .button(assets::t("common.retry"))
            .small()
            .ghost()
            .clicked()
}
