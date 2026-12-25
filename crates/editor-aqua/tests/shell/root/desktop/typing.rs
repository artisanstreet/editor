use super::Typing;
use artisan_api::desktop::shared::{Event, KeyChange, Modifiers};

fn edit(typing: &mut Typing, change: impl FnOnce(&str) -> String) -> Vec<Event> {
    let next = change(typing.field.borrow().text());
    typing.field.borrow_mut().set_text(&next);
    typing.changed()
}

fn described(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| {
            if let Event::Text(text) = event {
                Some(text.as_str().to_owned())
            } else if let Event::Key {
                key,
                change: KeyChange::Down,
                modifiers,
            } = event
            {
                Some(format!("{:#x}+{}", key.usage(), u8::from(*modifiers)))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn letters_are_typed_and_deleting_past_the_start_still_sends_backspace() {
    let mut typing = Typing::new();
    assert_eq!(
        described(&edit(&mut typing, |now| format!("{now}hé"))),
        ["hé"]
    );
    for _ in 0..20 {
        let erased = edit(&mut typing, |now| {
            now.chars().take(now.chars().count() - 1).collect()
        });
        assert_eq!(described(&erased), ["0x2a+0"]);
    }
}

#[test]
fn a_correction_replaces_only_the_letters_that_changed() {
    let mut typing = Typing::new();
    edit(&mut typing, |now| format!("{now}teh"));
    let corrected = edit(&mut typing, |now| now.replace("teh", "the "));
    assert_eq!(described(&corrected), ["0x2a+0", "0x2a+0", "he "]);
}

#[test]
fn a_held_modifier_turns_one_letter_into_a_shortcut() {
    let mut typing = Typing::new();
    typing.toggle(Modifiers::CONTROL);
    assert_eq!(
        described(&edit(&mut typing, |now| format!("{now}c"))),
        ["0x6+2"]
    );
    assert_eq!(
        described(&edit(&mut typing, |now| format!("{now}c"))),
        ["c"]
    );
}
