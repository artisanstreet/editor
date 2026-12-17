use super::{ArtisanTheme, Core, Element, Rc, Select, SelectMenu, SettingsController, ViewAction};
use crate::settings::microphone::input;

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

pub(super) fn picker(
    controller: &SettingsController,
    core: &Core,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Section<Element> {
    let change = Rc::clone(emit);
    let open = Rc::clone(emit);
    let selected = input(core);
    let entries = controller.microphone.entries(&selected);
    Select::new(
        "settings-microphone",
        *theme,
        Some(selected),
        entries,
        Rc::clone(&controller.microphone.select),
    )
    .label("Microphone input")
    .on_change(move |input| change(ViewAction::ChooseMicrophone(input)))
    .on_open_change(move |visible| open(ViewAction::MicrophoneMenu(visible)))
    .build()
}
