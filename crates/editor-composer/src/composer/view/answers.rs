use super::{
    AnswerCompletion, ComposerAction, ComposerDrain, ComposerEffect, ComposerOwner, ComposerVisible,
};

use crate::composer::draft_session::Timing;

impl ComposerOwner {
    pub fn answer_wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.answers.wake_mailbox()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn picked_files_wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.browser_files
            .as_ref()
            .and_then(super::super::browser_files::BrowserFiles::wake_mailbox)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn attach_browser_files(&self, files: Vec<web_sys::File>) -> bool {
        let controller = self.controller.borrow();
        let accepting = controller.draft_editable() && !controller.questionnaire.writing_answer();
        match self.browser_files.as_ref().filter(|_| accepting) {
            Some(reader) => {
                reader.read(files);
                true
            }
            None => false,
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn attach_picked_files(&mut self, core: &editor_core::Core) {
        let Some(files) = &mut self.browser_files else {
            return;
        };
        let picked = files.drain();
        let mut composer = self.controller.borrow_mut();
        let host = core
            .host(composer.target.host())
            .filter(|host| composer.matches_host(host));
        for file in picked {
            composer.attach(host, file);
        }
    }

    pub(super) fn send_answer(
        &self,
        host: &editor_core::HostData,
        answer: Option<(artisan_api::ItemId, artisan_api::Answer)>,
        composer: &super::super::controller::Composer,
    ) {
        let Some((item, answer)) = answer else {
            return;
        };
        let generation = composer.generation();
        let attempt = composer.questionnaire.attempt;
        let client = host.client.clone();
        let host_id = host.id.clone();
        let instance = host.instance();
        let sender = self.answers.sender();
        editor_core::runtime::runtime().spawn(async move {
            let result = client.answer(&item, &answer).await;
            sender
                .offer(AnswerCompletion {
                    host: host_id,
                    instance,
                    generation,
                    attempt,
                    item,
                    result,
                })
                .await;
        });
    }

    fn drain_answers(&mut self, core: &editor_core::Core) -> Vec<ComposerEffect> {
        let mut effects = Vec::new();
        for completion in self.answers.drain() {
            let mut composer = self.controller.borrow_mut();
            if composer.target.host() != &completion.host
                || composer.generation() != completion.generation
                || core
                    .host_if_instance(&completion.host, completion.instance)
                    .is_none()
            {
                continue;
            }
            let mut text = composer.editor.borrow().text().to_owned();
            if composer.questionnaire.settled(
                &completion.item,
                completion.attempt,
                completion.result.err(),
                &mut text,
            ) {
                composer.editor.borrow_mut().set_text(&text);
                effects.push(ComposerEffect::EditorChanged);
            }
        }
        effects
    }

    pub fn drain_async(
        &mut self,
        core: &mut editor_core::Core,
        assets: &aqua::images::ImageAssets,
    ) -> ComposerDrain {
        let revision = self.controller.borrow().editor.borrow().paint_revision();
        #[cfg(target_arch = "wasm32")]
        self.attach_picked_files(core);
        let (events, landed) = {
            let mut composer = self.controller.borrow_mut();
            composer.drain_turn_actions(core);
            composer.drain_attachments(core, assets);
            composer.drain_uploads();
            let events = composer.sync(core);
            (events, composer.attachments_landed_for_waiting_send())
        };
        let mut effects = self.drain_answers(core);
        #[cfg(not(target_arch = "wasm32"))]
        let voice_changed = self.drain_voice(core, &mut effects);
        #[cfg(target_arch = "wasm32")]
        let voice_changed = false;
        if let Some(timing) = landed {
            let action = match timing {
                Timing::Now => ComposerAction::Send,
                Timing::AfterTurn => ComposerAction::Queue,
            };
            effects.extend(self.dispatch_with_change(core, action, None).0);
        }
        {
            let mut composer = self.controller.borrow_mut();
            let host = composer.target.host().clone();
            effects.extend(
                composer
                    .take_failed_stops()
                    .into_iter()
                    .map(|thread| ComposerEffect::StopFailed(host.clone(), thread)),
            );
        }
        if self.controller.borrow_mut().take_opened_queued() {
            effects.push(ComposerEffect::FocusQueued);
        }
        let edited_here = self.controller.borrow().editor.borrow().paint_revision() != revision;
        let visible = ComposerVisible::capture(&self.controller.borrow());
        let changed =
            voice_changed || edited_here || !self.last_visible.borrow().same_chrome(&visible);
        *self.last_visible.borrow_mut() = visible;
        ComposerDrain {
            events,
            effects,
            changed,
        }
    }
}
