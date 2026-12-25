use super::*;

impl Picture {
    pub(crate) fn is_still(&self) -> bool {
        match self {
            Self::History(image) => image.is_still(),
            Self::Still(_) | Self::Preview(..) => true,
            _ => false,
        }
    }

    pub(crate) fn left_out(&self) -> Option<(u64, u32)> {
        match self {
            Self::History(image) => image.left_out(),
            _ => None,
        }
    }

    /// Its width and height, once it is decoded.
    pub(crate) fn size(&self) -> Option<(u32, u32)> {
        match self {
            Self::History(image) => image.size(),
            Self::Still(bitmap)
            | Self::Preview(bitmap, _)
            | Self::Loading(_, Some(bitmap))
            | Self::File(_, Some(bitmap)) => Some(bitmap.size()),
            Self::Playing(gif, _) => Some(gif.bitmap().size()),
            _ => None,
        }
    }

    /// Its width and height as the header of an attachment gives them, before it is decoded.
    pub(crate) fn stored_size(&self) -> Option<(u32, u32)> {
        match self {
            Self::History(image) => image.stored_size(),
            _ => None,
        }
    }

    pub(crate) fn pending_decode(&self) -> bool {
        match self {
            Self::History(image) => image.pending(),
            Self::Loading(..) => true,
            _ => false,
        }
    }

    pub(crate) fn memory_usage(&self) -> usize {
        match self {
            Self::History(image) => image.memory_usage(),
            Self::Encoded { data, .. } => data.capacity(),
            Self::Preview(bitmap, scaled) => bitmap.rgba().len() + scaled.bytes(),
            Self::Still(bitmap) => {
                let (w, h) = bitmap.size();
                w as usize * h as usize * 4
            }
            Self::Playing(gif, _) => gif.memory_usage(),
            Self::Loading(pending, previous) => {
                let previous_bytes = previous.as_ref().map_or(0, |bitmap| {
                    let (w, h) = bitmap.size();
                    w as usize * h as usize * 4
                });
                pending.memory_usage().saturating_add(previous_bytes)
            }
            Self::File(_, shown) => shown.as_ref().map_or(0, |bitmap| bitmap.rgba().len()),
            Self::Invalid => 0,
        }
    }

    pub(crate) fn loading(&self) -> bool {
        if let Self::History(image) = self {
            return image.loading();
        }
        matches!(
            self,
            Self::Encoded { .. } | Self::File(_, None) | Self::Loading(_, None)
        )
    }

    /// How soon to look at a loading picture again: the decoder wakes the window when it
    /// finishes, so only a picture it turned away while busy needs to try again.
    pub(crate) fn retry(&self) -> Option<Duration> {
        if let Self::History(image) = self {
            return image.retry();
        }
        matches!(self, Self::Encoded { .. } | Self::File(..)).then_some(Duration::from_millis(50))
    }

