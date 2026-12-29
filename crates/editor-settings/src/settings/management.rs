#[cfg(target_arch = "wasm32")]
mod browser_picture;
pub mod picture;
mod view;
pub(crate) use view::{form, sections, title};

use artisan_account::network::{
    passkeys::PasskeyId,
    settings::{Change, Method, SessionId},
};
use editor_core::{Core, Problem};
use editor_ui::text::{Editor, Mode};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Edit {
    Name,
    Username,
    Phone,
    Picture,
    Enroll,
    TurnOff,
    Unlink(Method),
    Passkeys,
    AddPasskey,
    RemovePasskey(PasskeyId),
    Sessions,
    SignOutAll,
    Disable,
    Delete,
}

impl Edit {
    pub(crate) const fn lists(&self) -> bool {
        matches!(self, Self::Passkeys | Self::Sessions)
    }

    #[must_use]
    pub const fn opened_from(&self) -> Option<Self> {
        match self {
            Self::AddPasskey | Self::RemovePasskey(_) => Some(Self::Passkeys),
            Self::SignOutAll => Some(Self::Sessions),
            Self::Name
            | Self::Username
            | Self::Phone
            | Self::Picture
            | Self::Enroll
            | Self::TurnOff
            | Self::Unlink(_)
            | Self::Passkeys
            | Self::Sessions
            | Self::Disable
            | Self::Delete => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    Open(Edit),
    Cancel,
    Dismiss,
    Save,
    Reload,
    EnableEmail,
    Revoke(SessionId),
    Keep,
    Crop(i32, i32, i32),
    #[cfg(target_os = "ios")]
    Picked(Result<Option<std::path::PathBuf>, Problem>),
    #[cfg(target_arch = "wasm32")]
    Picked(Result<picture::Encoded, Problem>),
}

impl Action {
    pub(crate) const fn waits_for_account(&self) -> bool {
        match self {
            Self::Save | Self::Reload | Self::EnableEmail | Self::Revoke(_) | Self::Keep => true,
            Self::Open(edit) => matches!(edit, Edit::AddPasskey),
            Self::Cancel | Self::Dismiss | Self::Crop(..) => false,
            #[cfg(any(target_os = "ios", target_arch = "wasm32"))]
            Self::Picked(_) => false,
        }
    }
}

#[derive(Default)]
pub(crate) struct Form {
    account: Option<String>,
    revision: u64,
    pub(super) edit: Option<Edit>,
    queued: Option<Change>,
    saving: bool,
    pub(super) field: Option<Rc<RefCell<Editor>>>,
    error: Option<Problem>,
    picture: picture::Selection,
    preview: Option<aqua_core::ImageRef>,
}

impl Form {
    pub(super) fn sync(&mut self, core: &mut Core, shown: bool) {
        let profile = core.account().profile().filter(|_| shown);
        let id = profile.map(|p| p.account_id.as_str());
        if self.account.as_deref() != id {
            *self = Self {
                account: id.map(str::to_owned),
                ..Self::default()
            };
            if self.account.is_none() {
                core.account_mut().close_management();
            } else if !core.account().management().busy() {
                core.account_mut().manage(Change::Reload);
            }
        }
        let revision = core.account().management().revision();
        if self.revision != revision {
            if self.saving {
                let next = self.edit.take().and_then(|edit| edit.opened_from());
                self.show(next);
            }
            self.revision = revision;
        }
        if !core.account().management().busy()
            && let Some(change) = self.queued.take()
        {
            core.account_mut().manage(change);
        }
    }

    fn reset(&mut self) {
        self.show(None);
    }

    fn show(&mut self, edit: Option<Edit>) {
        self.edit = edit;
        self.queued = None;
        self.saving = false;
        self.field = None;
        self.error = None;
        self.picture = picture::Selection::Empty;
        self.preview = None;
    }

    fn open(&mut self, core: &mut Core, edit: &Edit, wake: aqua::mailbox::Sender<()>) {
        self.reset();
        let Some(profile) = core.account().profile() else {
            return;
        };
        if *edit == Edit::AddPasskey && !profile.totp_enrolled {
            self.show(edit.opened_from());
            let name = core.device_name().to_owned();
            core.account_mut().add_passkey(name, None);
            return;
        }
        let initial = match edit {
            Edit::Name => Some(profile.display_name.as_str()),
            Edit::Username => Some(profile.username.as_deref().unwrap_or("")),
            Edit::Phone => Some(
                core.account()
                    .management()
                    .settings()
                    .and_then(|s| s.phone.as_deref())
                    .unwrap_or(""),
            ),
            Edit::Unlink(_) | Edit::RemovePasskey(_) | Edit::Delete if profile.totp_enrolled => {
                Some("")
            }
            Edit::TurnOff | Edit::Enroll | Edit::AddPasskey => Some(""),
            Edit::Picture
            | Edit::Disable
            | Edit::Delete
            | Edit::Unlink(_)
            | Edit::Passkeys
            | Edit::RemovePasskey(_)
            | Edit::Sessions
            | Edit::SignOutAll => None,
        };
        self.field =
            initial.map(|value| Rc::new(RefCell::new(Editor::new(value, Mode::SingleLine))));
        self.edit = Some(edit.clone());
        if *edit == Edit::Enroll {
            if core.account().management().busy() {
                self.queued = Some(Change::Enroll);
            } else {
                core.account_mut().manage(Change::Enroll);
            }
        }
        if *edit == Edit::Picture {
            match picture::choose(wake) {
                Ok(Some(value)) => self.picture = value,
                Ok(None) => self.reset(),
                Err(problem) => {
                    self.reset();
                    self.error = Some(problem);
                }
            }
        }
    }

    pub(super) fn act(&mut self, core: &mut Core, action: Action, wake: aqua::mailbox::Sender<()>) {
        if (core.account().management().busy() && action.waits_for_account())
            || self.account.as_deref()
                != core
                    .account()
                    .profile()
                    .map(|profile| profile.account_id.as_str())
        {
            return;
        }
        self.error = None;
        match action {
            Action::Open(edit) => self.open(core, &edit, wake),
            Action::Cancel => {
                let next = self.edit.as_ref().and_then(Edit::opened_from);
                self.leave(core, next);
            }
            Action::Dismiss => self.leave(core, None),
            Action::Reload => {
                let next = self.edit.take().filter(Edit::lists);
                self.show(next);
                reload(core);
            }
            Action::EnableEmail => core.account_mut().manage(Change::EnableEmail),
            Action::Revoke(id) => core.account_mut().manage(Change::Revoke(id)),
            Action::Keep => core.account_mut().manage(Change::CancelDeletion),
            Action::Crop(x, y, zoom) => {
                if let picture::Selection::Ready(picture) = &mut self.picture {
                    picture.adjust(x, y, zoom);
                    self.preview = None;
                }
            }
            Action::Save => self.save(core),
            #[cfg(target_os = "ios")]
            Action::Picked(chosen) => match chosen {
                Ok(Some(path)) => self.picture = picture::Selection::load(path, wake),
                Ok(None) => self.reset(),
                Err(problem) => {
                    self.reset();
                    self.error = Some(problem);
                }
            },
            #[cfg(target_arch = "wasm32")]
            Action::Picked(chosen) if self.edit == Some(Edit::Picture) => {
                match chosen.and_then(|encoded| encoded.decode()) {
                    Ok(picture) => self.picture = picture::Selection::Ready(picture),
                    Err(problem) => {
                        self.reset();
                        self.error = Some(problem);
                    }
                }
            }
            #[cfg(target_arch = "wasm32")]
            Action::Picked(_) => {}
        }
    }

    fn leave(&mut self, core: &mut Core, next: Option<Edit>) {
        let refresh =
            self.edit == Some(Edit::Enroll) || core.account().management().problem().is_some();
        self.show(next);
        if refresh {
            reload(core);
        }
    }

    fn save(&mut self, core: &mut Core) {
        let Some(edit) = self.edit.clone() else {
            return;
        };
        let value = self
            .field
            .as_ref()
            .map(|field| field.borrow().text().trim().to_owned());
        let text = value.as_deref().unwrap_or("");
        let change = match edit {
            Edit::Name if text.is_empty() || text.chars().count() > 120 => {
                Err("Enter a display name of up to 120 characters.")
            }
            Edit::Name => Ok(Change::Name(text.to_owned())),
            Edit::Username => username(text).map(Change::Username),
            Edit::Phone => phone(text).map(Change::Phone),
            Edit::Picture => match self.picture.chosen().map(picture::Picture::encode) {
                None => return,
                Some(Ok(jpeg)) => Ok(Change::Avatar(jpeg)),
                Some(Err(error)) => {
                    self.error = Some(error);
                    return;
                }
            },
            Edit::SignOutAll => {
                self.reset();
                core.account_mut().sign_out_everywhere();
                return;
            }
            Edit::Passkeys | Edit::Sessions => {
                unreachable!("invariant: {edit:?} lists entries and has nothing to save")
            }
            Edit::Disable => Ok(Change::DisableAccount),
            Edit::Enroll
            | Edit::TurnOff
            | Edit::Delete
            | Edit::Unlink(_)
            | Edit::AddPasskey
            | Edit::RemovePasskey(_)
                if value.is_some()
                    && (text.len() != 6 || !text.bytes().all(|b| b.is_ascii_digit())) =>
            {
                Err("Enter the six digits from your authenticator.")
            }
            Edit::Enroll => Ok(Change::Confirm(text.to_owned())),
            Edit::TurnOff => Ok(Change::DisableTotp(text.to_owned())),
            Edit::AddPasskey => {
                let name = core.device_name().to_owned();
                core.account_mut().add_passkey(name, value);
                self.saving = true;
                return;
            }
            Edit::RemovePasskey(id) => Ok(Change::RemovePasskey(id, value)),
            Edit::Delete => Ok(Change::Delete(value)),
            Edit::Unlink(method) => Ok(Change::Unlink(method, value)),
        };
        match change {
            Ok(change) => {
                core.account_mut().manage(change);
                self.saving = true;
            }
            Err(message) => self.error = Some(Problem::new(message)),
        }
    }
}

fn reload(core: &mut Core) {
    core.account_mut().manage(Change::Reload);
    core.account_mut().refresh();
}

pub fn username(value: &str) -> Result<String, &'static str> {
    let name = value.trim().trim_start_matches('@').to_ascii_lowercase();
    if name.len() <= 32
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        Ok(name)
    } else {
        Err("Use up to 32 letters, numbers, underscores or hyphens. Start with a letter or number.")
    }
}

pub fn phone(value: &str) -> Result<Option<String>, &'static str> {
    let number: String = value
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '(' | ')' | '.' | '-'))
        .collect();
    if value.trim().is_empty() {
        Ok(None)
    } else if let Some(digits) = number.strip_prefix('+')
        && (8..=15).contains(&digits.len())
        && !digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        Ok(Some(number))
    } else {
        Err("Include your country code, for example +47 123 45 678.")
    }
}
