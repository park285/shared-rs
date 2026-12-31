use std::error::Error as _;

use super::Error;

#[test]
fn joined_errors_show_every_chain_and_end_the_source_chain() {
    let refused = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let joined = Error::Joined(vec![
        Error::Io {
            action: "open",
            source: refused,
        },
        Error::Shutdown,
    ]);
    assert_eq!(
        joined.to_string(),
        "sqlitedb: open: permission denied; sqlitedb: runtime shut down first"
    );
    assert!(joined.source().is_none());
}
