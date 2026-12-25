use super::input;
use artisan_api::desktop::{
    Input,
    shared::{Event, InputFailure, KeyChange, Modifiers, PhysicalKey},
};

fn key(usage: u16, change: KeyChange) -> Event {
    Event::Key {
        key: PhysicalKey::try_from(usage).expect("a keyboard key"),
        change,
        modifiers: Modifiers::CONTROL.with(Modifiers::SHIFT),
    }
}

#[test]
fn an_older_forge_receives_mac_key_codes_with_their_modifiers() {
    assert!(matches!(
        input(key(0x06, KeyChange::Repeat)),
        Ok(Some(Input::Key {
            code: 8,
            flags: 3,
            down: true
        }))
    ));
    assert!(matches!(
        input(key(0x4a, KeyChange::Up)),
        Ok(Some(Input::Key {
            code: 115,
            flags: 3,
            down: false
        }))
    ));
}

#[test]
fn an_older_forge_is_not_sent_what_it_cannot_understand() {
    assert!(matches!(input(key(0xe0, KeyChange::Down)), Ok(None)));
    assert!(matches!(
        input(Event::SecureAttention),
        Err(InputFailure::Unsupported)
    ));
}
