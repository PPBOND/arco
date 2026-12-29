use super::*;

pub fn svg_bitmap(source: &str, width: u32, height: u32) -> Option<Bitmap> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 16 * 1024 * 1024 {
        return None;
    }
    let tree = resvg::usvg::Tree::from_str(source, &resvg::usvg::Options::default()).ok()?;
    let mut pixels = resvg::tiny_skia::Pixmap::new(width, height)?;
    let transform = resvg::tiny_skia::Transform::from_scale(
        width as f32 / tree.size().width(),
        height as f32 / tree.size().height(),
    );
    if source.contains("<image") {
        // The Antigravity badge is a single PNG, optionally inside the sidebar's
        // inset group. Keep usvg's sizing and the original bicubic sampling.
        use resvg::{
            tiny_skia as sk,
            usvg::{ImageKind, Node},
        };
        let mut nodes = tree.root().children();
        while let [Node::Group(group)] = nodes {
            nodes = group.children();
        }
        let [Node::Image(image)] = nodes else {
            return None;
        };
        let ImageKind::PNG(bytes) = image.kind() else {
            return None;
        };
        let png = sk::Pixmap::decode_png(bytes).ok()?;
        let paint = sk::Paint {
            shader: sk::Pattern::new(
                png.as_ref(),
                sk::SpreadMode::Pad,
                sk::FilterQuality::Bicubic,
                1.,
                sk::Transform::identity(),
            ),
            ..Default::default()
        };
        let rect = sk::Rect::from_xywh(0., 0., png.width() as f32, png.height() as f32)?;
        pixels.fill_rect(
            rect,
            &paint,
            transform.pre_concat(image.abs_transform()),
            None,
        );
    } else {
        resvg::render(&tree, transform, &mut pixels.as_mut());
    }
    Bitmap::from_rgba(width, height, straight_rgba(pixels))
}

