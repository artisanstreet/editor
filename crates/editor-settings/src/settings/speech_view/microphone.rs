use super::{
    ArtisanTheme, Content, Core, Element, Icon, Ink, Rc, Select, SelectMenu, SettingsController,
    Tone, ViewAction, ui,
};
use crate::settings::microphone::{Preview, input};
use editor_speech::voice::{ModelState, Phase, Reading};

pub fn microphone_menu(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: Rc<dyn Fn(ViewAction)>,
) -> (Element, aqua_ui::popup::PopupOptions) {
    let select = Rc::clone(&emit);
    let selected = input(core);
    let entries = controller.microphone.entries(&selected);
    let (menu, mut options) = SelectMenu::new(
        *theme,
        Some(selected),
        entries,
        Rc::clone(&controller.microphone.select),
        340.0,
    )
    .on_change(move |input| select(ViewAction::ChooseMicrophone(input)))
    .on_open_change(move |open| emit(ViewAction::MicrophoneMenu(open)))
    .into_parts();
    options.placement.align = aqua_ui::overlay::Align::Start;
    (menu, options)
}

fn transcript(theme: &ArtisanTheme, reading: &Reading) -> Element {
    let failure = match (&reading.phase, &reading.model) {
        (Phase::Failed(error), _) => Some(error.to_string()),
        (_, ModelState::Failed(error)) => Some(error.to_string()),
        (
            Phase::Starting | Phase::Listening | Phase::Finishing | Phase::Stopped,
            ModelState::Missing | ModelState::Loading | ModelState::Ready,
        ) => None,
    };
    if let Some(error) = failure {
        return ui::typed(theme, ui::DESC, Ink::Danger, error);
    }
    let spoken = [reading.committed.as_str(), reading.tentative.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !spoken.is_empty() {
        return ui::typed(theme, ui::LABEL, Ink::Plain, spoken);
    }
    let prompt = match (&reading.phase, &reading.model) {
        (_, ModelState::Missing) => "Download a model below to see your words here.",
        (_, ModelState::Loading) => "Loading the model on this computer…",
        (Phase::Finishing, _) => "Finishing your transcript…",
        (Phase::Stopped, _) => "No speech detected. Check the input and try again.",
        (Phase::Starting | Phase::Listening, ModelState::Ready) => "Say a few words to try it out.",
        (Phase::Failed(_), _) | (_, ModelState::Failed(_)) => {
            unreachable!("invariant: a failed test shows its error")
        }
    };
    ui::desc(theme, prompt)
}

fn feed(theme: &ArtisanTheme, reading: &Reading) -> Element {
    let mut content = ui::stack_gap(12.0);
    if reading.phase.active() {
        let peak = reading
            .levels
            .iter()
            .rev()
            .take(4)
            .copied()
            .fold(0.0_f32, f32::max);
        let meter =
            editor_ui::progress::tinted(theme, theme.colors.action_top, f64::from(peak) * 100.0);
        let label = if matches!(reading.phase, Phase::Starting) {
            "Connecting"
        } else {
            "Listening"
        };
        content = content.child(
            ui::inline(12.0)
                .child(ui::inset_tag(theme, label))
                .child(ui::grow(meter))
                .build(),
        );
    }
    ui::block(content.child(transcript(theme, reading)).build())
}

pub(super) fn panel(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let change = Rc::clone(emit);
    let open = Rc::clone(emit);
    let selected = input(core);
    let entries = controller.microphone.entries(&selected);
    let select = Select::new(
        "settings-microphone",
        *theme,
        Some(selected),
        entries,
        Rc::clone(&controller.microphone.select),
    )
    .label("Microphone input")
    .on_change(move |input| change(ViewAction::ChooseMicrophone(input)))
    .on_open_change(move |visible| open(ViewAction::MicrophoneMenu(visible)))
    .build();
    let (label, blocked) = match &controller.microphone.preview {
        Preview::Running { reading, .. } if reading.phase.active() => ("Stop test", false),
        Preview::Running { reading, .. } if matches!(reading.phase, Phase::Finishing) => {
            ("Finishing…", true)
        }
        Preview::Running { .. } | Preview::Failed(_) => ("Test again", false),
        Preview::Idle => ("Test microphone", false),
    };
    let action = Rc::clone(emit);
    let button = ui::carved(
        theme,
        "speech-test",
        Tone::Secondary,
        Content::IconLabel(Icon::Microphone, label.into()),
        blocked,
        move || action(ViewAction::TestMicrophone),
    );
    let controls = if theme.form == editor_ui::form::Form::Narrow {
        ui::stack_gap(10.0).child(select).child(button).build()
    } else {
        ui::inline(16.0)
            .child(ui::grow(select))
            .child(button)
            .build()
    };
    let mut rows = vec![ui::block(controls)];
    match &controller.microphone.preview {
        Preview::Idle => {
            if let Some(message) = controller.microphone.input_problem() {
                rows.push(ui::block(ui::desc(theme, message)));
            }
        }
        Preview::Running { reading, .. } => rows.push(feed(theme, reading)),
        Preview::Failed(error) => {
            rows.push(ui::block(ui::typed(theme, ui::DESC, Ink::Danger, error)));
        }
    }
    ui::section(theme, "Microphone", None, ui::card(theme, rows))
}
