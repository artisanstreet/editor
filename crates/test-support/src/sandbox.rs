use std::path::{Path, PathBuf};
use std::process::Command;

pub fn isolate(command: &mut Command, sandbox: &Path) {
    command
        .env("HOME", sandbox.join("home"))
        .env("XDG_DATA_HOME", sandbox.join("data"))
        .env("XDG_CONFIG_HOME", sandbox.join("config"))
        .env("XDG_STATE_HOME", sandbox.join("state"))
        .env("XDG_CACHE_HOME", sandbox.join("cache"))
        .env_remove("WSL_DISTRO_NAME");
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::DirBuilderExt as _;

        let dir = sandbox.join("runtime");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&dir)
            .expect("create the private test runtime directory");
        command.env("XDG_RUNTIME_DIR", dir);
    }
    if cfg!(windows) {
        command
            .env("USERPROFILE", sandbox.join("home"))
            .env("LOCALAPPDATA", sandbox.join("local"))
            .env("APPDATA", sandbox.join("roaming"));
    }
}

pub fn artisan_street(sandbox: &Path) -> PathBuf {
    if cfg!(windows) {
        sandbox.join("local").join("Artisan Street")
    } else if cfg!(target_os = "macos") {
        sandbox
            .join("home")
            .join("Library")
            .join("Application Support")
            .join("Artisan Street")
    } else {
        sandbox.join("data").join("artisan-street")
    }
}

pub fn artisan_install(sandbox: &Path) -> PathBuf {
    if cfg!(target_os = "linux") {
        sandbox.join("home/.local/lib/artisan-street")
    } else {
        artisan_street(sandbox)
    }
}

#[cfg(unix)]
pub fn forge_runtime(sandbox: &Path) -> PathBuf {
    if !cfg!(target_os = "linux") {
        return artisan_street(sandbox).join("Forge/data/runtime");
    }
    let root = sandbox.join("runtime/artisan-street");
    match std::fs::read_dir(&root) {
        Ok(entries) => {
            let mut entries = entries.map(|entry| entry.expect("read a runtime directory entry"));
            let forge = entries
                .next()
                .map_or_else(|| root.join("forge"), |entry| entry.path());
            assert!(
                entries.next().is_none(),
                "a sandbox runs one Forge instance"
            );
            forge
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => root.join("forge"),
        Err(error) => panic!("read the Forge runtime directory: {error}"),
    }
}
