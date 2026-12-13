use std::{
    fs,
    path::PathBuf,
    process::{Command, ExitStatus},
};

#[derive(Debug, thiserror::Error)]
pub(super) enum InstallError {
    #[error("cannot locate the current user's Applications directory")]
    Home,
    #[error("prepare Artisan Screen at {path}")]
    Prepare {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("start {tool} for Artisan Screen")]
    Start {
        tool: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("{tool} failed with {status}")]
    Tool {
        tool: &'static str,
        status: ExitStatus,
    },
}

fn run(tool: &'static str, command: &mut Command) -> Result<(), InstallError> {
    let status = command
        .status()
        .map_err(|source| InstallError::Start { tool, source })?;
    if status.success() {
        Ok(())
    } else {
        Err(InstallError::Tool { tool, status })
    }
}

pub(super) fn install() -> Result<(), InstallError> {
    let applications = std::env::home_dir()
        .ok_or(InstallError::Home)?
        .join("Applications");
    let bundle = applications.join("Artisan Screen.app");
    let contents = bundle.join("Contents");
    let binaries = contents.join("MacOS");
    fs::create_dir_all(&binaries).map_err(|source| InstallError::Prepare {
        path: binaries.clone(),
        source,
    })?;
    let source_path = contents.join("screen.swift");
    fs::write(
        &source_path,
        include_str!("../../forge-http/src/desktop/screen.swift"),
    )
    .map_err(|source| InstallError::Prepare {
        path: source_path.clone(),
        source,
    })?;
    let plist = contents.join("Info.plist");
    fs::write(&plist, include_str!("screen.plist")).map_err(|source| InstallError::Prepare {
        path: plist,
        source,
    })?;
    run(
        "swiftc",
        Command::new("/usr/bin/xcrun")
            .args([
                "swiftc",
                "-O",
                "-parse-as-library",
                "-target",
                "arm64-apple-macos14.0",
            ])
            .arg(&source_path)
            .arg("-o")
            .arg(binaries.join("Artisan Screen")),
    )?;
    run(
        "codesign",
        Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&bundle),
    )?;
    run(
        "open",
        Command::new("/usr/bin/open")
            .arg(&bundle)
            .args(["--args", "--permissions"]),
    )
}
