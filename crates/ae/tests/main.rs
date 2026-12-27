mod account_json;
#[path = "account/pairing.rs"]
mod account_pairing;
mod ae;
mod detached_service;
mod engine;
mod install;
mod report;
mod status;

#[cfg(unix)]
fn forge_binary() -> std::path::PathBuf {
    let forge = test_support::built_binary!("ae").with_file_name("forge");
    assert!(
        forge.is_file(),
        "{} is missing; build it first (`cargo build -p forge`)",
        forge.display()
    );
    forge
}
