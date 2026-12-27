//! The image viewer: a picture from a conversation in a lightbox fitted to the window. A click on
//! the image, the toolbar, the keyboard or Ctrl with the wheel zooms it, and dragging pans it. The
//! arrows lead through all pictures of the conversation.

use crate::{
    assets,
    document::Picture,
    inline_images::{Act, Images, Key, Opening, Preview},
};
use cpui::{Bitmap, Color, CursorIcon, Response, Shortcut, Ui};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

#[path = "image_viewer/slides.rs"]
mod slides;
pub(crate) use slides::{Slide, slides};

/// The dialog every opening site shares.
const KEY: &str = "image";
/// Space between the frame and the window's edges.
const MARGIN: f32 = 32.;
/// Space inside the frame around the toolbar and the image.
const PAD: f32 = 8.;
/// The image's corners; the frame's are this plus `PAD`, so the two curves run together.
const RADIUS: f32 = 8.;
const TOOLBAR: f32 = 44.;
const GAP: f32 = 12.;
/// The smallest viewport: a tiny image sits in its middle, and the toolbar fits below it.
const MIN_VIEW: (f32, f32) = (520., 160.);
/// The zoom levels the toolbar and the keyboard step through.
const STEPS: [f32; 13] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 1., 1.25, 1.5, 2., 3., 4., 6., 8.,
];
const MAX_ZOOM: f32 = 8.;
/// How far the pointer moves, in logical pixels, before a press on the image pans it rather
/// than clicks it.
const DRAG_SLOP: f32 = 3.;

/// The open picture and how it is zoomed and panned: reset whenever a picture opens or the
/// dialog closes.
#[derive(Default)]
pub(crate) struct Viewer {
    picture: Option<Rc<RefCell<Picture>>>,
    /// The picture itself, while `picture` is a smaller copy of it.
    whole: Option<Reading>,
    /// Width and height of the picture itself, so that the frame does not jump once it is read.
    size: Option<(u32, u32)>,
    /// The picture itself could not be read.
    failed: bool,
    copying: Option<Copying>,
    /// The zoom chosen; `None` fits the image to the window.
    zoom: Option<f32>,
    drag: Option<Drag>,
    /// Scroll offsets for the frame after a zoom, which lays the new size out.
    scroll: Option<(f32, f32)>,
    /// Focus moved into the dialog once it showed.
    focused: bool,
    scaled: crate::document::Scaled,
    /// The pictures of the conversation, and which of them shows. Empty for a single picture.
    slides: Vec<Slide>,
    at: usize,
}

enum Copying {
    Shown(Rc<RefCell<Picture>>),
    Whole(Reading),
}

/// A picture that is read because only a smaller copy of it is at hand.
struct Reading {
    key: Key,
    picture: Option<Rc<RefCell<Picture>>>,
    /// Even the largest remote read can be reduced to fit the transfer limit.
    full_size: Option<(u32, u32)>,
}

enum Progress {
    Waiting,
    Ready {
        bitmap: Bitmap,
        delay: Option<Duration>,
        original: bool,
    },
    Failed,
}

impl Reading {
    fn new(key: Key) -> Self {
        Self {
            key,
            picture: None,
            full_size: None,
        }
    }

    fn poll(&mut self, ui: &mut Ui<'_>, images: &mut Images) -> Progress {
        if self.picture.is_none() {
            match images.whole(&self.key) {
                Preview::Picture(picture) => {
                    self.full_size = images.known_size(&self.key);
                    self.picture = Some(picture);
                }
                Preview::Loading(_) => return Progress::Waiting,
                Preview::Failed(_) | Preview::Link => return Progress::Failed,
            }
        }
        decoded(ui, self.picture.as_ref().unwrap(), self.full_size)
    }
}

