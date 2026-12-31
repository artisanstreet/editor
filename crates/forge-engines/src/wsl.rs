use std::sync::LazyLock;

const KERNEL_RELEASE: &str = "/proc/sys/kernel/osrelease";

static HOST: LazyLock<Host> = LazyLock::new(Host::detect);

#[must_use]
pub fn interop_registered() -> bool {
    cfg!(target_os = "linux")
        && [
            "/proc/sys/fs/binfmt_misc/WSLInterop",
            "/proc/sys/fs/binfmt_misc/WSLInterop-late",
        ]
        .iter()
        .any(|path| std::path::Path::new(path).exists())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    Native,
    Wsl,
}

impl Host {
    #[must_use]
    pub fn current() -> Self {
        *HOST
    }

    fn detect() -> Self {
        let inside_wsl = cfg!(target_os = "linux")
            && std::fs::read_to_string(KERNEL_RELEASE)
                .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"));
        if inside_wsl { Self::Wsl } else { Self::Native }
    }
}
