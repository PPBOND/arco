//! The window shows the local core or one paired computer, each with the same views. Global
//! widget keys carry the shown computer's scope, so a list position, a caret or a panel never
//! carries over from one computer to another when the window switches between them. In a split
//! window each conversation has a scope of its own within that.
use cpui::Ui;
use std::{cell::Cell, hash::Hash};

thread_local! {
    static SCOPE: Cell<u64> = const { Cell::new(0) };
    static VIEW: Cell<u64> = const { Cell::new(0) };
}

pub(crate) fn scope() -> u64 {
    SCOPE.get()
}

/// The scope of the shown computer, for what the window has once, such as a dialog.
pub(crate) fn view() -> u64 {
    VIEW.get()
}

/// Renders `f` with the global keys of the view scoped by `scope`. The local view uses 0.
pub(crate) fn within<R>(scope: u64, f: impl FnOnce() -> R) -> R {
    let previous = VIEW.replace(scope);
    let result = within_pane(scope, f);
    VIEW.set(previous);
    result
}

/// Renders one conversation of the view with global keys of its own.
pub(crate) fn within_pane<R>(scope: u64, f: impl FnOnce() -> R) -> R {
    let previous = SCOPE.replace(scope);
    let result = f();
    SCOPE.set(previous);
    result
}

pub(crate) trait ScopedKey<'a> {
    /// [`Ui::global_key`] within the scope of the view being rendered.
    fn scoped_key<R>(&mut self, key: impl Hash, f: impl FnOnce(&mut Ui<'a>) -> R) -> R;
}

impl<'a> ScopedKey<'a> for Ui<'a> {
    fn scoped_key<R>(&mut self, key: impl Hash, f: impl FnOnce(&mut Ui<'a>) -> R) -> R {
        let scope = SCOPE.get();
        self.global_key((scope, key), f)
    }
}
