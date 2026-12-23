use super::Grammar;
use crate::ui::markdown::worker::finish;
use crate::ui::markdown::{CodeToken, CodeTokenKind};

fn tokens(grammar: Grammar, source: &str) -> Vec<CodeToken> {
    finish(super::tokens(grammar, source))
}

fn kind_of(tag: &str, source: &str, needle: &str) -> Option<CodeTokenKind> {
    let grammar = Grammar::from_tag(tag).unwrap_or_else(|| panic!("no grammar for `{tag}`"));
    let start = source
        .find(needle)
        .unwrap_or_else(|| panic!("`{needle}` is not in the {tag} sample"));
    let end = start + needle.len();
    tokens(grammar, source)
        .into_iter()
        .find(|token| token.range.start <= start && end <= token.range.end)
        .map(|token| token.kind)
}

#[test]
fn rust_fence_colours_each_kind_of_token() {
    let source =
        "// greet\nfn main() {\n    let count: u32 = 42;\n    println!(\"hi {count}\");\n}\n";
    assert_eq!(
        kind_of("rust", source, "// greet"),
        Some(CodeTokenKind::Comment)
    );
    assert_eq!(kind_of("rs", source, "fn"), Some(CodeTokenKind::Keyword));
    assert_eq!(
        kind_of("rust", source, "main"),
        Some(CodeTokenKind::Function)
    );
    assert_eq!(kind_of("rust", source, "u32"), Some(CodeTokenKind::Type));
    assert_eq!(kind_of("rust", source, "42"), Some(CodeTokenKind::Number));
    assert_eq!(kind_of("rust", source, "\"hi "), Some(CodeTokenKind::Str));
    assert_eq!(kind_of("rust", source, "count:"), None);
}

const SAMPLES: &[(&str, &str, &str, CodeTokenKind)] = &[
    (
        "bash",
        "if true; then echo \"done\"; fi\n",
        "if",
        CodeTokenKind::Keyword,
    ),
    (
        "c",
        "int main(void) { return 0; }\n",
        "return",
        CodeTokenKind::Keyword,
    ),
    (
        "csharp",
        "public class Greeter { }\n",
        "class",
        CodeTokenKind::Keyword,
    ),
    (
        "cpp",
        "namespace app { class Greeter {}; }\n",
        "namespace",
        CodeTokenKind::Keyword,
    ),
    (
        "css",
        "a { color: red; } /* links */\n",
        "/* links */",
        CodeTokenKind::Comment,
    ),
    (
        "diff",
        "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n",
        "+new",
        CodeTokenKind::Str,
    ),
    (
        "go",
        "package main\n\nfunc main() {}\n",
        "func",
        CodeTokenKind::Keyword,
    ),
    (
        "html",
        "<p class=\"lead\">Hi</p>\n",
        "p",
        CodeTokenKind::Keyword,
    ),
    (
        "java",
        "public class Main { }\n",
        "class",
        CodeTokenKind::Keyword,
    ),
    (
        "js",
        "const answer = \"yes\";\n",
        "const",
        CodeTokenKind::Keyword,
    ),
    (
        "json",
        "{\"name\": \"artisan\"}\n",
        "\"artisan\"",
        CodeTokenKind::Str,
    ),
    (
        "lua",
        "local count = 1 -- one\n",
        "-- one",
        CodeTokenKind::Comment,
    ),
    (
        "nix",
        "let x = \"pkgs\"; in x\n",
        "\"pkgs\"",
        CodeTokenKind::Str,
    ),
    (
        "php",
        "<?php\nfunction greet() { return 'hi'; }\n",
        "function",
        CodeTokenKind::Keyword,
    ),
    (
        "powershell",
        "function Get-Thing { return 'x' }\n",
        "function",
        CodeTokenKind::Keyword,
    ),
    (
        "python",
        "def greet():\n    return 'hi'\n",
        "def",
        CodeTokenKind::Keyword,
    ),
    (
        "ruby",
        "def greet\n  'hi'\nend\n",
        "def",
        CodeTokenKind::Keyword,
    ),
    (
        "sql",
        "SELECT name FROM users;\n",
        "SELECT",
        CodeTokenKind::Keyword,
    ),
    (
        "swift",
        "func greet() -> String { return \"hi\" }\n",
        "func",
        CodeTokenKind::Keyword,
    ),
    (
        "toml",
        "name = \"artisan\"\n",
        "\"artisan\"",
        CodeTokenKind::Str,
    ),
    (
        "tsx",
        "const view = <div>{\"hi\"}</div>;\n",
        "const",
        CodeTokenKind::Keyword,
    ),
    (
        "ts",
        "interface Point { x: number }\n",
        "interface",
        CodeTokenKind::Keyword,
    ),
    (
        "yaml",
        "name: \"artisan\"\n",
        "\"artisan\"",
        CodeTokenKind::Str,
    ),
    (
        "zig",
        "const std = @import(\"std\");\n",
        "const",
        CodeTokenKind::Keyword,
    ),
];

#[test]
fn every_supported_language_colours_its_keywords_strings_or_comments() {
    let failures: Vec<String> = SAMPLES
        .iter()
        .filter_map(|(tag, source, needle, expected)| {
            let found = kind_of(tag, source, needle);
            (found != Some(*expected))
                .then(|| format!("{tag}: `{needle}` was {found:?}, expected {expected:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn html_fence_colours_embedded_script() {
    let source = "<script>\nconst ready = true;\n</script>\n";
    assert_eq!(
        kind_of("html", source, "const"),
        Some(CodeTokenKind::Keyword)
    );
}

#[test]
fn unknown_fence_languages_stay_plain() {
    assert_eq!(Grammar::from_tag("brainfuck"), None);
    assert_eq!(Grammar::from_tag("text"), None);
}
