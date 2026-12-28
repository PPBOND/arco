use super::Ui;

/// The original's usage chip: 24 high, `px-2 gap-1.5`, 12-pixel text, radius 8 and an `accent`
/// hover, in `color`.
pub(super) struct ModelChip {
    pub(super) agent: String,
    pub(super) model: String,
    pub(super) effort: Option<String>,
    pub(super) new: bool,
    pub(super) loading: bool,
}
impl ModelChip {
    pub(super) fn label(&self) -> String {
        match &self.effort {
            Some(effort) => format!("{} {effort}", self.model),
            None => self.model.clone(),
        }
    }
    /// 14 for the icon, 12 for the chevron, 12 of padding and 6 between the parts, after a
    /// spinner while a new conversation's options load.
    pub(super) fn width(&self, ui: &Ui<'_>, maximum: f32) -> f32 {
        let (model, effort) = self.text_widths(ui);
        let effort = if effort > 0. { effort + 6. } else { 0. };
        let spinner = if self.loading { 20. } else { 0. };
        (14. + 6. + model + effort + 6. + 12. + 12.).min(maximum) + spinner
    }
    /// The model's and the effort's measured widths, each rounded up with a pixel to spare; 0
    /// without an effort.
    pub(super) fn text_widths(&self, ui: &Ui<'_>) -> (f32, f32) {
        let size = ui.theme().text_size(13.);
        let fonts = ui.font_system();
        let medium = cpui::Font::ui(size).weight(cpui::FontWeight::MEDIUM);
        let model = fonts.measure(medium, &self.model).ceil() + 1.;
        let effort = self.effort.as_ref().map_or(0., |effort| {
            fonts.measure(cpui::Font::ui(size), effort).ceil() + 1.
        });
        (model, effort)
    }
}
/// A heading over a group of menu items, at the original's `text-xs`: the composer's menus raise
/// small text to the items' size, which would make a heading look like one more grey item.
pub(super) fn group_label(ui: &mut Ui<'_>, text: &str) {
    let mut theme = ui.theme();
    theme.font_size_sm = 12.;
    ui.with_theme(theme, |ui| ui.menu_label(text));
}

/// "Sonnet (1M context)" splits into "Sonnet" and "1M context": the chip and the picker's titles
/// show the first, and the picker's description starts with the second.
pub(super) fn name_parts(name: &str) -> (&str, &str) {
    let name = name.trim();
    let (open, close) = if name.ends_with(')') {
        (name.rfind(" ("), ')')
    } else if name.ends_with('）') {
        (name.rfind('（'), '）')
    } else {
        (None, ')')
    };
    match open.filter(|at| *at > 0) {
        Some(at) => {
            let inner = &name[at..name.len() - close.len_utf8()];
            let inner = inner.trim_start_matches([' ', '(', '（']).trim();
            (name[..at].trim_end(), inner)
        }
        None => (name, ""),
    }
}

pub(super) fn chip_model(name: &str) -> &str {
    name_parts(name).0
}

/// The picker lists the first four models, or the first three and the current one; the rest
/// open from "More models". Five or fewer are all listed, as a submenu of one would be noise.
pub(super) fn split_models(count: usize, current: Option<usize>) -> (Vec<usize>, Vec<usize>) {
    const SHOWN: usize = 4;
    if count <= SHOWN + 1 {
        return ((0..count).collect(), Vec::new());
    }
    let mut main: Vec<usize> = (0..SHOWN).collect();
    if let Some(current) = current.filter(|current| (SHOWN..count).contains(current)) {
        main[SHOWN - 1] = current;
    }
    let more = (0..count).filter(|index| !main.contains(index)).collect();
    (main, more)
}

/// A model's second line: what its name's brackets said, then the agent's description.
pub(super) fn model_description(suffix: &str, description: Option<&str>) -> String {
    [suffix, description.unwrap_or_default().trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The second line of a model: its provider, so that models of the same name from two of them can be
/// told apart, what its brackets say, and what it is for or else its ID.
pub(super) fn about_model(choice: &arco_proto::ConfigChoice) -> String {
    let (_, suffix) = name_parts(&choice.name);
    let said = choice.description.as_deref();
    let id = || {
        (!choice.name.eq_ignore_ascii_case(&choice.value)
            && !(choice.name.starts_with("claude/") && choice.value.starts_with("claude/claude-")))
        .then_some(&*choice.value)
    };
    let about = said.filter(|said| !said.trim().is_empty()).or_else(id);
    let provider = choice.group.as_deref().unwrap_or_default();
    model_description(provider, Some(&model_description(suffix, about)))
}

/// Whether one of these models has meters.
pub(crate) fn rated(models: &[arco_proto::ConfigChoice]) -> bool {
    models
        .iter()
        .any(|model| model_rating(&model.value, &model.name).is_some())
}

/// Whether `word` appears in `text` with no letter, digit or underscore on either side.
pub(super) fn has_word(text: &str, word: &str) -> bool {
    let edge = |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(word).any(|(at, _)| {
        edge(text[..at].chars().next_back()) && edge(text[at + word.len()..].chars().next())
    })
}

/// Speed, quality and cost from 1 to 5. Agents do not report them, so they are read from the
/// family in a model's name: the first family that matches wins, and a 1M context window costs
/// one step more. Unknown names have none, and their rows show no meters.
pub(super) fn model_rating(value: &str, name: &str) -> Option<[u8; 3]> {
    let text = format!("{value} {name}").to_lowercase();
    let has = |part: &str| text.contains(part);
    let gpt = |tail: fn(&str) -> bool| {
        text.match_indices("gpt").any(|(at, _)| {
            let rest = &text[at + 3..];
            tail(rest.strip_prefix('-').unwrap_or(rest))
        })
    };
    let families = [
        (has("fable"), [1, 5, 5]),
        (has("opus"), [2, 5, 4]),
        (has("sonnet"), [4, 4, 3]),
        (has("haiku"), [5, 3, 1]),
        (has_word(&text, "sol"), [2, 5, 4]),
        (has("astra"), [1, 5, 5]),
        (has("terra"), [3, 4, 3]),
        (has("luna"), [5, 3, 2]),
        (has("flash") || has("lite") || has("turbo"), [5, 3, 1]),
        (has("gemini"), [3, 5, 3]),
        (has("minimax"), [3, 4, 1]),
        (has("nano"), [5, 2, 1]),
        (has("mini"), [5, 3, 1]),
        (has("deepseek"), [3, 4, 1]),
        (has("kimi") || has_word(&text, "k2"), [3, 4, 2]),
        (has("qwen") || has("glm"), [3, 4, 2]),
        (has("grok"), [3, 4, 3]),
        (gpt(|rest| rest.starts_with("oss")), [4, 3, 1]),
        (has("codex"), [3, 4, 3]),
        (
            gpt(|rest| rest.starts_with(|c: char| c.is_ascii_digit())),
            [3, 4, 3],
        ),
        (
            ["o1", "o3", "o4"].iter().any(|word| has_word(&text, word)),
            [2, 5, 4],
        ),
    ];
    let [speed, quality, cost] = families.into_iter().find(|(hit, _)| *hit)?.1;
    let long = has_word(&text, "1m");
    Some([speed, quality, (cost + u8::from(long)).min(5)])
}
