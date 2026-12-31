use std::assert_matches;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use super::DbPath;
use crate::Error;

#[test]
fn accepts_clean_absolute_file_paths() {
    let from_ref = DbPath::try_from(Path::new("/srv/state/state.db")).expect("from ref");
    let from_owned = DbPath::try_from(PathBuf::from("/state.db")).expect("from owned");
    assert_eq!(from_ref.as_ref(), Path::new("/srv/state/state.db"));
    assert_eq!(from_owned.as_path(), Path::new("/state.db"));
    assert_eq!(from_ref.directory(), Path::new("/srv/state"));
}

#[test]
fn rejects_root_empty_relative_dot_and_unclean_paths() {
    let invalid = [
        "/",
        "",
        "srv/state.db",
        "./state.db",
        "/srv/../state.db",
        "/srv/./state.db",
        "/srv//state.db",
        "/srv/state.db/",
    ];
    for raw in invalid {
        let from_ref = DbPath::try_from(Path::new(raw));
        let from_owned = DbPath::try_from(PathBuf::from(raw));
        assert!(
            matches!(from_ref, Err(Error::InvalidPath(_)))
                && matches!(from_owned, Err(Error::InvalidPath(_))),
            "expected {raw:?} to be rejected"
        );
    }
    let nul = PathBuf::from(OsString::from_vec(b"/srv/state\0.db".to_vec()));
    assert_matches!(DbPath::try_from(nul), Err(Error::InvalidPath(_)));
}

#[test]
fn sibling_files_extend_the_database_name() {
    let db_path = DbPath::try_from(Path::new("/srv/state/state.db")).expect("valid");
    assert_eq!(
        db_path.sibling(".lock"),
        PathBuf::from("/srv/state/state.db.lock")
    );
}
