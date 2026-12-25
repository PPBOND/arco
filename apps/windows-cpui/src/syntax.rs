use crate::document::{Block, Run};
use std::sync::OnceLock;
use syntect::{
    easy::HighlightLines,
    highlighting::{Color, StyleModifier, Theme, ThemeItem},
    parsing::SyntaxSet,
};

pub(crate) fn color(role: u8, dark: bool) -> Option<cpui::Color> {
    let key = match role {
        1 => "comment",
        2 => "keyword",
        3 => "string",
        4 => "number",
        5 => "title",
        6 => "type",
        7 => "attr",
        8 => "meta",
        _ => return None,
    };
    let value = &crate::assets::product()["syntax"][if dark { "dark" } else { "light" }][key];
    Some(if value.is_string() {
        crate::assets::color(&crate::assets::current_palette()["mutedForeground"])
    } else {
        crate::assets::color(value)
    })
}

/// What a code block calls its language, and a file whose icon stands for it.
pub(crate) fn named(language: &str) -> (&str, Option<&'static str>) {
    #[rustfmt::skip]
    const NAMES: &[(&[&str], &str, &str)] = &[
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
        (&["", "text", "txt", "plain", "plaintext"], "Text", "a.txt"),
    ];
    let known = |names: &[&str]| names.iter().any(|name| name.eq_ignore_ascii_case(language));
    NAMES
        .iter()
        .find(|(names, ..)| known(names))
        .map_or((language, None), |(_, name, file)| (*name, Some(*file)))
}

fn grammar() -> &'static (SyntaxSet, Theme) {
    static GRAMMAR: OnceLock<(SyntaxSet, Theme)> = OnceLock::new();
    GRAMMAR.get_or_init(|| {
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
        (SyntaxSet::load_defaults_newlines(), theme)
    })
}
pub struct Code {
    highlight: Option<HighlightLines<'static>>,
    bytes: usize,
    limit: usize,
}
// SAFETY: the parse state is only `!Send` because Oniguruma's match regions hold raw pointers.
// Each region owns its arrays, allocated and freed with the C allocator, and is tied to no
// thread; `Code` is never shared, only moved, so it may move to the thread that prepares history.
unsafe impl Send for Code {}
impl Code {
    pub fn new(language: &str) -> Self {
        if language.is_empty() {
            return Self {
                highlight: None,
                bytes: 0,
                limit: 60_000,
            };
        }
        let (syntaxes, theme) = grammar();
        let language = match language {
            "js" | "jsx" => "JavaScript",
            "ts" | "tsx" => "TypeScript",
            "sh" | "bash" | "shell" => "Bourne Again Shell (bash)",
            "c++" => "C++",
            other => other,
        };
        let syntax = syntaxes
            .find_syntax_by_token(language)
            .or_else(|| syntaxes.find_syntax_by_name(language));
        Self {
            highlight: syntax.map(|syntax| HighlightLines::new(syntax, theme)),
            bytes: 0,
            limit: 60_000,
        }
    }
    /// Highlighting that runs to the end of the text, for a caller that bounds the work itself.
    pub(crate) fn unbounded(language: &str) -> Self {
        Self {
            limit: usize::MAX,
            ..Self::new(language)
        }
    }
    pub fn lines(&mut self, text: &str) -> Vec<Block> {
        self.lines_as(text)
    }
    /// The colors of a line that is still arriving. The next line starts as if it had not been read.
    pub(crate) fn unfinished(&mut self, line: &str) -> Block {
        let mut copy = Self {
            highlight: None,
            ..*self
        };
        if let Some(highlight) = self.highlight.take() {
            let theme = &grammar().1;
            let (style, parse) = highlight.state();
            copy.highlight = Some(HighlightLines::from_state(
                theme,
                style.clone(),
                parse.clone(),
            ));
            self.highlight = Some(HighlightLines::from_state(theme, style, parse));
        }
        copy.lines(&format!("{line}\n")).swap_remove(0)
    }
    pub(crate) fn lines_as<I>(&mut self, text: &str) -> Vec<Block<I>> {
        self.bytes += text.len();
        if self.bytes > self.limit {
            self.highlight = None;
        }
        text.split_inclusive('\n')
            .map(|line| {
                let spans = self
                    .highlight
                    .as_mut()
                    .and_then(|h| h.highlight_line(line, &grammar().0).ok());
                let runs = match spans {
                    Some(spans) => spans
                        .into_iter()
                        .filter_map(|(style, text)| {
                            let text = text
                                .strip_suffix('\n')
                                .unwrap_or(text)
                                .strip_suffix('\r')
                                .unwrap_or(text.strip_suffix('\n').unwrap_or(text));
                            (!text.is_empty()).then(|| Run {
                                text: text.into(),
                                role: Some(style.foreground.r),
                                italic: style.foreground.r == 1,
                                ..Default::default()
                            })
                        })
                        .collect(),
                    None => vec![Run {
                        text: line.trim_end_matches(['\n', '\r']).into(),
                        ..Default::default()
                    }],
                };
                Block::Highlighted(runs)
            })
            .collect()
    }
}
