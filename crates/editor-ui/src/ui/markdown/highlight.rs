use super::{CodeToken, CodeTokenKind, merge_token};
use std::sync::OnceLock;
use tree_sitter::Language;
use tree_sitter_bash as bash;
use tree_sitter_c as c;
use tree_sitter_c_sharp as c_sharp;
use tree_sitter_cpp as cpp;
use tree_sitter_css as css;
use tree_sitter_diff as diff;
use tree_sitter_go as go;
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};
use tree_sitter_html as html;
use tree_sitter_java as java;
use tree_sitter_javascript as js;
use tree_sitter_json as json;
use tree_sitter_lua as lua;
use tree_sitter_nix as nix;
use tree_sitter_php as php;
use tree_sitter_powershell as powershell;
use tree_sitter_python as python;
use tree_sitter_ruby as ruby;
use tree_sitter_rust as rust;
use tree_sitter_sequel as sql;
use tree_sitter_swift as swift;
use tree_sitter_toml_ng as toml;
use tree_sitter_typescript as ts;
use tree_sitter_yaml as yaml;
use tree_sitter_zig as zig;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Grammar {
    Bash,
    C,
    CSharp,
    Cpp,
    Css,
    Diff,
    Go,
    Html,
    Java,
    JavaScript,
    Json,
    Lua,
    Nix,
    Php,
    PowerShell,
    Python,
    Ruby,
    Rust,
    Sql,
    Swift,
    Toml,
    Tsx,
    TypeScript,
    Yaml,
    Zig,
}

const GRAMMARS: usize = Grammar::Zig as usize + 1;

static CONFIGURATIONS: [OnceLock<HighlightConfiguration>; GRAMMARS] =
    [const { OnceLock::new() }; GRAMMARS];

const CAPTURES: [(&str, CodeTokenKind); 21] = [
    ("comment", CodeTokenKind::Comment),
    ("string", CodeTokenKind::Str),
    ("character", CodeTokenKind::Str),
    ("escape", CodeTokenKind::Str),
    ("number", CodeTokenKind::Number),
    ("float", CodeTokenKind::Number),
    ("boolean", CodeTokenKind::Number),
    ("constant.builtin", CodeTokenKind::Number),
    ("keyword", CodeTokenKind::Keyword),
    ("conditional", CodeTokenKind::Keyword),
    ("repeat", CodeTokenKind::Keyword),
    ("include", CodeTokenKind::Keyword),
    ("import", CodeTokenKind::Keyword),
    ("exception", CodeTokenKind::Keyword),
    ("storageclass", CodeTokenKind::Keyword),
    ("preproc", CodeTokenKind::Keyword),
    ("tag", CodeTokenKind::Keyword),
    ("type", CodeTokenKind::Type),
    ("constructor", CodeTokenKind::Type),
    ("function", CodeTokenKind::Function),
    ("method", CodeTokenKind::Function),
];

struct Sources {
    language: Language,
    highlights: String,
    injections: &'static str,
}

