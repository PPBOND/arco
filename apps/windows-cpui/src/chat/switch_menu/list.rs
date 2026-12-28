//! The models on the page of one agent. They are looked through when the rows, the page or the
//! search change, and not again for every frame.
use super::{ModelTarget, model_rating};
use arco_proto::ConfigChoice;

/// A model as its row shows it.
pub(super) struct Model {
    /// Where it is among the targets.
    pub(super) at: usize,
    pub(super) choice: ConfigChoice,
    /// What the search looks at, in lower case.
    names: String,
}

impl Model {
    fn new(at: usize, row: &ModelTarget) -> Self {
        let target = &row.target;
        let about = row.description.as_deref().unwrap_or_default();
        Self {
            at,
            choice: ConfigChoice {
                value: target.model.clone(),
                name: target.label.clone(),
                description: None,
                group: None,
                danger: false,
            },
            names: [target.label.as_str(), target.model.as_str(), about]
                .join("\n")
                .to_lowercase(),
        }
    }
}

#[derive(Default)]
pub(super) struct ModelList {
    page: Option<String>,
    search: String,
    models: Vec<Model>,
    /// The places of those that the search finds.
    found: Vec<usize>,
    pub(super) focus: Option<usize>,
    pub(super) active: Option<usize>,
    pub(super) has_access: bool,
    /// Whether one of them has meters.
    pub(super) rated: bool,
    /// How many rows and models it has looked at.
    #[cfg(test)]
    pub(super) looks: usize,
}

impl ModelList {
    pub(super) fn open(&mut self, targets: &[ModelTarget], page: &str) {
        if self.page.as_deref() == Some(page) {
            return;
        }
        self.page = Some(page.into());
        let rows = targets.iter().enumerate();
        let rows = rows.filter(|(_, row)| row.target.agent_id == page);
        self.models = rows.map(|(at, row)| Model::new(at, row)).collect();
        self.active = self
            .models
            .iter()
            .find(|m| targets[m.at].active)
            .map(|m| m.at);
        self.has_access = self
            .models
            .iter()
            .any(|m| targets[m.at].access_mode.is_some());
        self.focus = None;
        let mut models = self.models.iter();
        self.rated =
            models.any(|model| model_rating(&model.choice.value, &model.choice.name).is_some());
        self.search.clear();
        self.found = (0..self.models.len()).collect();
        #[cfg(test)]
        {
            self.looks += targets.len();
        }
    }

    pub(super) fn search(&mut self, search: &str) -> bool {
        if self.search == search {
            return false;
        }
        self.focus = None;
        self.search = search.into();
        let query = search.trim().to_lowercase();
        let models = self.models.iter().enumerate();
        let found = models.filter(|(_, model)| model.names.contains(&query));
        self.found = found.map(|(place, _)| place).collect();
        #[cfg(test)]
        {
            self.looks += self.models.len();
        }
        true
    }

    pub(super) fn models(&self) -> &[Model] {
        &self.models
    }

    pub(super) fn count(&self) -> usize {
        self.found.len()
    }

    pub(super) fn found(&self, index: usize) -> &Model {
        &self.models[self.found[index]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// As every frame did it before.
    fn filtered(targets: &[ModelTarget], page: &str, search: &str) -> Vec<usize> {
        let query = search.trim().to_lowercase();
        let rows = targets.iter().enumerate();
        let rows = rows.filter(|(_, row)| {
            let (model, label) = (row.target.model.as_str(), row.target.label.as_str());
            let detail = row.description.as_deref().unwrap_or_else(|| {
                if model.eq_ignore_ascii_case(label) {
                    ""
                } else {
                    model
                }
            });
            row.target.agent_id == page
                && (query.is_empty()
                    || [label, model, detail]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&query)))
        });
        rows.map(|(at, _)| at).collect()
    }

    #[test]
    fn a_page_is_looked_through_once_until_it_or_the_search_changes() {
        let row = |n: usize| {
            let agent = ["codex", "opencode", "claude"][n % 3];
            let notes = ["For Hard tasks", "Schnell für Übersicht"];
            let about = n.is_multiple_of(4).then(|| notes[n % 8 / 4]);
            json!({"agentId": agent, "account": null, "optionId": "model", "version": "1",
                "model": format!("vendor/x-{n}"), "label": format!("Name {n}"),
                "description": about})
        };
        let rows: Vec<_> = (0..300).map(row).collect();
        let targets: Vec<ModelTarget> = serde_json::from_value(json!(rows)).unwrap();
        let mut list = ModelList::default();
        for page in ["opencode", "claude", "missing"] {
            for search in [
                "",
                "name 1",
                "  NAME 1 ",
                "X-2",
                "hard",
                "ÜBERSICHT",
                "nothing",
            ] {
                let mut looks = None;
                for _ in 0..60 {
                    list.open(&targets, page);
                    list.search(search);
                    let found: Vec<_> = (0..list.count()).map(|i| list.found(i).at).collect();
                    assert_eq!(found, filtered(&targets, page, search), "{page} {search}");
                    assert_eq!(*looks.get_or_insert(list.looks), list.looks);
                }
            }
        }
        // Each page once, and its 100 models again for each of the 7 searches. The first search is
        // the one that the page begins with.
        assert_eq!(list.looks, 3 * 300 + 2 * 6 * 100);
        assert!(!list.rated);
    }
}