fn decoded(ui: &mut Ui<'_>, picture: &RefCell<Picture>, full_size: Option<(u32, u32)>) -> Progress {
    if let Some((bitmap, delay)) = picture.borrow_mut().frame(Instant::now(), ui.waker()) {
        return Progress::Ready {
            original: full_size.is_none_or(|size| size == bitmap.size()),
            bitmap,
            delay,
        };
    }
    let state = picture.borrow();
    if !state.loading() {
        return Progress::Failed;
    }
    if let Some(delay) = state.retry() {
        ui.request_repaint_after(delay);
    }
    Progress::Waiting
}

#[derive(Clone, Copy)]
struct Drag {
    from: (f32, f32),
    offset: (f32, f32),
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    /// Fit ⇄ 100%, keeping the point under the pointer, if any, in place.
    Toggle(Option<(f32, f32)>),
    Step(bool),
    Pinch(f32, (f32, f32)),
    Fit,
    /// To another picture of the conversation.
    Go(usize),
    Close,
}

/// Sizes in logical pixels of an image `size` pixels large at a zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    size: (u32, u32),
    /// The zoom that fits it to the window, never above 100%.
    fit: f32,
    zoom: f32,
    image: (f32, f32),
    /// The viewport: the image, within the window's margins and at least `MIN_VIEW`.
    view: (f32, f32),
}

pub(crate) fn copy_bitmap(ui: &mut Ui<'_>, bitmap: &Bitmap) {
    if let Some(image) = cpui::ClipboardImage::from_bitmap(bitmap) {
        ui.copy_image(image);
        ui.toast(assets::t("common.copied")).success();
    } else {
        ui.toast(assets::t("native.imageUnavailable")).danger();
    }
}

pub(crate) fn copy_label() -> &'static str {
    if assets::t("common.copy") == "复制" {
        "复制图片"
    } else {
        "Copy image"
    }
}

/// What a click on a picture in the conversation asks for, or its menu. The caller does it, since
/// what shows can be a smaller copy of what is opened or copied.
pub(crate) fn picture_act(ui: &mut Ui<'_>, target: &Response) -> Option<Act> {
    let mut act = target.clicked().then_some(Act::Open);
    ui.context_menu(target).children(|ui| {
        if assets::context_action(ui, "image", assets::t("native.previewImage"), true, false) {
            act = Some(Act::Open);
        }
        if assets::context_action(ui, "copy", copy_label(), true, false) {
            act = Some(Act::Copy);
        }
    });
    act
}

impl Viewer {
    pub(crate) fn copy_attachment(&mut self, ui: &mut Ui<'_>, picture: Picture) {
        self.copying = Some(Copying::Shown(Rc::new(RefCell::new(picture))));
        ui.request_repaint_after(Duration::ZERO);
    }

    fn poll_copy(&mut self, ui: &mut Ui<'_>, images: &mut Images) {
        let Some(copying) = &mut self.copying else {
            return;
        };
        let progress = match copying {
            Copying::Shown(picture) => decoded(ui, picture, None),
            Copying::Whole(reading) => reading.poll(ui, images),
        };
        match progress {
            Progress::Waiting => return,
            Progress::Ready {
                bitmap,
                original: true,
                ..
            } => copy_bitmap(ui, &bitmap),
            Progress::Ready { .. } | Progress::Failed => {
                ui.toast(assets::t("native.imageUnavailable")).danger();
            }
        }
        self.copying = None;
    }

    /// Shows one of the pictures of a conversation, from which the arrows lead to the others.
    pub(crate) fn open_among(&mut self, ui: &mut Ui<'_>, opening: Opening, slides: Vec<Slide>) {
        if opening.copy || slides.len() < 2 {
            return self.open(ui, opening);
        }
        let at = slides::position(&slides, &opening);
        self.open(ui, opening);
        if let Some(at) = at {
            (self.slides, self.at) = (slides, at);
        }
    }

    /// Puts another picture of the conversation in place of the one that shows.
    fn go(&mut self, to: usize, images: &Images) {
        let Some(slide) = self.slides.get(to).cloned() else {
            return;
        };
        let (picture, whole, size) = match slide {
            Slide::Shown(picture) => (Some(picture), None, None),
            // The smaller copy that the conversation shows stands in until it is read.
            Slide::Read(key) => match images.copy_of(&key) {
                Some((picture, size)) => (Some(picture), size.map(|_| Reading::new(key)), size),
                None => (None, Some(Reading::new(key)), None),
            },
        };
        *self = Self {
            picture,
            whole,
            size,
            copying: self.copying.take(),
            focused: self.focused,
            slides: std::mem::take(&mut self.slides),
            at: to,
            ..Self::default()
        };
    }

