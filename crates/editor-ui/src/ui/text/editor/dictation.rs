use super::{EditOutcome, Editor};
use std::ops::Range;

#[derive(Clone, Copy, Debug)]
enum Placement {
    OverSelection,
    AtCaret,
}

#[derive(Clone, Debug)]
struct Phrase {
    range: Range<usize>,
    confirmed: usize,
    extends_undo: bool,
}

#[derive(Clone, Debug)]
enum State {
    Ready(Placement),
    Phrase(Phrase),
    Interrupted,
}

#[derive(Clone, Debug)]
pub(super) struct Dictation(State);

impl Dictation {
    fn follow(&mut self, edited: &Range<usize>, added: usize) {
        let State::Phrase(phrase) = &mut self.0 else {
            return;
        };
        phrase.extends_undo = false;
        if edited.end <= phrase.range.start {
            let shift = |at: usize| at - edited.len() + added;
            phrase.range = shift(phrase.range.start)..shift(phrase.range.end);
            phrase.confirmed = shift(phrase.confirmed);
        } else if edited.start <= phrase.range.end {
            self.0 = State::Interrupted;
        }
    }
}

impl Editor {
    pub fn start_dictation(&mut self) {
        self.dictation = Some(Dictation(State::Ready(Placement::OverSelection)));
    }

    pub fn end_dictation(&mut self) {
        self.finish_phrase();
        self.dictation = None;
    }

    pub fn dictating(&self) -> bool {
        self.dictation.is_some()
    }

    pub fn take_interruption(&mut self) -> bool {
        match &mut self.dictation {
            Some(Dictation(state @ State::Interrupted)) => {
                *state = State::Ready(Placement::AtCaret);
                true
            }
            Some(Dictation(State::Ready(_) | State::Phrase(_))) | None => false,
        }
    }

    pub fn finish_phrase(&mut self) {
        if self.provisional_range().is_some() {
            self.paint_revision = self.paint_revision.wrapping_add(1);
        }
        if let Some(Dictation(state @ State::Phrase(_))) = &mut self.dictation {
            *state = State::Ready(Placement::AtCaret);
        }
    }

    pub fn provisional_range(&self) -> Option<Range<usize>> {
        match &self.dictation {
            Some(Dictation(State::Phrase(phrase))) => {
                Some(phrase.confirmed..phrase.range.end).filter(|range| !range.is_empty())
            }
            Some(Dictation(State::Ready(_) | State::Interrupted)) | None => None,
        }
    }

    pub fn dictate(&mut self, words: &str, confirmed: usize) -> EditOutcome {
        if self.disabled || self.composition.is_some() || words.is_empty() {
            return EditOutcome::Unchanged;
        }
        let (range, extends_undo) = match &self.dictation {
            None | Some(Dictation(State::Interrupted)) => return EditOutcome::Unchanged,
            Some(Dictation(State::Ready(Placement::OverSelection))) => {
                (self.selection.clone(), false)
            }
            Some(Dictation(State::Ready(Placement::AtCaret))) => {
                (self.selection.end..self.selection.end, false)
            }
            Some(Dictation(State::Phrase(phrase))) => (phrase.range.clone(), phrase.extends_undo),
        };
        let lead = if self
            .source_slice(0..range.start)
            .chars()
            .next_back()
            .is_some_and(|ch| !ch.is_whitespace() && !matches!(ch, '(' | '[' | '{' | '“' | '‘'))
        {
            " "
        } else {
            ""
        };
        let tail = if self
            .source_slice(range.end..self.text.len())
            .chars()
            .next()
            .is_some_and(char::is_alphanumeric)
        {
            " "
        } else {
            ""
        };
        let text = format!("{lead}{words}{tail}");
        if !self.reserve_edit(range.len(), text.len()) {
            return EditOutcome::LimitReached;
        }
        let written = range.start..range.start + text.len();
        let changed = self.source_slice(range.clone()) != text;
        if changed {
            match self.undo.last_mut() {
                Some(edit) if extends_undo => edit.range.end = written.end,
                Some(_) | None => self.record(self.inverse(&range, text.len())),
            }
            let replaces_selection = self.selection == range;
            self.text.replace_range(range.clone(), &text);
            *self.token_cache.get_mut() = None;
            self.typing_group_end = None;
            self.vertical_goal_column = None;
            if replaces_selection {
                self.selection = written.end..written.end;
                self.reversed = false;
                self.anchor = None;
                self.drag_origin = None;
            } else {
                self.carry_selection(&range, text.len());
            }
        }
        self.paint_revision = self.paint_revision.wrapping_add(1);
        let confirmed = if confirmed >= words.len() {
            written.end
        } else {
            written.start + lead.len() + confirmed
        };
        self.dictation = Some(Dictation(State::Phrase(Phrase {
            range: written,
            confirmed,
            extends_undo: extends_undo || changed,
        })));
        EditOutcome::Changed
    }

    pub(super) fn follow_dictation(&mut self, edited: &Range<usize>, added: usize) {
        if let Some(dictation) = &mut self.dictation {
            dictation.follow(edited, added);
        }
    }

    fn carry_selection(&mut self, edited: &Range<usize>, added: usize) {
        let follows_insertion = self.selection.is_empty() || !edited.is_empty();
        let text = &self.text;
        let carry = |at: usize| {
            if at > edited.end || (at == edited.end && follows_insertion) {
                at - edited.len() + added
            } else {
                text.floor_char_boundary(at.min(edited.start + added))
            }
        };
        self.selection = carry(self.selection.start)..carry(self.selection.end);
        self.anchor = self.anchor.map(carry);
        self.drag_origin = self
            .drag_origin
            .take()
            .map(|(unit, origin)| (unit, carry(origin.start)..carry(origin.end)));
    }
}
