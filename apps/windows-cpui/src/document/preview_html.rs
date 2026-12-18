//! Translate README markup to the same native runs as Markdown. No browser,
//! scripts, style loading or network requests are involved.
use super::*;
use html5ever::tokenizer::{
    BufferQueue, StartTag, Tag as HtmlTag, Token, TokenSink, TokenSinkResult, Tokenizer,
};

struct Preview<'a, 'b, I>(RefCell<&'a mut Renderer<'b, I>>);

impl<I> TokenSink for Preview<'_, '_, I> {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut view = self.0.borrow_mut();
        match token {
            Token::TagToken(tag) => view.html_tag(tag),
            Token::CharacterTokens(s) if view.hidden_tag.is_none() => {
                let s = s.replace(['\r', '\n', '\t'], " ");
                if !s.trim().is_empty() || !view.runs.is_empty() {
                    let run = view.text_run(s, false);
                    view.runs.push(run);
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

impl<I> Renderer<'_, I> {
    pub(super) fn preview_html(&mut self, source: &str) {
        let input = BufferQueue::default();
        input.push_back(source.into());
        let tokenizer = Tokenizer::new(Preview(RefCell::new(self)), Default::default());
        let _ = tokenizer.feed(&input);
        tokenizer.end();
    }

    fn html_tag(&mut self, tag: HtmlTag) {
        let start = tag.kind == StartTag;
        if let Some(hidden) = &self.hidden_tag {
            if !start && *hidden == tag.name {
                self.hidden_tag = None;
            }
            return;
        }
        let attr = |name: &str| {
            tag.attrs
                .iter()
                .find(|a| &*a.name.local == name)
                .map(|a| a.value.trim())
                .filter(|s| !s.is_empty())
        };
        let name: &str = tag.name.as_ref();
        match name {
            "script" | "style" | "iframe" | "template" if start => self.hidden_tag = Some(tag.name),
            "p" | "div" | "li" | "tr" | "td" | "th" | "summary" | "section" | "pre" => {
                if self.has_text() {
                    self.flush();
                }
                if name == "li" && start {
                    self.runs.push(self.text_run("• ".into(), false));
                }
                if name == "pre" {
                    self.html_code = start;
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.end_paragraph(false);
                if start {
                    self.heading = true;
                    self.size = crate::typography::heading_size(name.as_bytes()[1] - b'0');
                }
            }
            "strong" | "b" => self.bold = start,
            "em" | "i" => self.italic = start,
            "kbd" | "code" => self.html_code = start,
            "s" | "del" => self.strike = start,
            "br" if !self.runs.is_empty() => self.runs.push(self.text_run("\n".into(), false)),
            "hr" if start => self.content(Event::Rule),
            "a" => {
                self.link = if start {
                    attr("href").map(str::to_owned)
                } else {
                    None
                }
            }
            "img" if start => {
                let Some(src) = attr("src") else { return };
                let alt = attr("alt").unwrap_or_default();
                if crate::inline_images::candidate(src) {
                    self.previews.push((src.into(), alt.into()));
                } else if !alt.is_empty() {
                    self.runs.push(self.text_run(alt.into(), false));
                }
            }
            _ => {}
        }
    }
}
