use std::{cell::RefCell, rc::Rc};

pub struct SignInForm {
    pub email: Rc<RefCell<editor_ui::text::editor::Editor>>,
    pub second_factor: Rc<RefCell<editor_ui::text::editor::Editor>>,
}

impl Default for SignInForm {
    fn default() -> Self {
        use editor_ui::text::editor::{Editor, Mode};
        Self {
            email: Rc::new(RefCell::new(Editor::new("", Mode::SingleLine))),
            second_factor: Rc::new(RefCell::new(Editor::new("", Mode::SingleLine))),
        }
    }
}

impl SignInForm {
    pub(crate) fn request_link(&self, core: &mut editor_core::Core) {
        let device_name = core.device_name().to_owned();
        core.account_mut()
            .request_link(self.email.borrow().text(), device_name);
    }

    pub(crate) fn finish_sign_in(&self, core: &mut editor_core::Core) {
        let factor = editor_core::account::SecondFactor::parse(self.second_factor.borrow().text());
        core.account_mut().finish_sign_in(factor);
        self.second_factor.borrow_mut().set_text("");
    }
}

pub(super) fn finish_approved_upgrade(core: &mut editor_core::Core) -> bool {
    let approved = core.account().upgrading()
        && matches!(
            core.account().phase(),
            editor_core::AccountPhase::EmailApproved { approval, rejected: None }
                if !approval.challenge.needs_code()
        );
    if approved {
        core.account_mut().finish_sign_in(None);
    }
    approved
}

impl std::fmt::Debug for SignInForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignInForm").finish_non_exhaustive()
    }
}
