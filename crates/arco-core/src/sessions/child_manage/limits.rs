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
        let children = self.children_of(start.parent()).await?;
        // One that starts can have its session already, but it is only one.
        let before = self.child_tools.starts.before(start);
        let counted = |child: &&Child| child.call().is_none_or(|call| !before.contains(call));
        let working: Vec<_> = children
            .iter()
            .filter(|c| c.works())
            .filter(counted)
            .collect();
        if ChildLimits::reached(limits.working, working.len() + before.len()) {
            return Err(bad_request(too_many_at_work(
                limits.working,
                working.into_iter(),
            )));
        }
        let open: Vec<_> = children
            .iter()
            .filter(|child| !child.summary.archived)
            .filter(counted)
            .collect();
        let makes_room =
            |child: &&&Child| replaces.contains(&child.summary.id) && child.stays().is_none();
        let leaving = open.iter().filter(makes_room).count();
        if !ChildLimits::reached(limits.open, open.len() + before.len() - leaving) {
            return Ok(());
        }
        let mut lines = Vec::new();
        for child in open {
            let why = child.stays();
            let about = match why {
                Some(why) => format!("stays: {why}"),
                None if !child.record.unread.is_empty() => "done, with a reply to read".into(),
                None => "done".into(),
            };
            lines.push((child.stays().is_some(), child.summary.id.clone(), about));
        }
        // What the parent can do something with comes first.
        lines.sort_by_key(|(stays, ..)| *stays);
        let core = self.clone();
        let text = tokio::task::spawn_blocking(move || {
            let mut text = format!(
                "This conversation has as many child sessions as the user allows, which is {}. Go on with one that is done through arco_message_child, put some away with arco_archive_children, or name in `replaces` those that the new one takes the place of:",
                limits.open
            );
            for (_, id, about) in lines.iter().take(NAMED) {
                let Some(child) = children.iter().find(|child| child.summary.id == *id) else {
                    continue;
                };
                let mut facts = vec![child.summary.agent_id.clone()];
                facts.extend(
                    child
                        .context(&core)
                        .map(|context| format!("context {context}")),
                );
                facts.push(about.clone());
                text.push_str(&format!(
                    "\n- {} ({})",
                    named(&child.summary),
                    facts.join(", ")
                ));
            }
            text
        });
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
        let working: Vec<_> = children.iter().filter(|child| child.works()).collect();
        let starting = self.child_tools.starts.pending(parent).len();
        if ChildLimits::reached(limit, working.len() + starting) {
            return Err(bad_request(too_many_at_work(limit, working.into_iter())));
        }
        Ok(())
    }
}
