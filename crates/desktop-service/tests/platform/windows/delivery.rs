use super::{DeliveryError, Digest, PROGRAMS, copy, digest};
use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
};

struct Delivery {
    folder: tempfile::TempDir,
    digests: BTreeMap<PathBuf, Digest>,
}

impl Delivery {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder can be made");
        std::fs::create_dir(folder.path().join("from")).expect("a folder can be made");
        let digests = PROGRAMS
            .iter()
            .map(|name| {
                let path = folder.path().join("from").join(name);
                std::fs::write(&path, name).expect("a file can be written");
                (
                    PathBuf::from(name),
                    File::open(&path)
                        .and_then(|file| digest(&file))
                        .expect("a file can be read"),
                )
            })
            .collect();
        Self { folder, digests }
    }

    fn from(&self) -> PathBuf {
        self.folder.path().join("from")
    }

    fn copy(&self) -> Result<(), DeliveryError> {
        copy(&self.from(), &self.digests, &self.folder.path().join("to"))
    }
}

#[test]
fn a_complete_delivery_is_copied() {
    let delivery = Delivery::new();
    delivery.copy().expect("the delivery is complete");
    assert!(
        delivery.folder.path().join("to/forge.exe").is_file(),
        "the programs arrive"
    );
}

#[test]
fn changed_missing_and_extra_files_are_refused() {
    let changed = Delivery::new();
    std::fs::write(changed.from().join(PROGRAMS[1]), "other").expect("a file can be written");
    assert!(
        matches!(changed.copy(), Err(DeliveryError::Different { name }) if name == Path::new(PROGRAMS[1])),
        "a changed program is refused"
    );
    let missing = Delivery::new();
    std::fs::remove_file(missing.from().join(PROGRAMS[2])).expect("a file can be removed");
    assert!(
        matches!(missing.copy(), Err(DeliveryError::Missing { .. })),
        "a missing program is refused"
    );
    let extra = Delivery::new();
    std::fs::create_dir(extra.from().join("more")).expect("a folder can be made");
    std::fs::write(extra.from().join("more/sas.dll"), "x").expect("a file can be written");
    assert!(
        matches!(extra.copy(), Err(DeliveryError::Extra { .. })),
        "a library nobody listed is refused"
    );
}

#[test]
fn digests_cannot_name_files_outside_the_delivery() {
    for name in [
        "../forge.exe",
        r"C:\forge.exe",
        r"\forge.exe",
        "forge.exe:hidden",
        "",
    ] {
        let mut delivery = Delivery::new();
        delivery.digests.insert(PathBuf::from(name), [0; 32]);
        assert!(
            matches!(delivery.copy(), Err(DeliveryError::Outside { .. })),
            "{name:?} is refused"
        );
    }
}
