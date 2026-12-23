//! What the running turn does now, from its last item that has not ended.
use super::Timeline;
use crate::{assets, work_log::Now};
use arco_proto::ToolStatus;

impl Timeline {
    fn tool_at(&self, ordinal: u64) -> Option<&str> {
        let at = self
            .tool_rows
            .binary_search_by(|(order, _)| order.cmp(&ordinal))
            .ok()?;
        Some(&self.tool_rows[at].1)
    }

    fn thought_at(&self, ordinal: u64) -> Option<&str> {
        let at = self
            .thought_rows
            .binary_search_by(|(order, _)| order.cmp(&ordinal))
            .ok()?;
        Some(&self.thought_rows[at].1)
    }

    pub(crate) fn now(&self) -> Now {
        let after = self.last_end.map_or(0, |end| end + 1);
        let now = self
            .unsettled
            .range(after..)
            .rev()
            .find_map(|&ordinal| self.under_way(ordinal));
        now.unwrap_or_else(|| Now {
            text: assets::t("now.work").into(),
            detail: String::new(),
            step: None,
        })
    }

    fn under_way(&self, ordinal: u64) -> Option<Now> {
        let plain = |key| Now {
            text: assets::t(key).to_owned(),
            detail: String::new(),
            step: None,
        };
        if let Some(tool) = self.tool_at(ordinal).and_then(|id| self.tools.get(id)) {
            return (tool.call.status == ToolStatus::InProgress).then(|| Now {
                text: crate::work_log::words::now(tool),
                // A session that a step started has its own line, which leads there.
                step: tool.call.child_thread_ids.is_empty().then_some(ordinal),
                ..plain("now.work")
            });
        }
        if let Some(thought) = self
            .thought_at(ordinal)
            .and_then(|id| self.thoughts.get(id))
        {
            let preview = thought.preview.as_str();
            return Some(Now {
                detail: preview[..preview.floor_char_boundary(240)].to_owned(),
                step: (!preview.is_empty()).then_some(ordinal),
                ..plain("item.thinking")
            });
        }
        self.projection
            .is_agent(ordinal)
            .then(|| plain("now.reply"))
    }

    /// Opens the step at `ordinal`, or folds it again. Returns the tool whose details that shows.
    pub(crate) fn open_step(&mut self, ordinal: u64) -> Option<String> {
        self.projection.expand(ordinal);
        if let Some(id) = self.thought_at(ordinal).map(str::to_owned) {
            if let Some(thought) = self.thoughts.get_mut(&id) {
                thought.open();
            }
            return None;
        }
        self.tool_at(ordinal).map(str::to_owned)
    }
}
