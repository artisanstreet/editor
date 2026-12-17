use super::{
    controller::SettingsController,
    search::{Body, Row, Section},
    view::ViewAction,
};
use aqua_text::StyledSpan;
use std::{cell::RefCell, rc::Rc};

use aqua_ui::element::Element;
use artisan_account::network::CountryCode;
use editor_core::Core;
use editor_speech::{Country, Evidence, Language, Model, Prediction, ranked};
use editor_ui::{
    carved::{
        Carve,
        button::{Content, Tone},
        glyph::Icon,
    },
    select::{Select, SelectEntry, SelectMenu},
    theme::ArtisanTheme,
};
mod flags;
#[cfg(not(target_arch = "wasm32"))]
mod microphone;
#[cfg(not(target_arch = "wasm32"))]
pub use microphone::microphone_menu;

use super::ui;
#[cfg(not(target_arch = "wasm32"))]
use super::{search::Detail, ui::Ink};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Signals {
    country: Option<CountryCode>,
    titles: usize,
    latest: Option<artisan_api::Timestamp>,
    prompt: Option<u64>,
}

#[derive(Default)]
pub(crate) struct SpeechCache {
    prediction: RefCell<Option<(Signals, Option<Language>)>>,
    banner: Option<flags::Banner>,
}

impl SpeechCache {
    pub(super) fn language(&self, core: &Core) -> Option<Language> {
        core.settings()
            .get("speech_language")
            .and_then(serde_json::Value::as_str)
            .and_then(Language::from_code)
            .or_else(|| self.predicted(core))
    }

    pub(super) fn predicted(&self, core: &Core) -> Option<Language> {
        let signals = signals(core);
        let mut cached = self.prediction.borrow_mut();
        match cached.as_ref() {
            Some((seen, prediction)) if *seen == signals => *prediction,
            Some(_) | None => {
                let prediction = predict(core, signals.country.as_ref()).map(|p| p.tongue);
                *cached = Some((signals, prediction));
                prediction
            }
        }
    }
}

fn titles(core: &Core) -> impl Iterator<Item = &artisan_api::Thread> {
    core.hosts().flat_map(|(_, host)| {
        host.threads
            .values()
            .filter(|thread| thread.parent_thread_id.is_none() && thread.title.is_some())
    })
}

fn signals(core: &Core) -> Signals {
    Signals {
        country: core
            .account()
            .profile()
            .and_then(|profile| profile.country.clone()),
        titles: titles(core).count(),
        latest: titles(core).map(|thread| thread.updated_at).max(),
        prompt: core
            .hosts()
            .filter_map(|(_, host)| host.global_prompt.as_ref())
            .map(|prompt| prompt.version)
            .max(),
    }
}

fn predict(core: &Core, country: Option<&CountryCode>) -> Option<Prediction> {
    let mut evidence: Vec<Evidence> = editor_speech::system::evidence().to_vec();
    let country = country.map(|code| {
        Country::from_alpha2(code.as_str())
            .expect("invariant: an account country code is two uppercase letters")
    });
    evidence.extend(country.map(Evidence::Location));
    let hints: Vec<Language> = evidence
        .iter()
        .flat_map(|item| match item {
            Evidence::SystemLanguage { language, .. }
            | Evidence::RegionalFormat(language)
            | Evidence::Keyboard { language, .. }
            | Evidence::Writing { language, .. } => vec![*language],
            Evidence::Location(country) => country
                .spoken()
                .iter()
                .map(|(language, _)| *language)
                .collect(),
        })
        .collect();
    let titles = titles(core).filter_map(|thread| thread.title.as_deref());
    let prompts = core
        .hosts()
        .filter_map(|(_, host)| host.global_prompt.as_deref())
        .map(|prompt| prompt.text.as_str());
    evidence.extend(editor_speech::writing::evidence(
        titles.chain(prompts),
        &hints,
    ));
    editor_speech::predict(&evidence)
}

