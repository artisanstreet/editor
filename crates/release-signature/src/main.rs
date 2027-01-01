use release_signature::{ReleaseKey, ReleaseKeyError, SealError, SignError, Signer, SignerError};
use std::io::Write as _;
use std::path::{Path, PathBuf};

const SEED: &str = "ARTISAN_RELEASE_ML_DSA_SEED_HEX";

#[derive(Debug, thiserror::Error)]
enum RunError {
    #[error(
        "usage: release-signature generate <seed file> | seal <release.json> | verify <release.json>"
    )]
    Usage,
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{SEED} is not set")]
    Seed(#[source] std::env::VarError),
    #[error("the seed does not belong to the release key the programs trust")]
    WrongSeed,
    #[error(transparent)]
    Key(#[from] ReleaseKeyError),
    #[error(transparent)]
    Signer(#[from] SignerError),
    #[error(transparent)]
    Sign(#[from] SignError),
    #[error(transparent)]
    Seal(#[from] SealError),
    #[error("print the public key")]
    Print(#[source] std::io::Error),
}

fn read(path: &Path) -> Result<Vec<u8>, RunError> {
    std::fs::read(path).map_err(|source| RunError::Read {
        path: path.to_owned(),
        source,
    })
}

fn generate(path: &Path) -> Result<(), RunError> {
    let seed = Signer::draw_seed()?;
    let key = Signer::from_hex_seed(&seed)?.key();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .and_then(|mut file| file.write_all(seed.as_bytes()))
        .map_err(|source| RunError::Write {
            path: path.to_owned(),
            source,
        })?;
    writeln!(std::io::stdout(), "{}", key.encoded()).map_err(RunError::Print)
}

fn seal(path: &Path) -> Result<(), RunError> {
    let seed = std::env::var(SEED).map_err(RunError::Seed)?;
    let signer = Signer::from_hex_seed(&seed)?;
    let trusted = ReleaseKey::trusted()?;
    if signer.key() != trusted {
        return Err(RunError::WrongSeed);
    }
    let manifest = read(path)?;
    match trusted.verify(&manifest) {
        Ok(()) => return Ok(()),
        Err(SealError::Missing) => {}
        Err(error @ (SealError::Encoding(_) | SealError::Forged)) => return Err(error.into()),
    }
    let sealed = signer.seal(&manifest)?;
    trusted.verify(&sealed)?;
    std::fs::write(path, sealed).map_err(|source| RunError::Write {
        path: path.to_owned(),
        source,
    })
}

fn main() -> Result<(), RunError> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let [command, path] = arguments.as_slice() else {
        return Err(RunError::Usage);
    };
    let path = Path::new(path);
    match command.to_str() {
        Some("generate") => generate(path),
        Some("seal") => seal(path),
        Some("verify") => Ok(ReleaseKey::trusted()?.verify(&read(path)?)?),
        Some(_) | None => Err(RunError::Usage),
    }
}