    /// The picture that the arrow keys lead to. Zoomed in they scroll instead.
    fn step_key(&self, ui: &mut Ui<'_>) -> Option<Action> {
        if self.slides.len() < 2 || self.zoom.is_some() {
            return None;
        }
        let last = self.slides.len() - 1;
        let to = if ui.take_key(cpui::Key::Left) {
            self.at.checked_sub(1)?
        } else if ui.take_key(cpui::Key::Right) {
            self.at + 1
        } else if ui.take_key(cpui::Key::Home) {
            0
        } else if ui.take_key(cpui::Key::End) {
            last
        } else {
            return None;
        };
        (to <= last && to != self.at).then_some(Action::Go(to))
    }

    /// Shows a picture fitted to the window, or copies it.
    pub(crate) fn open(&mut self, ui: &mut Ui<'_>, opening: impl Into<Opening>) {
        let Opening {
            picture,
            whole,
            copy,
            ..
        } = opening.into();
        if copy {
            self.copying = Some(match whole {
                Some((key, _)) => Copying::Whole(Reading::new(key)),
                None => Copying::Shown(picture),
            });
            ui.request_repaint_after(Duration::ZERO);
            return;
        }
        let (whole, size) = whole.unzip();
        *self = Self {
            picture: Some(picture),
            whole: whole.map(Reading::new),
            size,
            copying: self.copying.take(),
            ..Self::default()
        };
        ui.open_dialog(KEY);
    }

    #[cfg(test)]
    pub(crate) fn shows_whole(&self) -> bool {
        self.picture.is_some() && self.whole.is_none() && !self.failed
    }

    /// Puts the picture itself in place of its smaller copy.
    fn read_whole(
        &mut self,
        ui: &mut Ui<'_>,
        images: &mut Images,
    ) -> Option<(Bitmap, Option<Duration>)> {
        let reading = self.whole.as_mut()?;
        let frame = match reading.poll(ui, images) {
            Progress::Waiting => return None,
            Progress::Ready {
                bitmap,
                delay,
                original,
            } => {
                self.picture = reading.picture.take();
                self.failed = !original;
                Some((bitmap, delay))
            }
            Progress::Failed => {
                self.failed = true;
                None
            }
        };
        self.whole = None;
        self.size = None;
        self.scaled = Default::default();
        frame
    }

    pub(crate) fn show(&mut self, ui: &mut Ui<'_>, images: &mut Images) {
        self.poll_copy(ui, images);
        if !ui.is_dialog_open(KEY) {
            if self.picture.is_some() || !self.slides.is_empty() {
                *self = Self {
                    copying: self.copying.take(),
                    ..Self::default()
                };
            }
            return;
        }
        let ready = self.read_whole(ui, images);
        if self.picture.is_none() && self.slides.is_empty() {
            return;
        }
        let frame = ready.or_else(|| {
            self.picture
                .as_ref()?
                .borrow_mut()
                .frame(Instant::now(), ui.waker())
        });
        let held = self.picture.as_ref().map(|picture| picture.borrow());
        let loading = self.whole.is_some() || held.as_ref().is_some_and(|held| held.loading());
        let retry = held.as_ref().and_then(|held| held.retry());
        drop(held);
        let window = ui.window_size();
        let shown = frame.map(|(bitmap, delay)| {
            if let Some(delay) = delay {
                ui.request_repaint_after(delay);
            }
            // CPUI's renderer scale already includes the application zoom.
            let size = self.size.unwrap_or(bitmap.size());
            let geometry = measure(window, size, self.zoom, ui.scale_factor());
            (bitmap, geometry)
        });
        if let Some(retry) = retry {
            ui.request_repaint_after(retry);
        }
        let view = shown.as_ref().map_or_else(
            || MIN_VIEW.0.min(largest_view(window).0),
            |(_, geometry)| geometry.view.0,
        );
        // The picture stands on the darkened window by itself, with its controls below it.
        let page = ui.theme();
        let clear = Color::hex(0).alpha(0.);
        let mut theme = page;
        theme.surface = clear;
        theme.border = clear;
        theme.shadow = clear;
        theme.scrim = Color::hex(0x0b0c12).alpha(0.8);
        theme.radius_lg = RADIUS + PAD;
        let (close, go) = ui
            .with_theme(theme, |ui| {
                ui.dialog(KEY)
                    .title(assets::t("item.image"))
                    .compact()
                    .w(view + 2. * PAD)
                    .children(|ui| ui.with_theme(page, |ui| self.body(ui, shown.as_ref(), loading)))
            })
            .unwrap_or_default();
        if close {
            ui.close_dialog(KEY);
        } else if let Some(to) = go {
            self.go(to, images);
            ui.request_repaint_after(Duration::ZERO);
        }
        if !ui.is_dialog_open(KEY) {
            *self = Self {
                copying: self.copying.take(),
                ..Self::default()
            };
        }
    }