fn entries(predicted: Option<Language>) -> Vec<SelectEntry<Language>> {
    let mut languages = Language::ALL.to_vec();
    languages.sort_unstable_by_key(|language| (Some(*language) != predicted, language.name()));
    languages
        .into_iter()
        .map(|language| SelectEntry::item(language, language.name()))
        .collect()
}

pub fn speech_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> (Element, aqua_ui::popup::PopupOptions) {
    let change = Rc::clone(&emit);
    let (menu, mut options) = SelectMenu::new(
        *theme,
        controller.speech.language(core),
        entries(controller.speech.predicted(core)),
        Rc::clone(&controller.speech_select),
        235.0,
    )
    .on_change(move |language| change(ViewAction::Speak(language)))
    .on_open_change(move |open| emit(ViewAction::SpeechMenu(open)))
    .into_parts();
    options.placement.align = aqua_ui::overlay::Align::Start;
    (menu, options)
}

fn tongue(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    language: Option<Language>,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let predicted = controller.speech.predicted(core);
    let change = Rc::clone(emit);
    let open = Rc::clone(emit);
    let select = Select::new(
        "settings-speech-language",
        *theme,
        language,
        entries(predicted),
        Rc::clone(&controller.speech_select),
    )
    .label("Speech language")
    .on_change(move |language| change(ViewAction::Speak(language)))
    .on_open_change(move |visible| open(ViewAction::SpeechMenu(visible)))
    .build_with_trigger(ui::language_button(
        theme,
        language.map_or("Choose a language", Language::name),
    ));
    let body = match language {
        None => "Which language do you speak?",
        Some(chosen) if Some(chosen) == predicted => "Is that correct?",
        Some(_) => "Because you said so.",
    };
    ui::language_card(
        theme,
        select,
        body,
        controller
            .speech
            .banner
            .as_ref()
            .map(|banner| (&banner.field, banner.aspect)),
    )
}

fn detail(theme: &ArtisanTheme, model: Model, tongue: Option<Language>) -> Element {
    let carve = Carve::of(theme);
    let style = ui::DESC.style(theme);
    let span = |value: String, color: editor_ui::theme::Oklch| {
        let color = color.to_reference_text_color();
        StyledSpan::new(value, style.clone()).hsl_color([
            color.hue_degrees,
            color.saturation,
            color.lightness,
            color.alpha,
        ])
    };
    let mut spans = vec![span(
        format!(
            "{} languages in {} MB. From {}.",
            model.coverage.count(),
            (model.bytes + 500_000) / 1_000_000,
            model.lab.name()
        ),
        carve.ink_dim,
    )];
    if let Some(language) = tongue.filter(|language| model.coverage.supports(*language)) {
        spans.push(span(
            format!(" Supports your tongue, {}.", language.name()),
            carve.ink,
        ));
    }
    let text = spans
        .iter()
        .map(|span| span.text.as_str())
        .collect::<String>();
    ui::DESC
        .text(theme, carve.ink_dim, text)
        .spans(spans)
        .wrap(true)
        .build()
}

