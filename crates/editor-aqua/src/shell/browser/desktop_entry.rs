use super::{Browser, Engine};
use std::path::PathBuf;

const HTTPS: &str = "x-scheme-handler/https";

fn group<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    let mut inside = false;
    text.lines().filter_map(move |line| {
        let line = line.trim();
        if let Some(header) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            inside = header == name;
            return None;
        }
        let (key, value) = line.split_once('=')?;
        (inside && !line.starts_with('#')).then(|| (key.trim(), value.trim()))
    })
}

fn value<'a>(text: &'a str, name: &'a str, wanted: &str) -> Option<&'a str> {
    group(text, name)
        .find(|(key, _)| *key == wanted)
        .map(|(_, value)| value)
}

fn lists(value: &str, wanted: &str) -> bool {
    value.split(';').any(|entry| entry.trim() == wanted)
}

#[must_use]
pub fn default_handlers(mimeapps: &str) -> Vec<String> {
    value(mimeapps, "Default Applications", HTTPS)
        .into_iter()
        .flat_map(|ids| ids.split(';'))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

fn unescaped(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut letters = value.chars();
    while let Some(letter) = letters.next() {
        if letter == '\\' {
            match letters.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') | None => out.push('\\'),
                Some(other) => out.extend(['\\', other]),
            }
        } else {
            out.push(letter);
        }
    }
    out
}

fn words(exec: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut letters = exec.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '\\' if quoted => word.get_or_insert_default().extend(letters.next()),
            letter if letter.is_whitespace() && !quoted => words.extend(word.take()),
            letter => word.get_or_insert_default().push(letter),
        }
    }
    words.extend(word);
    words
}

fn is_placeholder(word: &str) -> bool {
    word.starts_with("@@")
        || word
            .strip_prefix('%')
            .is_some_and(|code| code.len() == 1 && code != "%")
}

#[must_use]
pub fn browser(id: &str, entry: &str) -> Option<Browser> {
    let field = |key| value(entry, "Desktop Entry", key);
    let opens_pages = field("MimeType").is_some_and(|types| lists(types, HTTPS));
    let browses = field("Categories").is_some_and(|categories| lists(categories, "WebBrowser"));
    if !opens_pages || !browses || field("Hidden") == Some("true") {
        return None;
    }
    let name = unescaped(field("Name")?);
    let command: Vec<String> = words(&unescaped(field("Exec")?))
        .into_iter()
        .filter(|word| !is_placeholder(word))
        .map(|word| word.replace("%%", "%"))
        .collect();
    let engine = std::iter::once(id)
        .chain(command.iter().map(|word| {
            word.rsplit_once('/')
                .map_or(word.as_str(), |(_, file)| file)
        }))
        .find_map(Engine::named)
        .unwrap_or(Engine::Other);
    let (program, arguments) = command.split_first()?;
    Some(Browser {
        name,
        engine,
        program: PathBuf::from(program),
        arguments: arguments.to_vec(),
        https_handler: Some(id.to_owned()),
    })
}