    /// The image over its toolbar; returns whether to close, and which picture to go to.
    fn body(
        &mut self,
        ui: &mut Ui<'_>,
        shown: Option<&(Bitmap, Geometry)>,
        loading: bool,
    ) -> (bool, Option<usize>) {
        let key = self.step_key(ui);
        let frame = ui.column().w_fill().p(PAD).gap(GAP).items_center();
        let ((close, go), frame) = frame.children_with_response(|ui| {
            let staged = match shown {
                Some((bitmap, geometry)) => Some(self.stage(ui, bitmap, *geometry)),
                None => {
                    placeholder(ui, loading);
                    None
                }
            };
            let (action, close) = self.toolbar(ui, shown, loading);
            let picked = staged.and_then(|(_, picked)| picked);
            let action = key.or(action).or(picked).or_else(|| keyboard(ui));
            match (action, shown, staged) {
                (Some(Action::Go(to)), ..) => return (close, Some(to)),
                (Some(Action::Close), ..) => return (true, None),
                (Some(action), Some((_, geometry)), Some((offset, _))) => {
                    self.apply(ui, action, *geometry, offset);
                }
                _ => {}
            }
            (close, None)
        });
        // Nothing shows where the frame ends, so beside the picture is outside.
        (close || frame.clicked(), go)
    }

    /// The controls below the image, on one dark capsule in every theme: the way to the other
    /// pictures, the zoom, and what can be done with this one. Returns what they ask for, and
    /// whether to close.
    fn toolbar(
        &mut self,
        ui: &mut Ui<'_>,
        shown: Option<&(Bitmap, Geometry)>,
        loading: bool,
    ) -> (Option<Action>, bool) {
        let mut action = None;
        let mut close = false;
        let mut theme = ui.theme();
        theme.foreground = Color::hex(0xf4f5fa);
        theme.muted_foreground = Color::hex(0xc3c6d4);
        theme.muted = theme.foreground.alpha(0.12);
        theme.radius = 9.;
        theme.radius_sm = 9.;
        theme.control_height_sm = 32.;
        let line = theme.foreground.alpha(0.16);
        ui.with_theme(theme, |ui| {
            let capsule = ui.row().h(TOOLBAR).px(7).gap(1).items_center().rounded(15);
            // It takes the clicks between its buttons, which would close the viewer otherwise.
            capsule
                .bg(Color::hex(0x1b1c24).alpha(0.96))
                .border(1, theme.foreground.alpha(0.1))
                .children_with_response(|ui| {
                    if self.slides.len() > 1 {
                        action = self.steps(ui);
                        separator(ui, line);
                    }
                    if let Some((_, geometry)) = shown {
                        action = action.or(self.zoom_controls(ui, *geometry));
                        separator(ui, line);
                    }
                    let size = match shown {
                        _ if self.failed => assets::t("native.imageUnavailable").to_owned(),
                        Some((_, geometry)) => {
                            format!("{} × {}", geometry.size.0, geometry.size.1)
                        }
                        None => String::new(),
                    };
                    // In a narrow window the controls need the room.
                    let roomy = largest_view(ui.window_size()).0 >= MIN_VIEW.0;
                    if !size.is_empty() && (roomy || self.failed) {
                        ui.row().px(8).children(|ui| {
                            let text = ui.text(size).text_size(12.);
                            text.tabular_nums(true).muted().truncate();
                        });
                    }
                    let reading = self.whole.is_some();
                    if reading || loading {
                        ui.row().w(20).justify_center().children(|ui| {
                            crate::activity::loading(ui, 13.);
                        });
                    }
                    let can_copy = !reading && !self.failed;
                    if let Some((bitmap, _)) = shown
                        && (tool(ui, "copy", assets::t("common.copy"), !can_copy)
                            || can_copy && ui.shortcut_pressed(Shortcut::command('c')))
                    {
                        self.copying = None;
                        copy_bitmap(ui, bitmap);
                    }
                    close = tool(ui, "x", assets::t("common.close"), false);
                });
        });
        (action, close)
    }

