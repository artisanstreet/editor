use std::path::{Path, PathBuf};

#[must_use]
pub fn built(nextest_variable: &str, built_by_cargo: &str) -> PathBuf {
    std::env::var_os(nextest_variable).map_or_else(|| PathBuf::from(built_by_cargo), PathBuf::from)
}

#[macro_export]
macro_rules! built_binary {
    ($name:literal) => {
        $crate::executable::built(
            concat!("NEXTEST_BIN_EXE_", $name),
            env!(concat!("CARGO_BIN_EXE_", $name)),
        )
    };
}

#[must_use]
pub fn package_dir() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .expect("invariant: cargo and nextest set CARGO_MANIFEST_DIR for every test process")
}

#[cfg(unix)]
pub fn install(from: &Path, to: &Path) {
    let copied = std::process::Command::new("cp")
        .arg(from)
        .arg(to)
        .status()
        .unwrap_or_else(|error| panic!("run cp to install {}: {error}", to.display()));
    assert!(
        copied.success(),
        "cp {} {} failed with {copied}",
        from.display(),
        to.display()
    );
}

#[cfg(not(unix))]
pub fn install(from: &Path, to: &Path) {
    std::fs::copy(from, to)
        .unwrap_or_else(|error| panic!("install {} at {}: {error}", from.display(), to.display()));
}
