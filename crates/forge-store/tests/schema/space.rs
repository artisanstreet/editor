use super::{Need, SpaceError, require_with};
use std::path::Path;

const NEED: Need = Need {
    database: 100,
    sorting: 30,
};

fn required(same_disk: bool, database: u64, sorting: u64) -> Result<(), (String, u64, u64)> {
    let (data, temporary) = (Path::new("/data"), Path::new("/temporary"));
    require_with(data, temporary, NEED, same_disk, |folder| {
        Ok(if folder == data { database } else { sorting })
    })
    .map_err(|error| match &error {
        SpaceError::NoSpace {
            folder,
            needed,
            available,
        } => {
            assert!(
                error
                    .to_string()
                    .ends_with("free some space and start Forge again"),
                "{error}"
            );
            (folder.display().to_string(), *needed, *available)
        }
        SpaceError::Measure { .. } => panic!("{error}"),
    })
}

#[test]
fn an_upgrade_names_the_disk_that_is_too_full_for_it() {
    assert_eq!(required(false, 100, 30), Ok(()));
    assert_eq!(required(false, 99, 1000), Err(("/data".into(), 100, 99)));
    assert_eq!(
        required(false, 1000, 29),
        Err(("/temporary".into(), 30, 29))
    );
    assert_eq!(
        required(true, 129, 129),
        Err(("/data".into(), 130, 129)),
        "one disk holds both"
    );
    assert_eq!(required(true, 130, 130), Ok(()));
}