    /// `‹ 25/27 ›`
    fn steps(&self, ui: &mut Ui<'_>) -> Option<Action> {
        let count = self.slides.len();
        let mut action = None;
        let previous = assets::t("native.previousImage");
        if arrow(ui, "chevron-left", previous, self.at == 0) {
            action = Some(Action::Go(self.at - 1));
        }
        // The widest the count gets, so that the arrows stay under the pointer.
        let widest = format!("{count}/{count}");
        let font = cpui::Font::ui(ui.theme().text_size(13.)).tabular_nums();
        let width = ui.font_system().measure(font, &widest).ceil() + 10.;
        ui.text(format_args!("{}/{count}", self.at + 1))
            .text_size(13.)
            .tabular_nums(true)
            .w(width)
            .text_align(cpui::Align::Center);
        let next = assets::t("native.nextImage");
        if arrow(ui, "chevron-right", next, self.at + 1 == count) {
            action = Some(Action::Go(self.at + 1));
        }
        action
    }

    fn zoom_controls(&self, ui: &mut Ui<'_>, geometry: Geometry) -> Option<Action> {
        let mut action = None;
        let smallest = geometry.zoom <= smallest_zoom(geometry.fit) * 1.001;
        if tool(ui, "zoom-out", assets::t("native.zoomOut"), smallest) {
            action = Some(Action::Step(false));
        }
        ui.text(format!("{:.0}%", geometry.zoom * 100.))
            .text_size(13.)
            .tabular_nums(true)
            .w(46)
            .text_align(cpui::Align::Center);
        let largest = geometry.zoom >= MAX_ZOOM * 0.999;
        if tool(ui, "zoom-in", assets::t("native.zoomIn"), largest) {
            action = Some(Action::Step(true));
        }
        // The workspace file preview's toggle: it names the zoom it goes to.
        let label = if self.zoom.is_some() {
            assets::t("native.fitImage")
        } else {
            "100%"
        };
        let same = self.zoom.is_none() && geometry.fit >= 1.;
        if ui.button(label).ghost().small().disabled(same).clicked() {
            action = Some(Action::Toggle(None));
        }
        action
    }

