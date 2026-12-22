use super::{Change, Heard, Opening, outlasts};

const IDLE: Heard = Heard {
    turn_active: false,
    background: false,
};
const JOBS: Heard = Heard {
    turn_active: false,
    background: true,
};
const IN_TURN: Heard = Heard {
    turn_active: true,
    background: false,
};

#[test]
fn a_session_that_woke_outlasts_every_change() {
    for change in [Change::ArtisanServers, Change::Home, Change::Folder] {
        for heard in [IDLE, JOBS, IN_TURN] {
            assert!(outlasts(&[change], Opening::Woken, heard), "{change:?}");
        }
    }
}

#[test]
fn a_message_restarts_a_working_session_only_when_it_cannot_follow_the_change() {
    for heard in [JOBS, IN_TURN] {
        for change in [
            Change::Binary,
            Change::Config,
            Change::SubagentLimit,
            Change::Arguments,
            Change::Environment,
            Change::ArtisanServers,
            Change::McpServers,
            Change::ReadableFolders,
        ] {
            assert!(outlasts(&[change], Opening::Prompt, heard), "{change:?}");
        }
        for change in [Change::Home, Change::Folder, Change::Session] {
            assert!(
                !outlasts(&[Change::Config, change], Opening::Prompt, heard),
                "{change:?}"
            );
        }
    }
}

#[test]
fn a_message_restarts_an_idle_session_to_apply_any_change() {
    assert!(outlasts(&[], Opening::Prompt, IDLE));
    assert!(!outlasts(&[Change::McpServers], Opening::Prompt, IDLE));
}
