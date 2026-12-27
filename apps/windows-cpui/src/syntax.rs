use crate::document::{Block, Run};
use std::sync::LazyLock;
use syntect::{
    highlighting::{
        Color, HighlightState, Highlighter, RangedHighlightIterator, StyleModifier, Theme,
        ThemeItem,
    },
    parsing::{ParseState, ScopeStack, SyntaxSet},
};

pub(crate) fn color(role: u8, dark: bool) -> Option<cpui::Color> {
    // Literal token colors are immutable. A theme reference must follow the current palette.
    static COLORS: LazyLock<[[Option<cpui::Color>; 8]; 2]> = LazyLock::new(|| {
        ["light", "dark"].map(|mode| {
            let syntax = &crate::assets::product()["syntax"][mode];
            [
                "comment", "keyword", "string", "number", "title", "type", "attr", "meta",
            ]
            .map(|key| (!syntax[key].is_string()).then(|| crate::assets::color(&syntax[key])))
        })
    });
    if !(1..=8).contains(&role) {
        return None;
    }
    Some(COLORS[dark as usize][role as usize - 1].unwrap_or_else(|| {
        crate::assets::color(&crate::assets::current_palette()["mutedForeground"])
    }))
}

/// What a code block calls its language, and a file whose icon stands for it.
pub(crate) fn named(language: &str) -> (&str, Option<&'static str>) {
    #[rustfmt::skip]
    const NAMES: &[(&[&str], &str, &str)] = &[
        (&["", "text", "txt", "plain", "plaintext"], "Text", "a.txt"),
        (&["rust", "rs"], "Rust", "a.rs"),
        (&["typescript", "ts", "mts", "cts"], "TypeScript", "a.ts"),
        (&["tsx"], "TSX", "a.tsx"),
        (&["javascript", "js", "mjs", "cjs"], "JavaScript", "a.js"),
        (&["jsx"], "JSX", "a.jsx"),
        (&["python", "py"], "Python", "a.py"),
        (&["bash"], "Bash", "a.sh"),
        (&["shell", "sh", "zsh", "console", "shellsession"], "Shell", "a.sh"),
        (&["powershell", "ps1", "pwsh"], "PowerShell", "a.ps1"),
        (&["bat", "cmd", "batch"], "Batch", "a.bat"),
        (&["json", "jsonc", "json5"], "JSON", "a.json"),
        (&["yaml", "yml"], "YAML", "a.yaml"),
        (&["toml"], "TOML", "a.toml"),
        (&["ini", "cfg", "conf"], "INI", "a.ini"),
        (&["xml"], "XML", "a.xml"),
        (&["html", "htm"], "HTML", "a.html"),
        (&["css"], "CSS", "a.css"),
        (&["scss", "sass"], "SCSS", "a.scss"),
        (&["vue"], "Vue", "a.vue"),
        (&["svelte"], "Svelte", "a.svelte"),
        (&["sql"], "SQL", "a.sql"),
        (&["go", "golang"], "Go", "a.go"),
        (&["java"], "Java", "a.java"),
        (&["kotlin", "kt"], "Kotlin", "a.kt"),
        (&["swift"], "Swift", "a.swift"),
        (&["c", "h"], "C", "a.c"),
        (&["cpp", "c++", "cc", "cxx", "hpp"], "C++", "a.cpp"),
        (&["csharp", "cs", "c#"], "C#", "a.cs"),
        (&["ruby", "rb"], "Ruby", "a.rb"),
        (&["php"], "PHP", "a.php"),
        (&["lua"], "Lua", "a.lua"),
        (&["dart"], "Dart", "a.dart"),
        (&["scala"], "Scala", "a.scala"),
        (&["r"], "R", "a.r"),
        (&["zig"], "Zig", "a.zig"),
        (&["elixir", "ex", "exs"], "Elixir", "a.ex"),
        (&["haskell", "hs"], "Haskell", "a.hs"),
        (&["markdown", "md", "mdx"], "Markdown", "a.md"),
        (&["latex", "tex"], "LaTeX", "a.tex"),
        (&["protobuf", "proto"], "Protobuf", "a.proto"),
        (&["dockerfile", "docker"], "Dockerfile", "dockerfile"),
        (&["cmake"], "CMake", "a.cmake"),
        (&["makefile", "make"], "Makefile", "makefile"),
        (&["diff", "patch"], "Diff", "a.diff"),
        (&["csv"], "CSV", "a.csv"),
        (&["log"], "Log", "a.log"),
    ];
    let known = |names: &[&str]| names.iter().any(|name| name.eq_ignore_ascii_case(language));
    NAMES
        .iter()
        .find(|(names, ..)| known(names))
        .map_or((language, None), |(_, name, file)| (*name, Some(*file)))
}

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

