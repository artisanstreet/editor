use std::path::{Path, PathBuf};

#[must_use]
pub fn built(nextest_variable: &str, built_by_cargo: &str) -> PathBuf {
    std::env::var_os(nextest_variable).map_or_else(|| PathBuf::from(built_by_cargo), PathBuf::from)
}

#[must_use]
pub fn examples() -> PathBuf {
    let test = std::env::current_exe().expect("invariant: a running test binary has a path");
    test.ancestors()
        .find_map(|folder| {
            let profile = folder.parent()?;
            matches!(folder.file_name()?.to_str()?, "deps" | "build").then(|| profile.join("examples"))
        })
        .unwrap_or_else(|| {
            panic!(
                "invariant: test binaries live under <target>/<profile>/deps or <target>/<profile>/build, not {}",
                test.display()
            )
        })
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

#[must_use]
pub fn combined_output(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub fn install_shared(from: &Path, to: &Path) {
    match std::fs::hard_link(from, to) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => install(from, to),
        Err(error) => panic!("link {} at {}: {error}", from.display(), to.display()),
    }
}
