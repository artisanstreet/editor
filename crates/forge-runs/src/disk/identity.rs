use std::path::{Path, PathBuf};

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DiskId {
    Device(u64),
    #[cfg(target_os = "macos")]
    ApfsContainer(String),
}

#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DiskId(pub(crate) PathBuf);

#[cfg(unix)]
impl DiskId {
    pub(crate) fn holding(path: &Path) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let device = path.metadata()?.dev();
        #[cfg(target_os = "linux")]
        let id = Self::Device(mounted_device(path)?.unwrap_or(device));
        #[cfg(target_os = "macos")]
        let id = container_holding(path)?.map_or(Self::Device(device), Self::ApfsContainer);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let id = Self::Device(device);
        Ok(id)
    }

    #[expect(clippy::unused_self, reason = "the Windows id already names the mount")]
    pub(super) fn mount(&self, path: &Path) -> std::io::Result<PathBuf> {
        use std::os::unix::fs::MetadataExt;
        let path = path.canonicalize()?;
        let device = path.metadata()?.dev();
        Ok(path
            .ancestors()
            .take_while(|folder| {
                folder
                    .metadata()
                    .is_ok_and(|metadata| metadata.dev() == device)
            })
            .last()
            .unwrap_or(&path)
            .to_path_buf())
    }
}

#[cfg(target_os = "linux")]
fn mounted_device(path: &Path) -> std::io::Result<Option<u64>> {
    use rustix::fs::{AtFlags, CWD, StatxFlags, statx};
    let status = match statx(CWD, path, AtFlags::empty(), StatxFlags::MNT_ID) {
        Ok(status) => status,
        Err(rustix::io::Errno::NOSYS) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if status.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
        return Ok(None);
    }
    let mounts = std::fs::read_to_string("/proc/self/mountinfo")?;
    Ok(device_of_mount(&mounts, status.stx_mnt_id))
}

#[cfg(target_os = "linux")]
pub(crate) fn device_of_mount(mounts: &str, mount: u64) -> Option<u64> {
    mounts.lines().find_map(|line| {
        let mut fields = line.split(' ');
        if fields.next()?.parse::<u64>() != Ok(mount) {
            return None;
        }
        let (major, minor) = fields.nth(1)?.split_once(':')?;
        match (major.parse(), minor.parse()) {
            (Ok(major), Ok(minor)) => Some(rustix::fs::makedev(major, minor)),
            (Err(_), _) | (_, Err(_)) => None,
        }
    })
}

#[cfg(target_os = "macos")]
fn container_holding(path: &Path) -> std::io::Result<Option<String>> {
    let status = rustix::fs::statfs(path)?;
    Ok(apfs_container(
        &text(&status.f_fstypename),
        &text(&status.f_mntfromname),
    ))
}

#[cfg(target_os = "macos")]
fn text(raw: &[std::ffi::c_char]) -> String {
    let bytes = raw
        .iter()
        .map(|unit| u8::from_ne_bytes(unit.to_ne_bytes()))
        .take_while(|byte| *byte != 0)
        .collect::<Vec<_>>();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(target_os = "macos")]
pub(crate) fn apfs_container(filesystem: &str, volume: &str) -> Option<String> {
    if filesystem != "apfs" {
        return None;
    }
    let (container, _) = volume.strip_prefix("/dev/disk")?.split_once('s')?;
    Some(container.to_owned())
}

#[cfg(windows)]
impl DiskId {
    pub(crate) fn holding(path: &Path) -> std::io::Result<Self> {
        use std::path::{Component, Prefix};
        let path = path.canonicalize()?;
        Ok(Self(match path.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::VerbatimDisk(letter) | Prefix::Disk(letter) => {
                    PathBuf::from(format!("{}:", char::from(letter.to_ascii_uppercase())))
                }
                Prefix::VerbatimUNC(server, share) | Prefix::UNC(server, share) => {
                    PathBuf::from(format!(
                        r"\\{}\{}",
                        server.to_string_lossy(),
                        share.to_string_lossy()
                    ))
                }
                Prefix::Verbatim(_) | Prefix::DeviceNS(_) => PathBuf::from(prefix.as_os_str()),
            },
            Some(
                Component::RootDir
                | Component::CurDir
                | Component::ParentDir
                | Component::Normal(_),
            )
            | None => path,
        }))
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "finding the mount can fail on Unix"
    )]
    pub(super) fn mount(&self, _path: &Path) -> std::io::Result<PathBuf> {
        Ok(self.0.clone())
    }
}