    /// The image in its viewport, which scrolls once the image is larger. Returns the viewport's
    /// scroll offsets this frame, and the zoom a click or a pinch on it asks for.
    fn stage(
        &mut self,
        ui: &mut Ui<'_>,
        bitmap: &Bitmap,
        geometry: Geometry,
    ) -> ((f32, f32), Option<Action>) {
        let (image_w, image_h) = geometry.image;
        let (view_w, view_h) = geometry.view;
        let display = if self.picture.as_ref().is_some_and(|p| p.borrow().is_still()) {
            self.scaled.display(ui, bitmap, geometry.image)
        } else {
            bitmap
        };
        let (image, area) = ui
            .scroll()
            .both_axes()
            .size(view_w, view_h)
            .rounded(RADIUS)
            .children_with_response(|ui| {
                ui.column()
                    .size(image_w.max(view_w), image_h.max(view_h))
                    .center()
                    .children(|ui| {
                        // A picture narrower than the viewport has corners of its own.
                        let round = RADIUS.min(image_w.min(image_h) / 12.);
                        let corners = ui.column().size(image_w, image_h).rounded(round);
                        corners.overflow_hidden().children(|ui| {
                            ui.image(display)
                                .size(image_w, image_h)
                                .button(assets::t("item.image"))
                                .response()
                        })
                    })
            });
        if self.whole.is_none() && !self.failed {
            ui.context_menu(&image).children(|ui| {
                if assets::context_action(ui, "copy", copy_label(), true, false) {
                    self.copying = None;
                    copy_bitmap(ui, bitmap);
                }
            });
        }
        if !std::mem::replace(&mut self.focused, true) {
            ui.focus(&image);
        }
        let offset = match self.scroll.take() {
            Some((x, y)) => {
                ui.set_scroll_offset_x(&area, x);
                ui.set_scroll_offset(&area, y);
                (x, y)
            }
            None => (ui.scroll_offset_x(&area), ui.scroll_offset(&area)),
        };
        let pointer = ui.input().pointer;
        let scrollable = image_w > view_w || image_h > view_h;
        self.pan(ui, (&image, &area), pointer, offset, scrollable);
        let moved = self.drag.is_some_and(|drag| drag.moved);
        if !image.pressed() {
            self.drag = None;
        }
        let zoomable = self.zoom.is_some() || geometry.fit < 1.;
        if self.drag.is_some_and(|drag| drag.moved) {
            ui.set_cursor(CursorIcon::Grabbing);
        } else if image.hovered() && zoomable {
            ui.set_cursor(if self.zoom.is_some() {
                CursorIcon::ZoomOut
            } else {
                CursorIcon::ZoomIn
            });
        }
        let action = Self::zoom_action(ui, &image, &area, geometry, offset, moved, zoomable);
        let action = action.or(area.clicked().then_some(Action::Close));
        (offset, action)
    }

    fn zoom_action(
        ui: &mut Ui<'_>,
        image: &Response,
        area: &Response,
        geometry: Geometry,
        offset: (f32, f32),
        moved: bool,
        zoomable: bool,
    ) -> Option<Action> {
        let (image_w, image_h) = geometry.image;
        let (view_w, view_h) = geometry.view;
        let pointer = ui.input().pointer;
        // Points from the viewport's top left. The scroll area reports no rect of its own, so its
        // origin comes from the image, which sits centered in it when smaller and scrolls with it.
        let shown = image.rect();
        let inset = |image: f32, view: f32| ((view - image) / 2.).max(0.);
        let origin = (
            shown.x - inset(image_w, view_w) + offset.0,
            shown.y - inset(image_h, view_h) + offset.1,
        );
        let local = |(x, y): (f32, f32)| (x - origin.0, y - origin.1);
        // A pinch tells its center from the widget's rect: the image's, or the area's empty one,
        // which leaves it in window coordinates.
        let pinch = [(image, shown), (area, area.rect())].map(|(on, at)| {
            let pinch = ui.pinch_on(on)?;
            Some((
                pinch.factor,
                local((pinch.center.0 + at.x, pinch.center.1 + at.y)),
            ))
        });
        // The second click of a double click would undo the first.
        if let Some((factor, at)) = pinch[0].or(pinch[1]) {
            Some(Action::Pinch(factor, at))
        } else if image.clicked() && image.clicks() <= 1 && !moved && zoomable {
            Some(Action::Toggle(
                pointer.filter(|_| image.hovered()).map(local),
            ))
        } else {
            None
        }
    }

