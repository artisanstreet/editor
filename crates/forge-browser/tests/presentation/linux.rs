use super::{Connection, inode, product};
use std::path::Path;

#[test]
fn only_the_browser_end_of_the_exact_established_connection_matches() {
    let table = "0: 0100007F:BB25 0100007F:C001 01 0 0 0 1000 0 11
                 1: 0100007F:C001 0100007F:BB26 01 0 0 0 1000 0 22
                 2: 0100007F:C001 0100007F:BB25 06 0 0 0 1000 0 33
                 3: 0100007F:C001 0100007F:BB25 01 0 0 0 1000 0 44";
    let connection = Connection {
        client: 0xc001,
        server: 0xbb25,
    };
    assert_eq!(
        inode(table, "0100007F", connection).as_deref(),
        Some("socket:[44]")
    );
    assert_eq!(inode(table, "0200007F", connection), None);
}

#[test]
fn a_chrome_binary_is_named_for_the_browser_that_ships_it() {
    assert_eq!(product(Path::new("/opt/helium/chrome")), Some("Helium"));
    assert_eq!(
        product(Path::new("/opt/google/chrome/chrome")),
        Some("Google Chrome")
    );
    assert_eq!(
        product(Path::new("/usr/lib/chromium/chrome")),
        Some("Chromium")
    );
    assert_eq!(product(Path::new("/opt/helium/update")), None);
}
