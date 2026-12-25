use super::classify;
use crate::ipc::Program;
use std::path::Path;

const HELPER: &str = "/usr/local/libexec/artisan-desktop/artisan-desktop-helper";

fn kind(user: u32, program: Option<&str>) -> Program {
    classify(user, program.map(Path::new), Path::new(HELPER))
}

#[test]
fn the_installed_helper_is_a_helper_for_every_account() {
    assert_eq!(kind(1000, Some(HELPER)), Program::Helper);
    assert_eq!(kind(0, Some(HELPER)), Program::Helper);
}

#[test]
fn only_root_speaks_for_an_administrator() {
    assert_eq!(
        kind(0, Some("/home/a/.local/bin/ae")),
        Program::Administrator
    );
    assert_eq!(kind(0, None), Program::Administrator);
    assert_eq!(kind(1000, Some("/home/a/.local/bin/ae")), Program::Forge);
    assert_eq!(kind(1000, None), Program::Forge);
    assert_eq!(
        kind(1000, Some("/tmp/artisan-desktop-helper")),
        Program::Forge
    );
}