fn highlighter() -> &'static Highlighter<'static> {
    static THEME: LazyLock<Theme> = LazyLock::new(|| {
        let mut theme = Theme::default();
        theme.settings.foreground = Some(Color {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        });
        for (scope, role) in [
            ("comment", 1),
            ("keyword, storage, support.function", 2),
            ("string", 3),
            ("constant.numeric, constant.language, constant.character", 4),
            ("entity.name.function, entity.name.section", 5),
            ("entity.name.type, support.type, variable.language", 6),
            (
                "entity.other.attribute-name, variable.other.member, entity.name.tag",
                7,
            ),
            ("meta.preprocessor", 8),
        ] {
            theme.scopes.push(ThemeItem {
                scope: scope.parse().expect("syntax scope"),
                style: StyleModifier {
                    foreground: Some(Color {
                        r: role,
                        g: 0,
                        b: 0,
                        a: 255,
                    }),
                    ..Default::default()
                },
            });
        }
        theme
    });
    static HIGHLIGHTER: LazyLock<Highlighter<'static>> = LazyLock::new(|| Highlighter::new(&THEME));
    &HIGHLIGHTER
}

pub struct Code {
    highlight: Option<(ParseState, HighlightState)>,
    remaining: usize,
}
// SAFETY: the parse state is only `!Send` because Oniguruma's match regions hold raw pointers.
// Each region owns its arrays, allocated and freed with the C allocator, and is tied to no
// thread; `Code` is never shared, only moved, so it may move to the thread that prepares history.
unsafe impl Send for Code {}
impl Code {
    pub fn new(language: &str) -> Self {
        let syntax = match named(language) {
            (token, None) => SYNTAXES.find_syntax_by_token(token),
            ("Text", _) => None,
            // Syntect's bundled set has no dedicated TypeScript or JSX grammar.
            ("TypeScript" | "TSX" | "JSX", _) => SYNTAXES.find_syntax_by_name("JavaScript"),
            ("Shell" | "Bash", _) => SYNTAXES.find_syntax_by_name("Bourne Again Shell (bash)"),
            ("Batch", _) => SYNTAXES.find_syntax_by_name("Batch File"),
            (name, _) => SYNTAXES.find_syntax_by_name(name),
        };
        Self {
            highlight: syntax.map(|syntax| {
                (
                    ParseState::new(syntax),
                    HighlightState::new(highlighter(), ScopeStack::new()),
                )
            }),
            remaining: 60_000,
        }
    }
    /// Highlighting that runs to the end of the text, for a caller that bounds the work itself.
    pub(crate) fn unbounded(language: &str) -> Self {
        Self {
            remaining: usize::MAX,
            ..Self::new(language)
        }
    }
    pub fn lines(&mut self, text: &str) -> Vec<Block> {
        text.split_inclusive('\n')
            .map(|line| Block::Highlighted(self.line(line, true)))
            .collect()
    }
    /// A preview row needs only its runs. Earlier lines can still affect the parser.
    pub(crate) fn last_line(&mut self, text: &str) -> Vec<Run> {
        let mut lines = text.split_inclusive('\n');
        let Some(last) = lines.next_back() else {
            return Vec::new();
        };
        for line in lines {
            self.advance_line(line);
        }
        self.line(last, true)
    }
    /// The colors of a line that is still arriving. The next line starts as if it had not been read.
    pub(crate) fn unfinished(&mut self, line: &str) -> Block {
        if self.highlight.is_none() || line.len() >= self.remaining {
            return Block::Highlighted(plain(line.strip_suffix('\r').unwrap_or(line)));
        }
        let mut copy = Self {
            highlight: self.highlight.clone(),
            ..*self
        };
        Block::Highlighted(copy.line(&format!("{line}\n"), true))
    }
    /// Advance the parser for one bounded line without building any display runs.
    pub(crate) fn advance_line(&mut self, line: &str) {
        self.line(line, false);
    }
    pub(crate) fn lines_as<I>(&mut self, text: &str) -> Vec<Block<I>> {
        let mut lines = text.split_inclusive('\n');
        if self.highlight.is_none() || text.len() > 4096 || lines.clone().nth(1).is_none() {
            return lines
                .map(|line| Block::Highlighted(self.line(line, true)))
                .collect();
        }
        let mut rows: Vec<Block<I>> = Vec::new();
        let mut repeats = Vec::new();
        while let Some(line) = lines.next() {
            // A repeated line is reusable only if it left both syntax stacks unchanged.
            if let Some(state) = &self.highlight
                && line.len() <= self.remaining
                && let Some((_, _, index)) = repeats
                    .iter()
                    .find(|(s, prior, _)| *s == line && prior == state)
                && let Block::Highlighted(runs) = &rows[*index]
            {
                self.remaining -= line.len();
                rows.push(Block::Highlighted(runs.clone()));
                continue;
            }
            // Bound the lookahead and state copies to the visible prefix of a fence.
            let prior = self
                .highlight
                .as_ref()
                .filter(|_| {
                    rows.len() < crate::document::CODE_FOLD
                        && lines
                            .clone()
                            .take(crate::document::CODE_FOLD)
                            .any(|other| other == line)
                })
                .cloned();
            let runs = self.line(line, true);
            if let Some(prior) = prior
                && self.highlight.as_ref() == Some(&prior)
            {
                repeats.push((line, prior, rows.len()));
            }
            rows.push(Block::Highlighted(runs));
        }
        rows
    }

