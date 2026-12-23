//! The image viewer: a picture from a conversation in a lightbox fitted to the window. A click on
//! the image, the toolbar, the keyboard or Ctrl with the wheel zooms it, and dragging pans it.

use crate::{
    assets,
    document::Picture,
    inline_images::{Act, Images, Key, Opening, Preview},
};
use cpui::{Bitmap, CursorIcon, Response, Shortcut, Ui};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

/// The dialog every opening site shares.
const KEY: &str = "image";
/// Space between the frame and the window's edges.
const MARGIN: f32 = 32.;
/// Space inside the frame around the toolbar and the image.
const PAD: f32 = 8.;
/// The image's corners; the frame's are this plus `PAD`, so the two curves run together.
const RADIUS: f32 = 8.;
const TOOLBAR: f32 = 28.;
const GAP: f32 = 8.;
/// The smallest viewport: a tiny image sits in its middle, and the toolbar fits above it.
const MIN_VIEW: (f32, f32) = (320., 160.);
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
}

enum Copying {
    Shown(Rc<RefCell<Picture>>),
    Whole(Reading),
}

/// A picture that is read because only a smaller copy of it is at hand.
struct Reading {
    key: Key,
    picture: Option<Rc<RefCell<Picture>>>,
}

enum Progress {
    Waiting,
    Ready(Rc<RefCell<Picture>>),
    Failed,
}

impl Reading {
    fn new(key: Key) -> Self {
        Self { key, picture: None }
    }

    fn poll(&mut self, ui: &mut Ui<'_>, images: &mut Images) -> Progress {
        if self.picture.is_none() {
            match images.whole(&self.key) {
                Preview::Picture(picture) => self.picture = Some(picture),
                Preview::Loading(_) => return Progress::Waiting,
                Preview::Failed(_) | Preview::Link => return Progress::Failed,
            }
        }
        let picture = self.picture.clone().unwrap();
        decoded(ui, &picture)
    }
}

