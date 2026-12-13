use super::{controller::SettingsController, view::ViewAction};
use aqua_text::StyledSpan;
use std::{cell::RefCell, rc::Rc};

use aqua_ui::element::Element;
use artisan_account::network::CountryCode;
use editor_core::Core;
use editor_speech::{Country, Evidence, Language, Model, Prediction, ranked};
use editor_ui::{carved::Carve, kit::ButtonTone, theme::ArtisanTheme};

use super::ui::{self, Ink};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Signals {
    country: Option<CountryCode>,
    titles: usize,
    latest: Option<artisan_api::Timestamp>,
    prompt: Option<u64>,
}

#[derive(Debug, Default)]
pub(crate) struct SpeechCache(RefCell<Option<(Signals, Option<Prediction>)>>);

impl SpeechCache {
    fn prediction(&self, core: &Core) -> Option<Prediction> {
        let signals = signals(core);
        let mut cached = self.0.borrow_mut();
        match cached.as_ref() {
            Some((seen, prediction)) if *seen == signals => prediction.clone(),
            Some(_) | None => {
                let prediction = predict(core, signals.country.as_ref());
                *cached = Some((signals, prediction.clone()));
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

fn sources(prediction: &Prediction) -> String {
    let phrases: Vec<&str> = prediction
        .sources
        .iter()
        .map(|source| source.phrase())
        .collect();
    match phrases.as_slice() {
        [] => "Guessed from what we know about this computer.".to_owned(),
        [only] => format!("Guessed from your {only}."),
        [head @ .., last] => format!("Guessed from your {} and {last}.", head.join(", ")),
    }
}

fn tongue(theme: &ArtisanTheme, prediction: Option<&Prediction>) -> Element {
    let row = prediction.map_or_else(
        || {
            ui::row(
                theme,
                "Not sure yet",
                "Choose a model by language coverage and download size.",
                None,
            )
        },
        |prediction| ui::row(theme, prediction.tongue.name(), sources(prediction), None),
    );
    ui::section(theme, "Your language", None, ui::card(theme, vec![row]))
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
    let mut spans = vec![
        span(model.coverage.count().to_string(), carve.ink),
        span(" languages in ".into(), carve.ink_dim),
        span(((model.bytes + 500_000) / 1_000_000).to_string(), carve.ink),
        span(" MB. From ".into(), carve.ink_dim),
        span(model.lab.name().into(), carve.ink),
        span(".".into(), carve.ink_dim),
    ];
    if let Some(language) = tongue.filter(|language| model.coverage.supports(*language)) {
        spans.push(span(
            format!(" Supports your tongue, {}.", language.name()),
            carve.ok,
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
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let name = ui::inline(8.0)
        .child(ui::label(theme, model.name))
        .children(recommended.then(|| ui::inset_tag(theme, "Recommended")))
        .build();
    let mut text = ui::stack_gap(3.0)
        .child(name)
        .child(detail(theme, model, tongue));
    let emit = Rc::clone(emit);
    #[cfg(not(target_arch = "wasm32"))]
    let (label, disabled) = {
        use super::downloads::Status;
        match controller.downloads.status(model.id) {
            Status::Available => ("Download".to_owned(), false),
            Status::Downloading(percent) => (format!("{percent}%"), true),
            Status::Downloaded => ("Downloaded".to_owned(), true),
            Status::Failed(message) => {
                text = text.child(ui::typed(theme, ui::DESC, Ink::Danger, message));
                ("Retry".to_owned(), false)
            }
        }
    };
    #[cfg(target_arch = "wasm32")]
    let (label, disabled) = ("Download", false);
    let button = ui::button(
        theme,
        format!("speech-download-{}", model.file),
        label,
        ButtonTone::Neutral,
        disabled,
        move || {
            #[cfg(not(target_arch = "wasm32"))]
            emit(ViewAction::DownloadSpeech(model.id));
            #[cfg(target_arch = "wasm32")]
            emit(ViewAction::OpenUrl(model.browser_url()));
        },
    );
    ui::machine_row(None, text.build(), Some(button), true)
}

pub(super) fn page(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let prediction = controller.speech.prediction(core);
    let language = prediction.as_ref().map(|p| p.tongue);
    #[cfg(not(target_arch = "wasm32"))]
    let models = ranked(language, |model| controller.downloads.eligible(model));
    #[cfg(target_arch = "wasm32")]
    let models = ranked(language, |_| true);
    let mut rows = Vec::new();
    if models.is_empty() {
        rows.push(ui::row(
            theme,
            "No models fit",
            "Check this computer’s memory and free disk space, then reopen Speech.",
            None,
        ));
    } else if language
        .is_some_and(|tongue| !models.iter().any(|model| model.coverage.supports(tongue)))
    {
        rows.push(ui::row(
            theme,
            "No compatible model for your language",
            "Check available memory and storage. The models below support other languages.",
            None,
        ));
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
            emit,
        ));
    }
    ui::column()
        .child(tongue(theme, prediction.as_ref()))
        .child(ui::section(theme, "Models", None, ui::card(theme, rows)))
        .build()
}
