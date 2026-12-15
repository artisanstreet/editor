use super::{ResourceError, io_failure, is_image, is_video, read_regular};
use artisan_api::{RESOURCE_RANGE_BYTES, ResourceRange, ResourceVersion};
use std::fs::File;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

enum Access {
    Scoped,
    MediaOnly,
}

pub(super) struct Shown {
    file: File,
    path: PathBuf,
    access: Access,
}

impl Shown {
    pub(super) fn kept(path: &Path) -> Result<Self, ResourceError> {
        let file = super::open_kept(path).map_err(|error| io_failure(path, error))?;
        Ok(Self::scoped(file, path.to_owned()))
    }

    pub(super) fn scoped(file: File, path: PathBuf) -> Self {
        Self {
            file,
            path,
            access: Access::Scoped,
        }
    }

    pub(super) fn media(file: File, path: PathBuf) -> Self {
        Self {
            file,
            path,
            access: Access::MediaOnly,
        }
    }

    pub(super) fn read(self) -> Result<Vec<u8>, ResourceError> {
        let bytes = read_regular(self.file, &self.path)?;
        if matches!(self.access, Access::MediaOnly)
            && !is_image(&bytes)
            && !is_video(&self.path, &bytes)
        {
            return Err(ResourceError::NotAnImage { path: self.path });
        }
        Ok(bytes)
    }

    fn version(&self) -> Result<ResourceVersion, ResourceError> {
        let meta = self
            .file
            .metadata()
            .map_err(|error| io_failure(&self.path, error))?;
        if !meta.is_file() {
            return Err(ResourceError::NotRegular {
                path: self.path.clone(),
            });
        }
        let mut revision = DefaultHasher::new();
        meta.modified()
            .map_err(|error| io_failure(&self.path, error))?
            .hash(&mut revision);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()).hash(&mut revision);
        }
        Ok(ResourceVersion {
            size: meta.len(),
            revision: revision.finish(),
        })
    }

    fn check_media(&mut self) -> Result<(), ResourceError> {
        if matches!(self.access, Access::MediaOnly) {
            let mut header = Vec::new();
            (&mut self.file)
                .take(1024)
                .read_to_end(&mut header)
                .map_err(|error| io_failure(&self.path, error))?;
            if !is_image(&header) && !is_video(&self.path, &header) {
                return Err(ResourceError::NotAnImage {
                    path: self.path.clone(),
                });
            }
        }
        Ok(())
    }

    pub(super) fn capture(&mut self, target: &Path) -> Result<(), ResourceError> {
        let version = self.version()?;
        self.check_media()?;
        let failed = |source| ResourceError::Snapshot {
            path: self.path.clone(),
            target: target.to_owned(),
            source,
        };
        self.file
            .rewind()
            .map_err(|error| io_failure(&self.path, error))?;
        let pending =
            forge_store::PendingSnapshot::copy(target, (&mut self.file).take(version.size))
                .map_err(failed)?;
        if pending.bytes() != version.size || self.version()? != version {
            return Err(ResourceError::Changed {
                path: self.path.clone(),
                start: 0,
            });
        }
        pending.commit().map_err(failed)?;
        Ok(())
    }

    pub(super) fn keep_at_view(mut self, target: &Path) -> Result<Self, ResourceError> {
        match self.capture(target) {
            Ok(()) => Self::kept(target),
            Err(error @ ResourceError::Snapshot { .. }) => {
                tracing::warn!(path = %self.path.display(), "resource not kept: {}", diagnostics::chain(&error));
                self.file
                    .rewind()
                    .map_err(|error| io_failure(&self.path, error))?;
                Ok(self)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn range(mut self, start: u64) -> Result<ResourceRange, ResourceError> {
        let version = self.version()?;
        self.check_media()?;
        if start >= version.size {
            return Err(ResourceError::Changed {
                path: self.path,
                start,
            });
        }
        let count = (version.size - start).min(RESOURCE_RANGE_BYTES as u64);
        self.file
            .seek(SeekFrom::Start(start))
            .map_err(|error| io_failure(&self.path, error))?;
        let mut bytes = Vec::new();
        (&mut self.file)
            .take(count)
            .read_to_end(&mut bytes)
            .map_err(|error| io_failure(&self.path, error))?;
        if bytes.len() as u64 != count || version != self.version()? {
            return Err(ResourceError::Changed {
                path: self.path,
                start,
            });
        }
        Ok(ResourceRange {
            version,
            start,
            bytes,
        })
    }
}