pub(crate) fn straight_rgba(pixels: resvg::tiny_skia::Pixmap) -> Vec<u8> {
    let mut data = pixels.take();
    for pixel in data.as_chunks_mut::<4>().0 {
        if let Some(alpha) = std::num::NonZeroU32::new(u32::from(pixel[3])) {
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
    data
}

/// Draw the multicolor app mark without SVG tinting or per-frame PNG decoding.
pub(crate) fn arco_mark(ui: &mut Ui<'_>, size: f32) {
    thread_local! {
        static MARK: Bitmap = Bitmap::from_png(APP_MARK).expect("bundled app icon");
    }
    MARK.with(|icon| {
        ui.image(icon).size(size, size);
    });
}

/// A project: a folder in two tones of the accent color. No conversation has a mark like it.
pub(crate) fn project_folder(ui: &mut Ui<'_>, size: f32) {
    folder(ui, "project-folder", size);
}

/// The folder of a project whose conversations show below it.
pub(crate) fn open_project_folder(ui: &mut Ui<'_>, size: f32) {
    folder(ui, "project-folder-open", size);
}

fn folder(ui: &mut Ui<'_>, name: &str, size: f32) {
    let theme = ui.theme();
    // Its larger part is translucent, which a dark surface would swallow without more light.
    let ink = if theme.is_dark() {
        theme.accent.mix(theme.foreground, 0.2)
    } else {
        theme.accent.mix(theme.background, 0.1)
    };
    let icon = icon_color_at(ui, name, false, ink, size);
    ui.image(&icon).size(size, size);
}

pub fn icon(ui: &Ui<'_>, name: &str, agent: bool) -> Bitmap {
    icon_color(ui, name, agent, ui.theme().muted_foreground)
}

pub fn icon_color(ui: &Ui<'_>, name: &str, agent: bool, color: Color) -> Bitmap {
    icon_color_at(ui, name, agent, color, 20.)
}

pub fn icon_color_at(ui: &Ui<'_>, name: &str, agent: bool, color: Color, size: f32) -> Bitmap {
    let kind = if agent { IconKind::Agent } else { IconKind::Ui };
    cached_icon(ui, name, kind, color, size)
}

/// Render each category tile once per scale with the same bundled glyphs
/// and bitmap cache as the rest of the application.
pub(crate) fn settings_icon(ui: &Ui<'_>, name: &str, tint: u32, size: f32) -> Bitmap {
    cached_icon(ui, name, IconKind::Settings, Color::hex(tint), size)
}

pub(crate) fn usage_icon(ui: &Ui<'_>) -> Bitmap {
    thread_local! { static CHART: FooterIcon = const {RefCell::new(None)}; }
    footer_icon(ui, &CHART, "usage-chart")
}

pub(crate) fn speed_icon(ui: &Ui<'_>) -> Bitmap {
    thread_local! { static SPEED: FooterIcon = const {RefCell::new(None)}; }
    footer_icon(ui, &SPEED, "output-speed")
}

pub(super) fn footer_icon(
    ui: &Ui<'_>,
    cache: &'static std::thread::LocalKey<FooterIcon>,
    name: &str,
) -> Bitmap {
    let color = ui.theme().muted_foreground;
    let key = [color.r, color.g, color.b, color.a, ui.scale_factor()].map(f32::to_bits);
    cache.with_borrow_mut(|slot| {
        if let Some((last, image)) = slot
            && *last == key
        {
            return image.clone();
        }
        let image = icon_color_at(ui, name, false, color, 16.);
        *slot = Some((key, image.clone()));
        image
    })
}

pub fn sidebar_agent_icon(ui: &Ui<'_>, name: &str) -> Bitmap {
    cached_icon(
        ui,
        name,
        IconKind::SidebarAgent,
        ui.theme().muted_foreground,
        16.,
    )
}

pub(super) fn settings_tile(source: &str, rgba: [u8; 4]) -> String {
    let glyph = source.replace("currentColor", "white").replacen(
        "<svg ",
        r#"<svg x="3.5" y="3.5" width="17" height="17" "#,
        1,
    );
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
        <linearGradient id="shine" x2="0" y2="1">
        <stop stop-color="white" stop-opacity=".19"/>
        <stop offset="1" stop-color="white" stop-opacity="0"/>
        </linearGradient>
        <rect width="24" height="24" rx="6" fill="#{:02x}{:02x}{:02x}"/>
        <rect width="24" height="24" rx="6" fill="url(#shine)"/>
        {glyph}</svg>"##,
        rgba[0], rgba[1], rgba[2]
    )
}

pub(super) fn cached_icon(
    ui: &Ui<'_>,
    name: &str,
    kind: IconKind,
    color: Color,
    size: f32,
) -> Bitmap {
    let name = if matches!(kind, IconKind::Agent | IconKind::SidebarAgent) {
        arco_proto::harness_of(name)
    } else {
        name
    };
    // CPUI's scale factor already includes the interface zoom.
    let variant = icon_variant(ui.scale_factor(), ui.theme().is_dark(), kind, color, size);
    ICONS.with_borrow_mut(|cache| {
        if let Some(image) = cache.lookup(name, variant) {
            return image;
        }
        let key = (name.to_owned(), variant);
        let image = raster_icon(&key);
        cache.insert(key, image.clone());
        image
    })
}

impl IconCache {
    pub(super) fn lookup(&mut self, name: &str, variant: IconVariant) -> Option<Bitmap> {
        let (_, bitmap, used) = self
            .names
            .get_mut(name)?
            .iter_mut()
            .find(|e| e.0 == variant)?;
        self.clock += 1;
        *used = self.clock;
        Some(bitmap.clone())
    }

    pub(super) fn contains(&self, key: &IconKey) -> bool {
        self.names
            .get(&key.0)
            .is_some_and(|variants| variants.iter().any(|e| e.0 == key.1))
    }

    pub(super) fn insert(&mut self, (name, variant): IconKey, image: Bitmap) {
        if self.len == ICON_CAPACITY {
            // Scan only on overflow. Retain the most recently used tiles.
            let oldest = self.names.values().flatten().map(|e| e.2).min().unwrap();
            self.names.retain(|_, entries| {
                entries.retain(|e| e.2 != oldest);
                !entries.is_empty()
            });
            self.len -= 1;
        }
        self.clock += 1;
        self.names
            .entry(name)
            .or_default()
            .push((variant, image, self.clock));
        self.len += 1;
    }
}

pub(super) fn icon_key(
    scale: f32,
    dark: bool,
    name: &str,
    kind: IconKind,
    color: Color,
    size: f32,
) -> IconKey {
    (
        name.to_owned(),
        icon_variant(scale, dark, kind, color, size),
    )
}

pub(super) fn icon_variant(
    scale: f32,
    dark: bool,
    kind: IconKind,
    color: Color,
    size: f32,
) -> IconVariant {
    let resolution = (size * scale).ceil().max(size) as u32;
    let rgba = [color.r, color.g, color.b, color.a].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
    (resolution, dark, kind, rgba)
}

pub(super) fn raster_icon(key: &IconKey) -> Bitmap {
    let (ref name, (resolution, dark, kind, rgba)) = *key;
    let name = name.as_str();
    let source = if matches!(kind, IconKind::Agent | IconKind::SidebarAgent) {
        product()["agents"][name][if dark { "dark" } else { "light" }].as_str()
    } else if name == "composer-stop" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="2" y="2" width="12" height="12" rx="2.5" fill="currentColor"/></svg>"#,
        )
    } else if name == "composer-send" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path d="M10 17V3M3.75 9.25 10 3l6.25 6.25" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
        )
    } else if name == "device-android" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M2 17a10 10 0 0 1 20 0z"/><path d="m6 5 2 3.5m10-3.5-2 3.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="7.6" cy="13" r="1.15" fill="white"/><circle cx="16.4" cy="13" r="1.15" fill="white"/></svg>"#,
        )
    } else if name == "device-ios" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><rect x="5.5" y="2" width="13" height="20" rx="3.5"/><path d="M10.6 5h2.8M10 19h4"/></svg>"#,
        )
    } else if name == "device-windows" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M3 3h8.25v8.25H3zm9.75 0H21v8.25h-8.25zM3 12.75h8.25V21H3zm9.75 0H21V21h-8.25z"/></svg>"#,
        )
    } else if name == "device-laptop" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="4.5" width="16" height="12.5" rx="1.8"/><path d="M4 17l-2.5 2c0 .8.7 1.2 1.5 1.2h18c.8 0 1.5-.4 1.5-1.2L20 17"/></svg>"#,
        )
    } else if name == "device-link" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><path d="M9 7H7a5 5 0 0 0 0 10h2M15 7h2a5 5 0 0 1 0 10h-2M8 12h8"/></svg>"#,
        )
    } else if name == "device-clipboard" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><path d="M8 4H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2h-2"/><rect x="8" y="2" width="8" height="5" rx="2"/></svg>"#,
        )
    } else if name == "qr-code" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 13v4h4v4h4M21 13v3M14 19v3"/></svg>"#,
        )
    } else if name == "output-speed" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><path d="M4 19a10 10 0 1 1 16 0H4Z" stroke-linejoin="round"/><path d="M12 5v1.5M5.8 9l1.3.8M12 14l5-5"/><circle cx="12" cy="14" r="1" fill="currentColor"/></svg>"#,
        )
    } else if name == "usage-chart" {
        Some(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M3 4v14a2 2 0 0 0 2 2h16M8 15v-4m5 4V4m5 11V8"/></svg>"#,
        )
    } else if name == "project-folder" {
        Some(include_str!("../../assets/project-folder.svg"))
    } else if name == "project-folder-open" {
        Some(include_str!("../../assets/project-folder-open.svg"))
    } else {
        product()["icons"][name].as_str()
    };
    let source = source.unwrap_or_else(|| product()["icons"]["bot"].as_str().unwrap());
    let source = if kind == IconKind::Settings {
        settings_tile(source, rgba)
    } else {
        source.replace(
            "currentColor",
            &format!(
                "#{:02x}{:02x}{:02x}{:02x}",
                rgba[0], rgba[1], rgba[2], rgba[3]
            ),
        )
    };
    // Keep the sidebar's 16 px slot so the 12 px mark does not shift the title.
    let source = if kind == IconKind::SidebarAgent {
        let icon = source.replacen("<svg ", r#"<svg x="2" y="2" width="12" height="12" "#, 1);
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">{icon}</svg>"#)
    } else {
        source
    };
    svg_bitmap(&source, resolution, resolution).expect("bundled icon")
}

