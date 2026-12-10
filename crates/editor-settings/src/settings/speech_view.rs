use std::cell::RefCell;

use aqua_ui::element::Element;
use artisan_account::network::CountryCode;
use editor_assets::AssetId;
use editor_core::Core;
use editor_speech::{Country, Coverage, Evidence, Lab, Language, MODELS, Model, Prediction};
use editor_ui::{
    carved::{
        Carve,
        glyph::{Icon, glyph},
    },
    kit::IconSize,
    theme::ArtisanTheme,
};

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

fn megabytes(bytes: u64) -> u64 {
    (bytes + 500_000) / 1_000_000
}

fn coverage(model: &Model) -> String {
    match model.coverage {
        Coverage::Only(&[language]) => format!("{} only", language.name()),
        coverage @ (Coverage::Only(_) | Coverage::AllExcept(_)) => {
            format!("{} languages", coverage.count())
        }
    }
}

const fn lab_icon(lab: Lab) -> (AssetId, IconSize) {
    match lab {
        Lab::Nvidia => (AssetId::LOBE_NVIDIA, IconSize::Lg),
        Lab::OpenAi => (AssetId::SVGL_OPENAI, IconSize::Md),
    }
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
                "Every model below handles English; Whisper covers almost every language.",
                None,
            )
        },
        |prediction| ui::row(theme, prediction.tongue.name(), sources(prediction), None),
    );
    ui::section(theme, "Your language", None, ui::card(theme, vec![row]))
}

fn supports(theme: &ArtisanTheme, language: Language) -> Element {
    let carve = Carve::of(theme);
    ui::inline(6.0)
        .child(glyph(Icon::Check, 14.0, carve.ok.fade(0.8)))
        .child(ui::typed(
            theme,
            ui::DESC,
            Ink::Success,
            format!("Supports your tongue, {}", language.name()),
        ))
        .build()
}

fn model_row(theme: &ArtisanTheme, model: &Model, prediction: Option<&Prediction>) -> Element {
    let carve = Carve::of(theme);
    let (icon, size) = lab_icon(model.lab);
    let mark = size.glyph(icon, carve.ink.to_reference_paint());
    let recommended = prediction
        .is_some_and(|prediction| editor_speech::recommended(prediction.tongue) == model.id);
    let name = ui::inline(8.0)
        .child(ui::label(theme, model.name))
        .children(recommended.then(|| ui::inset_tag(theme, "Recommended")))
        .build();
    let detail = format!(
        "{} · {} MB · {}",
        model.lab.name(),
        megabytes(model.bytes),
        coverage(model)
    );
    let text = ui::stack_gap(3.0)
        .child(name)
        .children(
            prediction
                .map(|prediction| prediction.tongue)
                .filter(|tongue| model.coverage.supports(*tongue))
                .map(|tongue| supports(theme, tongue)),
        )
        .child(ui::desc(theme, detail))
        .build();
    ui::machine_row(Some(ui::tile(mark)), text, None, true)
}

pub(super) fn page(
    controller: &super::controller::SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
) -> Element {
    let prediction = controller.speech.prediction(core);
    let rows = MODELS
        .iter()
        .map(|model| model_row(theme, model, prediction.as_ref()))
        .collect();
    ui::column()
        .child(tongue(theme, prediction.as_ref()))
        .child(ui::section(theme, "Models", None, ui::card(theme, rows)))
        .build()
}