    pub fn frame(
        &mut self,
        now: Instant,
        waker: cpui::Waker,
    ) -> Option<(Bitmap, Option<Duration>)> {
        if let Self::History(image) = self {
            return image.frame(now, waker);
        }
        if let Self::File(file, shown) = self {
            let shown = shown.clone();
            let work = image_worker::Work::File(file.clone());
            match image_worker::submit(work, waker) {
                Ok(pending) => *self = Self::Loading(pending, shown),
                Err(image_worker::Rejected::Busy(_)) => {}
                Err(image_worker::Rejected::Stopped) => {
                    *self = shown.map_or(Self::Invalid, Self::Still);
                }
            }
            return self.current_frame(now);
        }
        if matches!(self, Self::Encoded { .. }) {
            let Self::Encoded { mime, data } = std::mem::replace(self, Self::Invalid) else {
                unreachable!()
            };
            if data.len() > 32 * 1024 * 1024 {
                return None;
            }
            *self = match image_worker::submit(image_worker::Work::Decode { mime, data }, waker) {
                Ok(pending) => Self::Loading(pending, None),
                Err(image_worker::Rejected::Busy(image_worker::Work::Decode { mime, data })) => {
                    Self::Encoded { mime, data }
                }
                _ => Self::Invalid,
            };
            return None;
        }
        if let Self::Loading(pending, shown) = self {
            match pending.take() {
                image_worker::Poll::Waiting => {}
                image_worker::Poll::Ready(image) => {
                    *self = match image {
                        Some(image_worker::Decoded::Preview(bitmap)) => {
                            Self::Preview(bitmap, Box::default())
                        }
                        Some(image_worker::Decoded::Still(bitmap)) => Self::Still(bitmap),
                        Some(image_worker::Decoded::Playing(gif)) => {
                            let next = now + gif.delay().unwrap_or_default();
                            Self::Playing(gif, next)
                        }
                        // What was on show stays when nothing better came.
                        None => shown.take().map_or(Self::Invalid, Self::Still),
                    };
                }
            }
        }
        if matches!(self, Self::Playing(gif, next) if gif.delay().is_some() && now >= *next) {
            let Self::Playing(gif, next) = std::mem::replace(self, Self::Invalid) else {
                unreachable!()
            };
            let bitmap = gif.bitmap().clone();
            *self = match image_worker::submit(image_worker::Work::Advance(gif), waker) {
                Ok(pending) => Self::Loading(pending, Some(bitmap)),
                Err(image_worker::Rejected::Busy(image_worker::Work::Advance(gif))) => {
                    Self::Playing(gif, next)
                }
                _ => Self::Invalid,
            };
        }
        self.current_frame(now)
    }

    fn current_frame(&mut self, now: Instant) -> Option<(Bitmap, Option<Duration>)> {
        match self {
            Self::Preview(bitmap, _) | Self::Still(bitmap) => Some((bitmap.clone(), None)),
            Self::Playing(gif, next) => Some((
                gif.bitmap().clone(),
                gif.delay().map(|_| {
                    next.saturating_duration_since(now)
                        .max(Duration::from_millis(16))
                }),
            )),
            Self::Loading(_, Some(bitmap)) | Self::File(_, Some(bitmap)) => {
                Some((bitmap.clone(), None))
            }
            _ => None,
        }
    }
}

pub fn blocks(kind: ItemKind) -> Vec<Block> {
    prepare(kind).into_iter().map(localize).collect()
}

pub(crate) fn localize_user(
    block: PreparedBlock,
    owner: &std::sync::Arc<arco_proto::Item>,
) -> Block {
    match block {
        Block::Image(PreparedImage::Attachment(index)) => Block::Image(Rc::new(RefCell::new(
            Picture::History(history_images::HistoryImage::new(owner.clone(), index)),
        ))),
        block => localize(block),
    }
}

pub(crate) fn localize(block: PreparedBlock) -> Block {
    match block {
        Block::Markup { layout, block } => Block::Markup {
            layout,
            block: Box::new(localize(*block)),
        },
        Block::Image(PreparedImage::Attachment(_)) => {
            unreachable!("history image requires an owner")
        }
        Block::Image(PreparedImage::Owned(mime, data)) => {
            Block::Image(Rc::new(RefCell::new(Picture::Encoded { mime, data })))
        }
        Block::Paragraph(runs, size) => Block::Paragraph(runs, size),
        Block::User(text) => Block::User(text),
        Block::From(source) => Block::From(source),
        Block::Answered(rows) => Block::Answered(rows),
        Block::CodeHeader(language, text) => Block::CodeHeader(language, text),
        Block::Highlighted(runs) => Block::Highlighted(runs),
        Block::CodeFold(hidden) => Block::CodeFold(hidden),
        Block::CodeEnd => Block::CodeEnd,
        Block::Rule => Block::Rule,
        Block::TurnEnd => Block::TurnEnd,
        Block::Thought(text) => Block::Thought(text),
        Block::Table(cells, header) => Block::Table(cells, header),
        Block::Formula(text) => Block::Formula(text),
        Block::Diagram(source) => Block::Diagram(source),
        Block::InlineImage { path, alt } => Block::InlineImage { path, alt },
        Block::Tool(text) => Block::Tool(text),
        Block::Request(text) => Block::Request(text),
        Block::Note(text) => Block::Note(text),
        Block::Notice(level, text) => Block::Notice(level, text),
        Block::Live(text) => Block::Live(text),
    }
}