impl Grammar {
    pub(crate) fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "bash" | "sh" | "shell" | "zsh" => Some(Self::Bash),
            "c" | "h" => Some(Self::C),
            "csharp" | "cs" | "c#" => Some(Self::CSharp),
            "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hxx" => Some(Self::Cpp),
            "css" => Some(Self::Css),
            "diff" | "patch" => Some(Self::Diff),
            "go" | "golang" => Some(Self::Go),
            "html" | "htm" => Some(Self::Html),
            "java" => Some(Self::Java),
            "javascript" | "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "json" | "jsonc" => Some(Self::Json),
            "lua" => Some(Self::Lua),
            "nix" => Some(Self::Nix),
            "php" => Some(Self::Php),
            "powershell" | "ps1" | "pwsh" => Some(Self::PowerShell),
            "python" | "py" | "python3" => Some(Self::Python),
            "ruby" | "rb" => Some(Self::Ruby),
            "rust" | "rs" => Some(Self::Rust),
            "sql" | "postgres" | "postgresql" | "sqlite" | "mysql" => Some(Self::Sql),
            "swift" => Some(Self::Swift),
            "toml" => Some(Self::Toml),
            "tsx" => Some(Self::Tsx),
            "typescript" | "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "yaml" | "yml" => Some(Self::Yaml),
            "zig" => Some(Self::Zig),
            _ => None,
        }
    }

    fn configuration(self) -> &'static HighlightConfiguration {
        CONFIGURATIONS[self as usize].get_or_init(|| {
            let sources = self.sources();
            let mut configuration = HighlightConfiguration::new(
                sources.language,
                format!("{self:?}"),
                &sources.highlights,
                sources.injections,
                "",
            )
            .unwrap_or_else(|error| {
                panic!("invariant: the bundled {self:?} highlight query compiles: {error}")
            });
            configuration.configure(&CAPTURES.map(|(name, _)| name));
            configuration
        })
    }

    fn sources(self) -> Sources {
        match self {
            Self::Bash => sources(bash::LANGUAGE, &[bash::HIGHLIGHT_QUERY], ""),
            Self::C => sources(c::LANGUAGE, &[c::HIGHLIGHT_QUERY], ""),
            Self::CSharp => sources(c_sharp::LANGUAGE, &[c_sharp::HIGHLIGHTS_QUERY], ""),
            Self::Cpp => sources(
                cpp::LANGUAGE,
                &[cpp::HIGHLIGHT_QUERY, c::HIGHLIGHT_QUERY],
                "",
            ),
            Self::Css => sources(css::LANGUAGE, &[css::HIGHLIGHTS_QUERY], ""),
            Self::Diff => sources(diff::LANGUAGE, &[diff::HIGHLIGHTS_QUERY], ""),
            Self::Go => sources(go::LANGUAGE, &[go::HIGHLIGHTS_QUERY], ""),
            Self::Html => sources(
                html::LANGUAGE,
                &[html::HIGHLIGHTS_QUERY],
                html::INJECTIONS_QUERY,
            ),
            Self::Java => sources(java::LANGUAGE, &[java::HIGHLIGHTS_QUERY], ""),
            Self::JavaScript => sources(
                js::LANGUAGE,
                &[js::JSX_HIGHLIGHT_QUERY, js::HIGHLIGHT_QUERY],
                js::INJECTIONS_QUERY,
            ),
            Self::Json => sources(json::LANGUAGE, &[json::HIGHLIGHTS_QUERY], ""),
            Self::Lua => sources(
                lua::LANGUAGE,
                &[lua::HIGHLIGHTS_QUERY],
                lua::INJECTIONS_QUERY,
            ),
            Self::Nix => sources(
                nix::LANGUAGE,
                &[nix::HIGHLIGHTS_QUERY],
                nix::INJECTIONS_QUERY,
            ),
            Self::Php => sources(
                php::LANGUAGE_PHP,
                &[php::HIGHLIGHTS_QUERY],
                php::INJECTIONS_QUERY,
            ),
            Self::PowerShell => sources(powershell::LANGUAGE, &[powershell::HIGHLIGHTS_QUERY], ""),
            Self::Python => sources(python::LANGUAGE, &[python::HIGHLIGHTS_QUERY], ""),
            Self::Ruby => sources(ruby::LANGUAGE, &[ruby::HIGHLIGHTS_QUERY], ""),
            Self::Rust => sources(
                rust::LANGUAGE,
                &[rust::HIGHLIGHTS_QUERY],
                rust::INJECTIONS_QUERY,
            ),
            Self::Sql => sources(sql::LANGUAGE, &[sql::HIGHLIGHTS_QUERY], ""),
            Self::Swift => sources(
                swift::LANGUAGE,
                &[swift::HIGHLIGHTS_QUERY],
                swift::INJECTIONS_QUERY,
            ),
            Self::Toml => sources(toml::LANGUAGE, &[toml::HIGHLIGHTS_QUERY], ""),
            Self::Tsx => sources(
                ts::LANGUAGE_TSX,
                &[
                    ts::HIGHLIGHTS_QUERY,
                    js::JSX_HIGHLIGHT_QUERY,
                    js::HIGHLIGHT_QUERY,
                ],
                js::INJECTIONS_QUERY,
            ),
            Self::TypeScript => sources(
                ts::LANGUAGE_TYPESCRIPT,
                &[ts::HIGHLIGHTS_QUERY, js::HIGHLIGHT_QUERY],
                js::INJECTIONS_QUERY,
            ),
            Self::Yaml => sources(yaml::LANGUAGE, &[yaml::HIGHLIGHTS_QUERY], ""),
            Self::Zig => sources(
                zig::LANGUAGE,
                &[zig::HIGHLIGHTS_QUERY],
                zig::INJECTIONS_QUERY,
            ),
        }
    }
}

fn sources(
    language: tree_sitter_language::LanguageFn,
    highlights: &[&str],
    injections: &'static str,
) -> Sources {
    Sources {
        language: language.into(),
        highlights: highlights.join("\n"),
        injections,
    }
}

pub(crate) fn tokens(grammar: Grammar, source: &str) -> Vec<CodeToken> {
    let mut highlighter = Highlighter::new();
    let events = highlighter
        .highlight(
            grammar.configuration(),
            source.as_bytes(),
            None,
            None,
            |name: &str| Grammar::from_tag(&name.to_ascii_lowercase()).map(Grammar::configuration),
        )
        .unwrap_or_else(|error| {
            panic!("invariant: an uncancelled {grammar:?} highlight starts: {error}")
        });
    let mut open: Vec<CodeTokenKind> = Vec::new();
    let mut tokens = Vec::new();
    for event in events {
        match event.unwrap_or_else(|error| {
            panic!("invariant: an uncancelled {grammar:?} highlight runs to the end: {error}")
        }) {
            HighlightEvent::HighlightStart(highlight) => open.push(CAPTURES[highlight.0].1),
            HighlightEvent::HighlightEnd => {
                open.pop();
            }
            HighlightEvent::Source { start, end } => {
                if let Some(&kind) = open.last() {
                    merge_token(
                        &mut tokens,
                        CodeToken {
                            kind,
                            range: start..end,
                        },
                    );
                }
            }
        }
    }
    tokens
}

#[cfg(test)]
#[path = "../../../tests/markdown/highlight.rs"]
mod tests;
