use super::*;

const FORGE: &str = "/home/a/.local/share/artisan-street/forge/forge";
const LOG: &str = "/home/a/.local/state/artisan-street/forge/forge.log";

fn forges() -> [PathBuf; 1] {
    [PathBuf::from(FORGE)]
}

fn plain_entry() -> String {
    entry(Path::new(FORGE), Path::new(LOG), &[]).expect("a plain path fits a crontab line")
}

#[test]
fn forge_joins_a_crontab_without_disturbing_the_jobs_already_there() {
    let table = "MAILTO=a@example.com\n0 3 * * * /usr/local/bin/backup";

    assert_eq!(
        with_entry(table, &plain_entry(), &forges()),
        format!(
            "MAILTO=a@example.com\n0 3 * * * /usr/local/bin/backup\n@reboot '{FORGE}' --log '{LOG}'\n"
        )
    );
}

#[test]
fn installing_again_replaces_the_line_instead_of_starting_forge_twice() {
    let once = with_entry("", &plain_entry(), &forges());
    let moved_log = entry(Path::new(FORGE), Path::new("/var/log/forge.log"), &[])
        .expect("a plain path fits a crontab line");

    assert_eq!(
        with_entry(&once, &moved_log, &forges()),
        format!("@reboot '{FORGE}' --log '/var/log/forge.log'\n")
    );
}

#[test]
fn uninstalling_removes_only_the_line_that_starts_this_forge() {
    let other = "@reboot '/opt/other/forge' --log '/tmp/other.log'\n";
    let table = format!("{other}{}\n# keep me\n", plain_entry());

    assert_eq!(
        without_entries(&table, &forges()),
        Some(format!("{other}# keep me\n"))
    );
    assert_eq!(without_entries(other, &forges()), None);
}

#[test]
fn the_line_keeps_the_folders_the_installer_chose_and_survives_crons_percent_sign() {
    let forge = Path::new("/home/o'neil/100% forge/forge");
    let line = entry(
        forge,
        Path::new(LOG),
        &[
            ("XDG_DATA_HOME", PathBuf::from("/srv/data")),
            ("PATH", PathBuf::from("/usr/local/bin:/usr/bin")),
        ],
    )
    .expect("the path fits a crontab line");

    assert_eq!(
        line,
        format!(
            r"@reboot XDG_DATA_HOME='/srv/data' PATH='/usr/local/bin:/usr/bin' '/home/o'\''neil/100\% forge/forge' --log '{LOG}'"
        )
    );
    assert_eq!(
        without_entries(&format!("{line}\n"), &[forge.to_owned()]),
        Some(String::new())
    );
}

#[test]
fn a_path_with_a_line_break_is_refused_instead_of_corrupting_the_crontab() {
    assert!(matches!(
        entry(Path::new("/home/a/for\nge"), Path::new(LOG), &[]),
        Err(CronError::Unrepresentable { .. })
    ));
}
