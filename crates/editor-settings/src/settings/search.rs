use editor_core::SettingsPage;
use std::borrow::Cow;

const DESCRIBING_WORD: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    Description,
    Keyword,
    NamePrefix,
    Name,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Terms {
    pub name: String,
    pub keywords: &'static str,
    pub description: String,
}

impl Terms {
    pub fn named(name: impl Into<String>, keywords: &'static str) -> Self {
        Self {
            name: name.into(),
            keywords,
            description: String::new(),
        }
    }

    fn strength(&self, word: &str) -> Option<Strength> {
        if words(&self.name).any(|named| named == word) {
            Some(Strength::Name)
        } else if words(&self.name).any(|named| named.starts_with(word)) {
            Some(Strength::NamePrefix)
        } else if words(self.keywords).any(|keyword| keyword.starts_with(word)) {
            Some(Strength::Keyword)
        } else if word.chars().count() >= DESCRIBING_WORD
            && words(&self.description).any(|described| described.starts_with(word))
        {
            Some(Strength::Description)
        } else {
            None
        }
    }

    fn strength_for(&self, label: &str) -> Option<Strength> {
        words(label).filter_map(|word| self.strength(&word)).max()
    }
}

fn words(text: &str) -> impl Iterator<Item = String> {
    text.split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    Shown,
    WhenMatched,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Content<T> {
    Setting { control: Option<T>, detail: Detail },
    Custom(Vec<T>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Row<T> {
    Found { terms: Terms, content: Content<T> },
    Accompanying(T),
}

impl<T> Row<T> {
    pub fn setting(name: impl Into<String>, keywords: &'static str, control: T) -> Self {
        Self::described(name, keywords, "", Detail::WhenMatched, Some(control))
    }

    pub fn described(
        name: impl Into<String>,
        keywords: &'static str,
        description: impl Into<String>,
        detail: Detail,
        control: Option<T>,
    ) -> Self {
        Self::Found {
            terms: Terms {
                name: name.into(),
                keywords,
                description: description.into(),
            },
            content: Content::Setting { control, detail },
        }
    }

    pub fn custom(name: impl Into<String>, keywords: &'static str, content: Vec<T>) -> Self {
        Self::Found {
            terms: Terms::named(name, keywords),
            content: Content::Custom(content),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Body<T> {
    Rows(Vec<Row<T>>),
    Whole(T),
    Editing(T),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Section<T> {
    pub title: Option<Cow<'static, str>>,
    pub keywords: &'static str,
    pub action: Option<T>,
    pub body: Body<T>,
    pub footer: Option<T>,
}

impl<T> Section<T> {
    pub fn new(title: Option<&'static str>, keywords: &'static str, body: Body<T>) -> Self {
        Self {
            title: title.map(Cow::Borrowed),
            keywords,
            action: None,
            body,
            footer: None,
        }
    }

    pub fn rows(title: &'static str, rows: Vec<Row<T>>) -> Self {
        Self::new(Some(title), "", Body::Rows(rows))
    }

    pub fn named_rows(title: String, rows: Vec<Row<T>>) -> Self {
        Self {
            title: Some(Cow::Owned(title)),
            ..Self::new(None, "", Body::Rows(rows))
        }
    }

    pub fn whole(title: &'static str, keywords: &'static str, content: T) -> Self {
        Self::new(Some(title), keywords, Body::Whole(content))
    }

    #[must_use]
    pub fn action(mut self, action: Option<T>) -> Self {
        self.action = action;
        self
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Page<T> {
    pub target: SettingsPage,
    pub keywords: &'static str,
    pub sections: Vec<Section<T>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    Row,
    Section,
    Page,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Matched(Strength, Scope, Option<Strength>),
    Editing,
}

impl Rank {
    const fn strength(self) -> Strength {
        match self {
            Self::Matched(strength, _, _) => strength,
            Self::Editing => Strength::Name,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Hit<T> {
    pub page: SettingsPage,
    pub section: Section<T>,
    pub described: bool,
}

struct Ranked<T> {
    rank: Rank,
    hit: Hit<T>,
}

struct Remaining<'a> {
    words: Vec<&'a str>,
    strength: Strength,
}

impl Remaining<'_> {
    fn after(&self, terms: &Terms) -> Self {
        let mut strength = self.strength;
        let words = self
            .words
            .iter()
            .copied()
            .filter(|word| match terms.strength(word) {
                Some(found) => {
                    strength = strength.min(found);
                    false
                }
                None => true,
            })
            .collect();
        Self { words, strength }
    }
}

fn search_section<T>(
    page: SettingsPage,
    mut section: Section<T>,
    on_page: &Remaining<'_>,
) -> Vec<Ranked<T>> {
    let terms = Terms::named(
        section.title.as_deref().unwrap_or_default(),
        section.keywords,
    );
    let on_section = on_page.after(&terms);
    let rank = if matches!(section.body, Body::Editing(_)) {
        Some(Rank::Editing)
    } else if on_page.words.is_empty() {
        Some(Rank::Matched(
            on_page.strength,
            Scope::Page,
            terms.strength_for(page.label()),
        ))
    } else if on_section.words.is_empty() {
        Some(Rank::Matched(on_section.strength, Scope::Section, None))
    } else {
        None
    };
    if let Some(rank) = rank {
        return vec![Ranked {
            rank,
            hit: Hit {
                page,
                section,
                described: false,
            },
        }];
    }
    let Body::Rows(rows) = section.body else {
        return Vec::new();
    };
    let mut best = None;
    let mut named = Vec::new();
    let mut described = Vec::new();
    for row in rows {
        match &row {
            Row::Accompanying(_) => named.push(row),
            Row::Found { terms, .. } => {
                let on_row = on_section.after(terms);
                if on_row.words.is_empty() {
                    best = best.max(Some(on_row.strength));
                    if on_row.strength == Strength::Description {
                        described.push(row);
                    } else {
                        named.push(row);
                    }
                }
            }
        }
    }
    let Some(best) = best else {
        return Vec::new();
    };
    let by_description = best == Strength::Description;
    section.body = Body::Rows(if by_description {
        described.extend(named);
        described
    } else {
        named
    });
    section.action = None;
    vec![Ranked {
        rank: Rank::Matched(best, Scope::Row, None),
        hit: Hit {
            page,
            section,
            described: by_description,
        },
    }]
}

#[must_use]
pub fn search<T>(query: &str, pages: Vec<Page<T>>) -> Vec<Hit<T>> {
    let query: Vec<String> = words(query).collect();
    if query.is_empty() {
        return Vec::new();
    }
    let every = Remaining {
        words: query.iter().map(String::as_str).collect(),
        strength: Strength::Name,
    };
    let mut found: Vec<Vec<Ranked<T>>> = pages
        .into_iter()
        .map(|page| {
            let on_page = every.after(&Terms::named(page.target.label(), page.keywords));
            page.sections
                .into_iter()
                .flat_map(|section| search_section(page.target, section, &on_page))
                .collect()
        })
        .collect();
    let strongest = found
        .iter()
        .flatten()
        .map(|ranked| ranked.rank.strength())
        .max();
    if strongest.is_some_and(|strength| strength > Strength::Description) {
        for page in &mut found {
            page.retain(|ranked| ranked.rank.strength() > Strength::Description);
        }
    }
    for page in &mut found {
        page.sort_by_key(|ranked| std::cmp::Reverse(ranked.rank));
    }
    found.sort_by_key(|page| std::cmp::Reverse(page.first().map(|ranked| ranked.rank)));
    found
        .into_iter()
        .flatten()
        .map(|ranked| ranked.hit)
        .collect()
}