    /// Scrolls the viewport with the pointer while a press on the image that can scroll drags.
    fn pan(
        &mut self,
        ui: &mut Ui<'_>,
        (image, area): (&Response, &Response),
        pointer: Option<(f32, f32)>,
        offset: (f32, f32),
        scrollable: bool,
    ) {
        let Some(pointer) = pointer.filter(|_| image.pressed()) else {
            return;
        };
        if let Some(drag) = &mut self.drag {
            let (dx, dy) = (pointer.0 - drag.from.0, pointer.1 - drag.from.1);
            drag.moved |= dx.abs().max(dy.abs()) > DRAG_SLOP;
            if drag.moved {
                ui.set_scroll_offset_x(area, (drag.offset.0 - dx).max(0.));
                ui.set_scroll_offset(area, (drag.offset.1 - dy).max(0.));
            }
        } else if scrollable {
            self.drag = Some(Drag {
                from: pointer,
                offset,
                moved: false,
            });
        }
    }

    /// Takes the zoom `action` asks for, from the next frame, keeping the point it is about
    /// where it is.
    fn apply(&mut self, ui: &mut Ui<'_>, action: Action, geometry: Geometry, offset: (f32, f32)) {
        let (zoom, at) = match action {
            Action::Toggle(at) => (self.zoom.is_none().then_some(1.), at),
            Action::Step(up) => (Some(step(geometry.zoom, geometry.fit, up)), None),
            Action::Pinch(factor, at) => {
                let zoom = geometry.zoom * factor;
                (
                    Some(zoom.clamp(smallest_zoom(geometry.fit), MAX_ZOOM)),
                    Some(at),
                )
            }
            Action::Fit => (None, None),
            Action::Go(_) | Action::Close => return,
        };
        // A zoom that equals the fit is the fit, which follows the window as it is resized.
        let zoom = zoom.filter(|zoom| *zoom != geometry.fit);
        if zoom == self.zoom {
            return;
        }
        let after = measure(ui.window_size(), geometry.size, zoom, ui.scale_factor());
        let center = (geometry.view.0 / 2., geometry.view.1 / 2.);
        self.scroll = Some(anchored(geometry, after, offset, at.unwrap_or(center)));
        self.zoom = zoom;
        ui.request_repaint_after(Duration::ZERO);
    }
}

/// The zoom the keyboard asks for: + and - step, 0 fits, with or without Ctrl.
fn keyboard(ui: &Ui<'_>) -> Option<Action> {
    if pressed(
        ui,
        [
            Shortcut::new('='),
            Shortcut::new('=').shift(),
            Shortcut::new('+'),
            Shortcut::command('='),
            Shortcut::command('=').shift(),
            Shortcut::command('+'),
        ],
    ) {
        Some(Action::Step(true))
    } else if pressed(ui, [Shortcut::new('-'), Shortcut::command('-')]) {
        Some(Action::Step(false))
    } else if pressed(ui, [Shortcut::new('0'), Shortcut::command('0')]) {
        Some(Action::Fit)
    } else {
        None
    }
}

fn pressed<const N: usize>(ui: &Ui<'_>, keys: [Shortcut; N]) -> bool {
    keys.into_iter().any(|key| ui.shortcut_pressed(key))
}

/// What shows while the picture decodes, or once it cannot.
fn placeholder(ui: &mut Ui<'_>, loading: bool) {
    let light = Color::hex(0xc3c6d4);
    ui.column().w_fill().h(MIN_VIEW.1).center().children(|ui| {
        if loading {
            crate::activity::loading(ui, 20.);
        } else {
            ui.text(assets::t("native.imageUnavailable"))
                .text_sm()
                .text_color(light);
        }
    });
}

/// A toolbar icon button that can be disabled.
fn tool(ui: &mut Ui<'_>, icon: &str, label: &str, disabled: bool) -> bool {
    let icon = assets::icon_color_at(ui, icon, false, ui.theme().foreground, 17.);
    ui.button(label)
        .icon(&icon)
        .icon_size(17.)
        .icon_only()
        .ghost()
        .small()
        .tooltip(label)
        .disabled(disabled)
        .clicked()
}