fn decoded(ui: &mut Ui<'_>, picture: &Rc<RefCell<Picture>>) -> Progress {
    let frame = picture.borrow_mut().frame(Instant::now(), ui.waker());
    let state = picture.borrow();
    if frame.is_some() {
        return Progress::Ready(picture.clone());
    }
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

fn copy_menu(ui: &mut Ui<'_>, target: &Response, bitmap: &Bitmap) {
    ui.context_menu(target).children(|ui| {
        if assets::context_action(ui, "copy", copy_label(), true, false) {
            copy_bitmap(ui, bitmap);
        }
    });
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
            Copying::Shown(picture) => decoded(ui, picture),
            Copying::Whole(reading) => reading.poll(ui, images),
        };
        match progress {
            Progress::Waiting => return,
            Progress::Ready(picture) => {
                let frame = picture.borrow_mut().frame(Instant::now(), ui.waker());
                if let Some((bitmap, _)) = frame {
                    copy_bitmap(ui, &bitmap);
                }
            }
            Progress::Failed => {
                ui.toast(assets::t("native.imageUnavailable")).danger();
            }
        }
        self.copying = None;
    }

    /// Shows a picture fitted to the window, or copies it.
    pub(crate) fn open(&mut self, ui: &mut Ui<'_>, opening: impl Into<Opening>) {
        let Opening {
            picture,
            whole,
            copy,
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
    fn read_whole(&mut self, ui: &mut Ui<'_>, images: &mut Images) {
        let Some(reading) = &mut self.whole else {
            return;
        };
        match reading.poll(ui, images) {
            Progress::Waiting => return,
            Progress::Ready(picture) => self.picture = Some(picture),
            Progress::Failed => self.failed = true,
        }
        self.whole = None;
        self.size = None;
        self.scaled = Default::default();
    }

    pub(crate) fn show(&mut self, ui: &mut Ui<'_>, images: &mut Images) {
        self.poll_copy(ui, images);
        if !ui.is_dialog_open(KEY) {
            if self.picture.is_some() {
                *self = Self {
                    copying: self.copying.take(),
                    ..Self::default()
                };
            }
            return;
        }
        self.read_whole(ui, images);
        let Some(picture) = self.picture.clone() else {
            return;
        };
        let frame = picture.borrow_mut().frame(Instant::now(), ui.waker());
        let loading = picture.borrow().loading();
        let retry = picture.borrow().retry();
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
        let mut theme = ui.theme();
        theme.surface = assets::color(&assets::current_palette()["popover"]);
        theme.radius_lg = RADIUS + PAD;
        let close = ui.with_theme(theme, |ui| {
            ui.dialog(KEY)
                .title(assets::t("item.image"))
                .compact()
                .w(view + 2. * PAD)
                .children(|ui| self.body(ui, shown.as_ref(), loading))
        });
        if close == Some(true) {
            ui.close_dialog(KEY);
        }
        if !ui.is_dialog_open(KEY) {
            *self = Self {
                copying: self.copying.take(),
                ..Self::default()
            };
        }
    }

    /// The toolbar over the image; returns whether to close.
    fn body(&mut self, ui: &mut Ui<'_>, shown: Option<&(Bitmap, Geometry)>, loading: bool) -> bool {
        ui.column()
            .w_fill()
            .p(PAD)
            .gap(GAP)
            .items_center()
            .children(|ui| {
                let (action, close) = self.toolbar(ui, shown);
                match shown {
                    Some((bitmap, geometry)) => {
                        let (offset, picked) = self.stage(ui, bitmap, *geometry);
                        if let Some(action) = action.or(picked).or(keyboard(ui)) {
                            self.apply(ui, action, *geometry, offset);
                        }
                    }
                    None => placeholder(ui, loading),
                }
                close
            })
    }

    /// The image's size, its zoom and the controls; returns what they ask for, and whether to
    /// close.
    fn toolbar(
        &mut self,
        ui: &mut Ui<'_>,
        shown: Option<&(Bitmap, Geometry)>,
    ) -> (Option<Action>, bool) {
        let mut action = None;
        let mut close = false;
        ui.row()
            .w_fill()
            .h(TOOLBAR)
            .pl(4)
            .gap(2)
            .items_center()
            .children(|ui| {
                let size = match shown {
                    _ if self.failed => assets::t("native.imageUnavailable").to_owned(),
                    Some((_, geometry)) => format!("{} × {}", geometry.size.0, geometry.size.1),
                    None => String::new(),
                };
                let reading = self.whole.is_some();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(size).text_sm().muted().truncate();
                    if reading {
                        crate::activity::loading(ui, 13.);
                    }
                });
                if let Some((bitmap, geometry)) = shown {
                    let smallest = geometry.zoom <= smallest_zoom(geometry.fit) * 1.001;
                    if tool(ui, "zoom-out", assets::t("native.zoomOut"), smallest) {
                        action = Some(Action::Step(false));
                    }
                    ui.text(format!("{:.0}%", geometry.zoom * 100.))
                        .text_sm()
                        .muted()
                        .w(44)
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
                    if tool(ui, "copy", assets::t("common.copy"), reading)
                        || !reading && ui.shortcut_pressed(Shortcut::command('c'))
                    {
                        copy_bitmap(ui, bitmap);
                    }
                }
                close = tool(ui, "x", assets::t("common.close"), false);
            });
        (action, close)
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
        let backdrop = ui.theme().muted;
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
            .bg(backdrop)
            .children_with_response(|ui| {
                ui.column()
                    .size(image_w.max(view_w), image_h.max(view_h))
                    .center()
                    .children(|ui| {
                        ui.image(display)
                            .size(image_w, image_h)
                            .button(assets::t("item.image"))
                            .response()
                    })
            });
        if self.whole.is_none() {
            copy_menu(ui, &image, bitmap);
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
    ui.column().w_fill().h(MIN_VIEW.1).center().children(|ui| {
        if loading {
            crate::activity::loading(ui, 20.);
        } else {
            ui.text(assets::t("native.imageUnavailable"))
                .text_sm()
                .muted();
        }
    });
}

/// A toolbar icon button, as `assets::button` draws one, that can be disabled.
fn tool(ui: &mut Ui<'_>, icon: &str, label: &str, disabled: bool) -> bool {
    let icon = assets::icon(ui, icon, false);
    let mut theme = ui.theme();
    theme.font_size_sm = 14.;
    theme.muted = assets::color(&assets::current_palette()["accent"]);
    ui.with_theme(theme, |ui| {
        ui.button(label)
            .icon(&icon)
            .icon_only()
            .ghost()
            .small()
            .tooltip(label)
            .disabled(disabled)
            .clicked()
    })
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
        let at = at * view.1 / view.0;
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