    fn line(&mut self, line: &str, render: bool) -> Vec<Run> {
        let text = line
            .strip_suffix('\n')
            .map_or(line, |s| s.strip_suffix('\r').unwrap_or(s));
        // Charge complete lines so expanding a folded block keeps the visible prefix's colors.
        if let Some((parse, state)) = &mut self.highlight
            && line.len() <= self.remaining
            && let Ok(ops) = parse.parse_line(line, &SYNTAXES)
        {
            self.remaining -= line.len();
            let mut runs: Vec<Run> = Vec::new();
            let mut end = 0;
            // Even invisible spans and line endings can change the next line's scopes.
            let spans = RangedHighlightIterator::new(state, &ops, line, highlighter());
            for (style, _, range) in spans {
                end = range.end;
                if render && range.start < text.len() {
                    let role = style.foreground.r;
                    let part = &text[range.start..end.min(text.len())];
                    // A change of syntax scope need not introduce another layout span.
                    if let Some(last) = runs.last_mut().filter(|run| run.role == Some(role)) {
                        last.text.push_str(part);
                        continue;
                    }
                    runs.push(Run {
                        text: part.into(),
                        role: Some(role),
                        italic: role == 1,
                        ..Default::default()
                    });
                }
            }
            if end == line.len() {
                return runs;
            }
        }
        // A failed or incomplete parse cannot safely resume with the old style stack.
        self.highlight = None;
        if render { plain(text) } else { Vec::new() }
    }
}

