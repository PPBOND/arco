//! How many children a conversation has, as the user set it. One that has enough hears which of them
//! it can go on with or put away, so that it need not ask first.
use super::super::{Arc, Core, Result, bad_request, internal};
use super::{Child, Start, archive::named};
use arco_proto::rpc::ChildLimits;

/// Children named in one refusal.
const NAMED: usize = 20;

fn too_many_at_work<'a>(limit: u32, working: impl Iterator<Item = &'a Child>) -> String {
    let mut text = format!(
        "{limit} child sessions of this conversation are at work, as many as the user allows. Wait until one ends, or stop one that is not needed:"
    );
    for child in working.take(NAMED) {
        text.push_str(&format!(
            "\n- {} ({})",
            named(&child.summary),
            child.state()
        ));
    }
    text
}

fn too_many_open(core: &Core, limit: u32, children: Vec<(Child, Option<String>)>) -> String {
    let mut text = format!(
        "This conversation has as many child sessions as the user allows, which is {limit}. Go on with one that is done through arco_message_child, put some away with arco_archive_children, or name in `replaces` those that the new one takes the place of:"
    );
    for (child, why) in children {
        let about = match why {
            Some(why) => format!("stays: {why}"),
            None if child.has_unread(core) => "done, with a reply to read".into(),
            None => "done".into(),
        };
        let context = child
            .context(core)
            .map(|usage| format!("context {usage}, "))
            .unwrap_or_default();
        text.push_str(&format!(
            "\n- {} ({}, {context}{about})",
            named(&child.summary),
            child.summary.agent_id
        ));
    }
    text
}

impl Core {
    /// How far the children of a conversation can go. Callers may hold a timeline. Whoever writes the
    /// state file can wait for one, so this must never wait for that file. It takes no lock at all:
    /// the settings are swapped as a whole.
    pub(crate) fn child_limits(&self) -> ChildLimits {
        self.home.settings_snapshot().child_limits
    }

    /// Whether a child may start now, in the place of these others if there are any.
    pub(super) async fn admit_child(
        self: &Arc<Self>,
        start: &Arc<Start>,
        replaces: &[String],
    ) -> Result<()> {
        let limits = self.child_limits();
        if limits.working == 0 && limits.open == 0 {
            return Ok(());
        }
        let mut children = self.children_of(start.parent()).await?;
        // One that starts can have its session already, but it is only one.
        let before = self.child_tools.starts.before(start);
        if !before.is_empty() {
            children.retain(|child| child.call().is_none_or(|call| !before.contains(call)));
        }
        let working = children.iter().filter(|child| child.works());
        if limits.working != 0
            && ChildLimits::reached(limits.working, working.clone().count() + before.len())
        {
            return Err(bad_request(too_many_at_work(limits.working, working)));
        }
        if limits.open == 0 {
            return Ok(());
        }
        children.retain(|child| !child.summary.archived);
        let mut open = children.len() + before.len();
        if !ChildLimits::reached(limits.open, open) {
            return Ok(());
        }
        // Checking background work can visit other sessions. Try only the replacements first.
        let mut checked = std::collections::HashMap::new();
        if !replaces.is_empty() {
            for (index, child) in children.iter().enumerate() {
                if replaces.contains(&child.summary.id) {
                    let why = child.stays(self);
                    open -= usize::from(why.is_none());
                    if !ChildLimits::reached(limits.open, open) {
                        return Ok(());
                    }
                    checked.insert(index, why);
                }
            }
        }
        let mut done = Vec::new();
        let mut kept = Vec::new();
        for (index, child) in children.into_iter().enumerate() {
            if done.len() == NAMED {
                break;
            }
            let why = checked.remove(&index).unwrap_or_else(|| child.stays(self));
            let lines = if why.is_some() { &mut kept } else { &mut done };
            if lines.len() < NAMED {
                lines.push((child, why));
            }
        }
        // Name children the parent can put away first. Queue only those the refusal shows.
        kept.truncate(NAMED - done.len());
        done.extend(kept);
        let core = self.clone();
        let text = tokio::task::spawn_blocking(move || too_many_open(&core, limits.open, done));
        Err(bad_request(text.await.map_err(internal)?))
    }

    /// Whether a message may set this child to work again beside the others.
    pub(super) async fn admit_turn(self: &Arc<Self>, parent: &str, id: &str) -> Result<()> {
        let limit = self.child_limits().working;
        if limit == 0 {
            return Ok(());
        }
        let children = self.children_of(parent).await?;
        if children.iter().any(|c| c.summary.id == id && c.works()) {
            return Ok(());
        }
        let working = children.iter().filter(|child| child.works());
        let starting = self.child_tools.starts.pending(parent).len();
        if ChildLimits::reached(limit, working.clone().count() + starting) {
            return Err(bad_request(too_many_at_work(limit, working)));
        }
        Ok(())
    }
}