/// Prepare the neighboring pages' SVGs while the first page is visible.
/// Paint never waits on a worker. An immediate click uses the same synchronous
/// miss path, and a late result cannot replace a bitmap already in use.
pub(crate) fn warm_settings_icons<'a>(
    ui: &mut Ui<'_>,
    titles: impl Iterator<Item = (&'a str, u32)>,
    glyphs: &[&str],
) {
    use std::sync::mpsc::TryRecvError;
    let theme = ui.theme();
    let scale = ui.scale_factor();
    let dark = theme.is_dark();
    let ink = theme.muted_foreground.mix(theme.accent, 0.32);
    let stamp = (
        scale.to_bits(),
        dark,
        [ink.r, ink.g, ink.b].map(f32::to_bits),
    );
    ui.local_mut(
        ("settings-icons", stamp),
        || {
            let keys: Vec<_> = ICONS.with_borrow(|cache| {
                titles
                    .map(|(name, tint)| {
                        icon_key(scale, dark, name, IconKind::Settings, Color::hex(tint), 34.)
                    })
                    .chain(
                        glyphs
                            .iter()
                            .map(|name| icon_key(scale, dark, name, IconKind::Ui, ink, 17.)),
                    )
                    .chain(
                        ["sun", "moon", "monitor", "file-up", "plus"]
                            .into_iter()
                            .map(|name| {
                                icon_key(scale, dark, name, IconKind::Ui, theme.foreground, 14.)
                            }),
                    )
                    .filter(|key| !cache.contains(key))
                    .take(ICON_CAPACITY - cache.len)
                    .collect()
            });
            rasterize_settings(keys)
        },
        |pending| {
            while let Some(rx) = pending {
                match rx.try_recv() {
                    Ok((key, image)) => ICONS.with_borrow_mut(|cache| {
                        if cache.len < ICON_CAPACITY && !cache.contains(&key) {
                            cache.insert(key, image);
                        }
                    }),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => *pending = None,
                }
            }
        },
    );
}

