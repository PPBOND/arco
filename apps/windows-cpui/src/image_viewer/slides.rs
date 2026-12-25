//! The pictures of a conversation in the order they come, for the arrows of the viewer.
use crate::{
    document::{Block, Picture},
    inline_images::{self, Key, Opening, Size, Source},
    timeline::Timeline,
};
use arco_proto::ToolStatus;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone)]
pub(crate) enum Slide {
    /// Carried by a message or a step.
    Shown(Rc<RefCell<Picture>>),
    /// Read when it is its turn.
    Read(Key),
}

/// A file that a step made and the reply shows again is one picture.
fn same(a: &Source, b: &Source) -> bool {
    match (a, b) {
        (Source::Tool(a) | Source::Reply(a), Source::Tool(b) | Source::Reply(b)) => a == b,
        _ => a == b,
    }
}

impl Slide {
    /// Whether this is the picture that `opening` opens.
    pub(super) fn shows(&self, opening: &Opening) -> bool {
        match (self, &opening.key) {
            (Self::Shown(picture), None) => Rc::ptr_eq(picture, &opening.picture),
            (Self::Read(key), Some(open)) => key.cwd == open.cwd && same(&key.source, &open.source),
            _ => false,
        }
    }
}

/// The pictures of the pages that are loaded.
pub(crate) fn slides(timeline: &Timeline, thread: &str, cwd: &str) -> Vec<Slide> {
    let read = |cwd: &str, source| {
        Slide::Read(Key {
            cwd: cwd.to_owned(),
            source,
            size: Size::Whole,
        })
    };
    let mut found = Vec::new();
    for row in &timeline.rows {
        let slide = match row.block.content() {
            Block::Image(picture) => match picture.borrow().left_out() {
                Some((ordinal, index)) => {
                    let thread = thread.to_owned();
                    read(
                        "",
                        Source::Embedded {
                            thread,
                            ordinal,
                            index,
                        },
                    )
                }
                None => Slide::Shown(picture.clone()),
            },
            Block::InlineImage { path, .. } => match inline_images::local_path(cwd, path) {
                Some(path) => read(cwd, Source::Reply(path)),
                None => continue,
            },
            _ => continue,
        };
        found.push(((row.ordinal, row.part), slide));
    }
    for (ordinal, id) in &timeline.tool_rows {
        let Some(tool) = timeline.tools.get(id) else {
            continue;
        };
        let made = tool.call.status == ToolStatus::Completed;
        if !made || !inline_images::is_image_tool(&tool.call) {
            continue;
        }
        let slide = match &tool.picture {
            Some(picture) => Slide::Shown(picture.clone()),
            None => match inline_images::tool_source(&tool.call, thread, *ordinal) {
                Some(source) => read(cwd, source),
                None => continue,
            },
        };
        found.push(((*ordinal, 0), slide));
    }
    found.sort_by_key(|(at, _)| *at);
    let mut slides: Vec<Slide> = Vec::with_capacity(found.len());
    for (_, slide) in found {
        let again = |other: &Slide| match (&slide, other) {
            (Slide::Read(a), Slide::Read(b)) => a.cwd == b.cwd && same(&a.source, &b.source),
            _ => false,
        };
        if !slides.iter().any(again) {
            slides.push(slide);
        }
    }
    slides
}