fn model_row(
    controller: &SettingsController,
    theme: &ArtisanTheme,
    model: Model,
    tongue: Option<Language>,
    recommended: bool,
    selected: bool,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Row<Element> {
    let name = ui::inline(8.0)
        .child(ui::label(theme, model.name))
        .children(recommended.then(|| ui::inset_tag(theme, "Recommended")))
        .build();
    let text = ui::stack_gap(3.0)
        .child(name)
        .child(detail(theme, model, tongue));
    let emit = Rc::clone(emit);
    #[cfg(not(target_arch = "wasm32"))]
    let mut text = text;
    #[cfg(not(target_arch = "wasm32"))]
    let (content, disabled) = {
        use super::downloads::Status;
        match controller.downloads.status(model.id) {
            Status::Available => (
                Content::Icon(Icon::Download, format!("Download {}", model.name)),
                false,
            ),
            Status::Downloading(percent) => (Content::Label(format!("{percent}%")), true),
            Status::Downloaded if selected => (Content::Label("Selected".into()), true),
            Status::Downloaded => (Content::Label("Use model".into()), false),
            Status::Failed(message) => {
                text = text.child(ui::typed(theme, ui::DESC, Ink::Danger, message));
                (Content::IconLabel(Icon::Download, "Retry".into()), false)
            }
        }
    };
    #[cfg(target_arch = "wasm32")]
    let (_controller, _selected) = (controller, selected);
    #[cfg(target_arch = "wasm32")]
    let (content, disabled) = (
        Content::Icon(Icon::Download, format!("Download {}", model.name)),
        false,
    );
    let button = ui::carved(
        theme,
        format!("speech-download-{}", model.file),
        if disabled {
            Tone::Secondary
        } else {
            Tone::Horizon
        },
        content,
        disabled,
        move || {
            #[cfg(not(target_arch = "wasm32"))]
            emit(ViewAction::DownloadSpeech(model.id));
            #[cfg(target_arch = "wasm32")]
            emit(ViewAction::OpenUrl(model.browser_url()));
        },
    );
    Row::custom(
        model.name,
        "transcription download",
        vec![ui::machine_row(None, text.build(), Some(button), true)],
    )
}

pub(super) fn body(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    let language = controller.speech.language(core);
    #[cfg(not(target_arch = "wasm32"))]
    let models = ranked(language, |model| controller.downloads.eligible(model));
    #[cfg(target_arch = "wasm32")]
    let models = ranked(language, |_| true);
    #[cfg(not(target_arch = "wasm32"))]
    let selected = super::microphone::selected(core, &controller.downloads);
    #[cfg(target_arch = "wasm32")]
    let selected = None;
    let mut rows = Vec::new();
    if models.is_empty() {
        rows.push(Row::Accompanying(ui::row(
            theme,
            "No models fit",
            "Check this computer’s memory and free disk space, then reopen Speech.",
            None,
        )));
    } else if language
        .is_some_and(|tongue| !models.iter().any(|model| model.coverage.supports(tongue)))
    {
        rows.push(Row::Accompanying(ui::row(
            theme,
            "No compatible model for your language",
            "Check available memory and storage. The models below support other languages.",
            None,
        )));
    }
    for (index, model) in models.into_iter().enumerate() {
        let recommended =
            index == 0 && language.is_some_and(|tongue| model.coverage.supports(tongue));
        rows.push(model_row(
            controller,
            theme,
            model,
            language,
            recommended,
            selected == Some(model),
            emit,
        ));
    }
    vec![
        Section::new(
            None,
            "language tongue",
            Body::Whole(tongue(controller, core, theme, language, emit)),
        ),
        #[cfg(not(target_arch = "wasm32"))]
        microphone::panel(controller, core, theme, emit),
        Section::rows("Models", rows),
    ]
}

pub(super) fn page(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Vec<Section<Element>> {
    let sections = body(controller, core, theme, emit);
    #[cfg(not(target_arch = "wasm32"))]
    let mut sections = sections;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let change = Rc::clone(emit);
        let enabled = core
            .settings()
            .get("voice_enabled")
            .and_then(serde_json::Value::as_bool)
            == Some(true);
        let toggle = editor_ui::switch::Switch::new("settings-voice", *theme, enabled, "Voice")
            .on_change(move |enabled| change(ViewAction::SetVoice(enabled)))
            .build();
        sections.insert(
            0,
            Section::new(
                None,
                "",
                Body::Rows(vec![Row::described(
                    "Voice",
                    "dictate",
                    "Dictate messages on this computer.",
                    Detail::Shown,
                    Some(toggle),
                )]),
            ),
        );
    }
    sections
}