fn rasterize_settings(keys: Vec<IconKey>) -> Option<std::sync::mpsc::Receiver<(IconKey, Bitmap)>> {
    if keys.is_empty() {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    crate::history_load::try_background(move || {
        for key in keys {
            let image = raster_icon(&key);
            if tx.send((key, image)).is_err() {
                break;
            }
        }
    })
    .ok()?;
    Some(rx)
}

/// The bundled icon name of a file's type: by its whole name, such as `Dockerfile`, else by its
/// extension, else the plain file. On a light page an icon too pale for it is swapped for its
/// darker twin.
pub fn file_icon_name(path: &str, dark: bool) -> &'static str {
    let icons = &product()["fileIcons"];
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let folded;
    let file = if file.chars().any(char::is_uppercase) {
        folded = file.to_lowercase();
        folded.as_str()
    } else {
        file
    };
    let extension = file.rsplit_once('.').map(|(_, extension)| extension);
    let name = icons["names"][file]
        .as_str()
        .or_else(|| extension.and_then(|extension| icons["extensions"][extension].as_str()))
        .or_else(|| icons["file"].as_str())
        .unwrap_or("file");
    if dark {
        return name;
    }
    icons["light"][name].as_str().unwrap_or(name)
}

/// A file type's icon in its own colours, `size` pixels square with `gap` clear pixels after it,
/// so it can sit in a line of text; each size is rendered once.
pub fn file_icon(ui: &Ui<'_>, path: &str, size: f32, gap: f32) -> Option<Bitmap> {
    type Key = (&'static str, u32, u32);
    thread_local! {static CACHE: RefCell<HashMap<Key, Option<Bitmap>>> = RefCell::new(HashMap::new());}
    let name = file_icon_name(path, ui.theme().is_dark());
    let scale = ui.scale_factor();
    let height = (size * scale).ceil().max(size) as u32;
    let width = ((size + gap) * scale).ceil().max(size + gap) as u32;
    CACHE.with_borrow_mut(|cache| {
        cache
            .entry((name, width, height))
            .or_insert_with(|| {
                let source = product()["fileIcons"]["icons"][name].as_str()?;
                let icon = source.replacen("<svg ", &format!(r#"<svg width="{size}" height="{size}" "#), 1);
                let line = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {} {size}">{icon}</svg>"#,
                    size + gap
                );
                svg_bitmap(&line, width, height)
            })
            .clone()
    })
}
