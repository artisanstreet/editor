use super::{
    AnswerCompletion, ComposerAction, ComposerDrain, ComposerEffect, ComposerOwner, ComposerVisible,
};

impl ComposerOwner {
    pub fn answer_wake_mailbox(&self) -> Option<&aqua::mailbox::Mailbox<()>> {
        self.answers.wake_mailbox()
    }

    pub(super) fn send_answer(
        &self,
        host: &editor_core::HostData,
        answer: Option<(artisan_api::ItemId, artisan_api::Answer)>,
        generation: u64,
    ) {
        let Some((item, answer)) = answer else {
            return;
        };
        let client = host.client.clone();
        let host_id = host.id.clone();
        let instance = host.instance();
        let sender = self.answers.sender();
        editor_core::runtime::runtime().spawn(async move {
            let result =
                super::super::questionnaire::QuestionnairePanel::send(&client, &item, &answer)
                    .await;
            sender
                .offer(AnswerCompletion {
                    host: host_id,
                    instance,
                    generation,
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
                || composer.questionnaire.sending.as_ref() != Some(&completion.item)
                || core
                    .host_if_instance(&completion.host, completion.instance)
                    .is_none()
            {
                continue;
            }
            let mut text = composer.editor.borrow().text().to_owned();
            composer
                .questionnaire
                .settled(&completion.item, completion.result.err(), &mut text);
            composer.editor.borrow_mut().set_text(&text);
            effects.push(ComposerEffect::EditorChanged);
        }
        effects
    }

    pub fn drain_async(
        &mut self,
        core: &mut editor_core::Core,
        assets: &aqua::images::ImageAssets,
    ) -> ComposerDrain {
        let revision = self.controller.borrow().editor.borrow().paint_revision();
        let (events, landed) = {
            let mut composer = self.controller.borrow_mut();
            composer.drain_turn_actions(core);
            composer.drain_attachments(core, assets);
            let events = composer.sync(core);
            (events, composer.images_landed_for_waiting_send())
        };
        let mut effects = self.drain_answers(core);
        #[cfg(not(target_arch = "wasm32"))]
        let voice_changed = self.drain_voice(core, &mut effects);
        #[cfg(target_arch = "wasm32")]
        let voice_changed = false;
        if landed {
            effects.extend(
                self.dispatch_with_change(core, ComposerAction::Send, None)
                    .0,
            );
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
