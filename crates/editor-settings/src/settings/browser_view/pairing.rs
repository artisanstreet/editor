use super::{ADD, ViewAction, browser_host, can_pair, ui};
use aqua_ui::element::{Element, Key};
use artisan_api::BrowserPairCode;
use editor_core::{BrowserPairing, Core, HostData, HostInstance};
use editor_ui::{
    dialog::{Dialog, DialogHost},
    kit::{ButtonTone, Space, Spaced},
    theme::ArtisanTheme,
};
use std::rc::Rc;

const DEFAULT_ADDRESS: &str = "127.0.0.1:47901";

#[derive(Default, Debug)]
pub struct PairingDialog {
    mounted: Option<(HostInstance, DialogHost)>,
}

impl PairingDialog {
    pub fn dispose(&mut self, app: &mut aqua::UiApp) {
        if let Some((_, dialog)) = self.mounted.take() {
            dialog.dispose(app);
        }
    }

    pub fn sync(&self, app: &mut aqua::UiApp) {
        if let Some((_, dialog)) = &self.mounted {
            dialog.sync(app);
        }
    }

    pub fn mount(
        &mut self,
        app: &mut aqua::UiApp,
        core: &Core,
        theme: &ArtisanTheme,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) {
        let Some(host) = browser_host(core) else {
            self.dispose(app);
            return;
        };
        let Some(content) = content(host, theme, emit) else {
            self.dispose(app);
            return;
        };
        let instance = host.instance();
        if let Some((current, dialog)) = &self.mounted
            && *current == instance
            && dialog.is_open(app)
        {
            dialog.set_theme(*theme);
            if let Err(error) = dialog.refresh_content(app, content) {
                tracing::warn!(error = %diagnostics::chain(&error), "could not refresh browser pairing");
            }
            return;
        }
        self.dispose(app);
        let Some(owner) = app
            .tree()
            .sole_node_with_key(aqua_ui::tree::hash_key(Key::from(ADD)))
        else {
            return;
        };
        let send = Rc::clone(emit);
        let panel = Dialog::new("settings-browser-dialog", *theme, "Add a browser", content)
            .max_width(424.0)
            .on_dismiss(move |_| send(ViewAction::DismissBrowserPairing(instance)));
        match DialogHost::open(app, owner, panel) {
            Ok(dialog) => self.mounted = Some((instance, dialog)),
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not open browser pairing");
                emit(ViewAction::DismissBrowserPairing(instance));
            }
        }
    }
}

fn content(
    host: &HostData,
    theme: &ArtisanTheme,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Option<Element> {
    let pairing = host.browser_pairing();
    let body = match &pairing {
        BrowserPairing::Idle => return None,
        BrowserPairing::Requesting => return Some(ui::desc(theme, "Getting a pairing code…")),
        BrowserPairing::Showing(code) => code_block(theme, code, emit),
        BrowserPairing::Expired => {
            ui::desc(theme, "This code has expired. Get a new code to continue.")
        }
        BrowserPairing::Failed(problem) => {
            ui::problem(theme, "settings-browser-pair-error", problem).build()
        }
    };
    let instance = host.instance();
    let send = Rc::clone(emit);
    let copyable = matches!(pairing, BrowserPairing::Showing(_)) && !cfg!(target_arch = "wasm32");
    let mut actions = ui::actions().child(ui::button(
        theme,
        "settings-browser-new-code",
        "New code",
        if copyable {
            ButtonTone::Neutral
        } else {
            ButtonTone::Primary
        },
        !can_pair(host),
        move || send(ViewAction::PairBrowser(instance)),
    ));
    if let BrowserPairing::Showing(code) = pairing
        && copyable
    {
        let copy = Rc::clone(emit);
        actions = actions.child(ui::button(
            theme,
            "settings-browser-copy-code",
            "Copy code",
            ButtonTone::Primary,
            false,
            move || copy(ViewAction::CopyText(code.code.clone())),
        ));
    }
    Some(
        ui::stack_gap(16.0)
            .padded(Space::S8)
            .child(body)
            .child(actions.build())
            .build(),
    )
}

fn code_block(
    theme: &ArtisanTheme,
    code: &BrowserPairCode,
    emit: &Rc<dyn Fn(ViewAction)>,
) -> Element {
    let instruction = match editor_ui::local_time::time(code.expires_at) {
        Some(time) => {
            format!("Enter this code in Artisan Editor for Browsers. It expires at {time}.")
        }
        None => "Enter this code in Artisan Editor for Browsers.".to_owned(),
    };
    let mut content = ui::stack_gap(14.0)
        .child(ui::desc(theme, instruction))
        .child(ui::otp(theme, &code.code));
    if code.address != DEFAULT_ADDRESS {
        let mut address = ui::inline(8.0)
            .child(ui::desc(theme, "Forge address"))
            .child(ui::code_pill(theme, &code.address));
        if !cfg!(target_arch = "wasm32") {
            let copy = Rc::clone(emit);
            let value = code.address.clone();
            address = address.child(ui::button(
                theme,
                "settings-browser-copy-address",
                "Copy address",
                ButtonTone::Quiet,
                false,
                move || copy(ViewAction::CopyText(value.clone())),
            ));
        }
        content = content.child(address.build());
    }
    content.build()
}