/// To the next picture or back. The pointer rests on it for many of them, so no tooltip comes up,
/// which would also take the Escape that closes the viewer.
fn arrow(ui: &mut Ui<'_>, icon: &str, label: &str, disabled: bool) -> bool {
    let theme = ui.theme();
    let icon = assets::icon_color_at(ui, icon, false, theme.foreground, 18.);
    ui.row().w(32).disabled(disabled).children(|ui| {
        let draw = |ui: &mut Ui<'_>, response: &Response| {
            let hot = response.hovered() && !disabled;
            let fill = theme.muted.alpha(if hot { theme.muted.a } else { 0. });
            let button = ui.row().w_fill().h(32).center().rounded(9).bg(fill);
            button.children(|ui| {
                ui.image(&icon).size(18, 18);
            });
        };
        ui.action_row(label, None, draw).clicked()
    })
}

fn separator(ui: &mut Ui<'_>, ink: Color) {
    ui.row()
        .px(6)
        .children(|ui| ui.column().w(1).h(18).bg(ink).children(|_| {}));
}

/// The largest viewport the window has room for.
fn largest_view(window: (f32, f32)) -> (f32, f32) {
    (
        (window.0 - 2. * (MARGIN + PAD)).max(1.),
        (window.1 - 2. * (MARGIN + PAD) - TOOLBAR - GAP).max(1.),
    )
}

/// Zoom is in physical pixels. Convert to layout units only after rounding.
fn measure(window: (f32, f32), size: (u32, u32), zoom: Option<f32>, scale: f32) -> Geometry {
    let largest = largest_view(window);
    let (width, height) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let fit = ((largest.0 * scale).floor().max(1.) / width)
        .min((largest.1 * scale).floor().max(1.) / height)
        .min(1.);
    let zoom = zoom.unwrap_or(fit);
    let whole = |side: f32| (side * zoom).round().max(1.) / scale;
    let image = (whole(width), whole(height));
    let view = (
        image.0.clamp(MIN_VIEW.0.min(largest.0), largest.0),
        image.1.clamp(MIN_VIEW.1.min(largest.1), largest.1),
    );
    Geometry {
        size,
        fit,
        zoom,
        image,
        view,
    }
}

/// Zooming out stops at a quarter, or at the fit of an image larger than four windows.
fn smallest_zoom(fit: f32) -> f32 {
    fit.min(STEPS[0])
}

/// The next zoom level up or down from `zoom`.
fn step(zoom: f32, fit: f32, up: bool) -> f32 {
    let next = if up {
        STEPS.into_iter().find(|&level| level > zoom * 1.01)
    } else {
        STEPS.into_iter().rev().find(|&level| level < zoom * 0.99)
    };
    next.unwrap_or(if up { MAX_ZOOM } else { 0. })
        .clamp(smallest_zoom(fit), MAX_ZOOM)
}

/// The scroll offsets that keep the image's point under `at`, from the viewport's top left,
/// under the same place in the viewport as the image goes from `before` to `after`.
fn anchored(before: Geometry, after: Geometry, offset: (f32, f32), at: (f32, f32)) -> (f32, f32) {
    let axis = |image: (f32, f32), view: (f32, f32), offset: f32, at: f32| {
        // A smaller image is centered in the viewport.
        let inset = |image: f32, view: f32| ((view - image) / 2.).max(0.);
        let point = ((offset + at - inset(image.0, view.0)) / image.0).clamp(0., 1.);
        // The dialog grows equally on both sides of its center.
        let at = at + (view.1 - view.0) / 2.;
        let scrolled = point * image.1 + inset(image.1, view.1) - at;
        scrolled.clamp(0., (image.1 - view.1).max(0.))
    };
    (
        axis(
            (before.image.0, after.image.0),
            (before.view.0, after.view.0),
            offset.0,
            at.0,
        ),
        axis(
            (before.image.1, after.image.1),
            (before.view.1, after.view.1),
            offset.1,
            at.1,
        ),
    )
}

#[cfg(test)]
#[path = "image_viewer_tests.rs"]
mod tests;
