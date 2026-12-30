//! Parse once in the history pool. The owner replaces this cache on source changes.
use super::{Block, PreparedBlock};
use cpui::Ui;
use std::sync::mpsc::{self, TryRecvError};

#[derive(Default)]
pub(crate) enum DeferredMarkdown {
    #[default]
    Empty,
    Preparing(mpsc::Receiver<Vec<PreparedBlock>>),
    Ready(Vec<Block>),
}

impl DeferredMarkdown {
    pub(crate) fn blocks(&mut self, ui: &mut Ui<'_>, text: &str) -> Option<&[Block]> {
        match self {
            Self::Empty => {
                let (send, receive) = mpsc::channel();
                let wake = ui.waker();
                let source = text.to_owned();
                if crate::history_load::background(move || {
                    if send.send(crate::document::prepare_answer(&source)).is_ok() {
                        wake.wake();
                    }
                })
                .is_ok()
                {
                    *self = Self::Preparing(receive);
                } else {
                    ui.request_repaint_after(std::time::Duration::from_millis(100));
                }
                None
            }
            Self::Preparing(rx) => match rx.try_recv() {
                Ok(blocks) => {
                    *self =
                        Self::Ready(blocks.into_iter().map(crate::document::localize).collect());
                    self.blocks(ui, text)
                }
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    *self = Self::Empty;
                    ui.request_repaint();
                    None
                }
            },
            Self::Ready(blocks) => Some(blocks),
        }
    }
}