fn plain(text: &str) -> Vec<Run> {
    vec![Run {
        text: text.into(),
        ..Default::default()
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(block: &Block) -> &[Run] {
        let Block::Highlighted(runs) = block else {
            panic!("expected a code line");
        };
        runs
    }

    #[test]
    fn token_colors_follow_the_current_palette_in_both_modes() {
        for dark in [false, true] {
            crate::assets::set_current(&serde_json::Value::Null, dark);
            let mode = if dark { "dark" } else { "light" };
            let muted = crate::assets::color(&crate::assets::current_palette()["mutedForeground"]);
            let keyword =
                crate::assets::color(&crate::assets::product()["syntax"][mode]["keyword"]);
            assert_eq!(color(1, dark), Some(muted));
            assert_eq!(color(2, dark), Some(keyword));
            assert_eq!(color(0, dark), None);
            assert_eq!(color(9, dark), None);
        }
        crate::assets::set_current(&serde_json::Value::Null, false);
    }

    #[test]
    fn preview_runs_keep_the_last_lines_scope_and_parser_state() {
        let mut preview = Code::new("rust");
        let mut reference = Code::new("rust");
        for input in ["/* comment\r\n中文\n", "*/ let x = 1;\n", "\n", "tail"] {
            let blocks = reference.lines(input);
            let expected = runs(blocks.last().unwrap());
            let actual = preview.last_line(input);
            assert!(actual.windows(2).all(|pair| pair[0].role != pair[1].role));
            assert_eq!(
                actual.iter().map(|r| r.text.as_str()).collect::<String>(),
                input.lines().next_back().unwrap()
            );
            let tokens = |runs: &[Run]| {
                runs.iter()
                    .map(|r| (r.text.clone(), r.role, r.italic))
                    .collect::<Vec<_>>()
            };
            assert_eq!(tokens(&actual), tokens(expected));
        }
        assert!(preview.last_line("").is_empty());
    }

    #[test]
    fn repeated_lines_respect_multiline_scope_and_the_remaining_budget() {
        let text = "fn f() {\nlet n = 1;\nlet n = 1;\n/*\nlet n = 1;\n*/\nlet n = 1;\nlet n = 1;\n";
        let mut batch = Code::new("rust");
        let mut single = Code::new("rust");
        batch.remaining = text.len() - 1;
        single.remaining = batch.remaining;
        let rows = batch.lines_as(text);
        let expected: Vec<_> = text
            .split_inclusive('\n')
            .flat_map(|s| single.lines(s))
            .collect();
        let tokens = |rows: &[Block]| {
            rows.iter()
                .map(|row| {
                    runs(row)
                        .iter()
                        .map(|r| (r.text.clone(), r.role, r.italic))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(tokens(&rows), tokens(&expected));
        assert_eq!(batch.remaining, single.remaining);
        assert!(batch.highlight.is_none());
    }

    #[test]
    fn expanding_code_keeps_the_highlighted_prefix_and_stops_at_the_budget() {
        let line = "let n = 1;\n";
        let mut code = Code::new("rust");
        code.remaining = line.len();
        let rows = code.lines(&line.repeat(3));
        assert!(runs(&rows[0]).iter().any(|run| run.role == Some(2)));
        for row in &rows[1..] {
            assert_eq!(runs(row)[0].text, "let n = 1;");
            assert_eq!(runs(row)[0].role, None);
        }
    }

    #[test]
    fn preview_does_not_close_a_comment_or_spend_the_line_budget() {
        let mut code = Code::new("rust");
        code.advance_line("/* open\n");
        let remaining = code.remaining;
        let preview = code.unfinished("*/ let n = 1;");
        assert!(runs(&preview).iter().any(|run| run.role == Some(2)));
        assert_eq!(code.remaining, remaining);
        let rows = code.lines("still inside\n*/ let n = 1;\n");
        assert!(runs(&rows[0])[0].italic);
        assert!(runs(&rows[1]).iter().any(|run| run.role == Some(2)));
    }

    #[test]
    fn plain_and_highlighted_rows_strip_only_the_line_ending() {
        let text = "one\r\r\n\r\nlet 名 = 1;\r";
        for language in ["", "rust"] {
            let rows = Code::new(language).lines(text);
            let visible = rows.iter().map(|row| {
                runs(row)
                    .iter()
                    .map(|run| run.text.as_str())
                    .collect::<String>()
            });
            assert!(visible.eq(text.lines()));
        }
    }

    #[test]
    fn javascript_and_typescript_aliases_highlight_shared_syntax() {
        for language in ["JSX", "mjs", "cjs", "ts", "TSX", "typescript"] {
            let rows = Code::new(language).lines("// comment\n");
            assert!(
                runs(&rows[0]).iter().any(|r| r.role == Some(1)),
                "{language}"
            );
        }
    }
}
