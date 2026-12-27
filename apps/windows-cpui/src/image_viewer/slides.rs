//! The pictures of a conversation in the order they come, for the arrows of the viewer.
use crate::{
    document::{Block, Picture},
    inline_images::{self, Key, Opening, Size, Source},
    timeline::Timeline,
};
use arco_proto::ToolStatus;
use std::{borrow::Cow, cell::RefCell, collections::HashSet, rc::Rc};

#[derive(Clone)]
pub(crate) enum Slide {
    /// Carried by a message or a step.
    Shown(Rc<RefCell<Picture>>),
    /// Read when it is its turn.
    Read(Key),
}

/// Replies name files inside the working directory by relative path. Match a tool's absolute
/// path to that name, but keep its original key for the reader.
fn identity(key: &Key) -> (&str, Cow<'_, Source>) {
    let source = match &key.source {
        Source::Tool(path) => {
            let cwd = key.cwd.strip_prefix(r"\\?\").unwrap_or(&key.cwd);
            let path = crate::tool_panel::relative_path(path, cwd);
            Cow::Owned(Source::Reply(path))
        }
        source => Cow::Borrowed(source),
    };
    (&key.cwd, source)
}

pub(super) fn position(slides: &[Slide], opening: &Opening) -> Option<usize> {
    let open = opening.key.as_ref().map(identity);
    slides.iter().position(|slide| match (slide, &open) {
        (Slide::Shown(picture), None) => Rc::ptr_eq(picture, &opening.picture),
        (Slide::Read(key), Some(open)) => identity(key) == *open,
        _ => false,
    })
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
    // Borrow the keys until all duplicates are marked, then move the slides without cloning them.
    let mut seen = HashSet::new();
    let keep: Vec<_> = found
        .iter()
        .map(|(_, slide)| match slide {
            Slide::Shown(_) => true,
            Slide::Read(key) => seen.insert(identity(key)),
        })
        .collect();
    drop(seen);
    found
        .into_iter()
        .zip(keep)
        .filter_map(|((_, slide), keep)| keep.then_some(slide))
        .collect()
}
