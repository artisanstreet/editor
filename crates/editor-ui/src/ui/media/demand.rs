use std::rc::Rc;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Visibility {
    #[default]
    Hidden,
    Visible,
    Leaving,
}

#[derive(Clone, Default)]
pub(crate) struct PreviewDemand(Rc<std::cell::Cell<Visibility>>);

impl PreviewDemand {
    pub(crate) fn request(&self) -> bool {
        self.0.replace(Visibility::Visible) != Visibility::Visible
    }

    pub(crate) fn poll(&self) -> Visibility {
        let state = self.0.get();
        if state == Visibility::Leaving {
            self.0.set(Visibility::Hidden);
        }
        state
    }

    pub(crate) fn probe(&self, mailbox: &aqua::mailbox::Mailbox<()>) -> aqua_ui::element::Element {
        self.observe(super::wake_on(mailbox))
    }

    pub(crate) fn update(&self, visible: bool, wake: &aqua::mailbox::Wake) {
        let changed = match (visible, self.0.get()) {
            (true, _) => self.request(),
            (false, Visibility::Visible) => {
                self.0.set(Visibility::Leaving);
                true
            }
            (false, Visibility::Hidden | Visibility::Leaving) => false,
        };
        if changed {
            wake();
        }
    }

    pub(crate) fn observe(&self, wake: aqua::mailbox::Wake) -> aqua_ui::element::Element {
        let demand = self.clone();
        crate::ui::media_frame::preview_probe(move |visible| demand.update(visible, &wake))
    }
}

#[derive(Default)]
pub(crate) struct ActivePreview {
    pub(crate) demand: PreviewDemand,
    lease: std::cell::RefCell<Option<super::resource_cache::ViewLease>>,
}

impl ActivePreview {
    pub(crate) fn poll(
        &self,
        acquire: impl FnOnce() -> super::resource_cache::ViewLease,
    ) -> Visibility {
        let state = self.demand.poll();
        match state {
            Visibility::Visible => {
                self.lease.borrow_mut().get_or_insert_with(acquire);
            }
            Visibility::Leaving => {
                self.lease.borrow_mut().take();
            }
            Visibility::Hidden => {}
        }
        state
    }
}
