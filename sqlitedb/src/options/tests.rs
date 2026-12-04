use std::path::PathBuf;
use std::time::Duration;

use super::Options;
use crate::Error;

fn valid() -> Options {
    Options {
        path: PathBuf::from("/srv/state/state.db"),
        read_connections: 4,
        connection_max_idle: Duration::from_secs(30),
        busy_timeout: Duration::from_secs(5),
        journal_size_limit: 64 << 20,
        checkpoint_interval: Duration::from_secs(300),
    }
}

#[test]
fn paths_must_be_clean_and_absolute() {
    let verdicts = [
        "/srv/state.db",
        "/",
        "srv/state.db",
        "",
        "/srv/../state.db",
        "/srv/./state.db",
        "/srv//state.db",
        "/srv/state.db/",
        "./state.db",
    ]
    .map(|path| {
        Options {
            path: PathBuf::from(path),
            ..valid()
        }
        .validate()
        .is_ok()
    });
    assert_eq!(
        verdicts,
        [true, true, false, false, false, false, false, false, false]
    );
}

#[test]
fn busy_timeout_must_fit_sqlite() {
    let verdicts = [
        Duration::from_micros(999),
        Duration::from_millis(1),
        Duration::from_millis(2_147_483_647),
        Duration::from_millis(2_147_483_648),
    ]
    .map(|busy_timeout| {
        Options {
            busy_timeout,
            ..valid()
        }
        .validate()
        .is_ok()
    });
    assert_eq!(verdicts, [false, true, true, false]);
}

#[test]
fn every_problem_is_reported() {
    let options = Options {
        path: PathBuf::from("state.db"),
        read_connections: 0,
        connection_max_idle: Duration::ZERO,
        busy_timeout: Duration::ZERO,
        journal_size_limit: 0,
        checkpoint_interval: Duration::ZERO,
    };
    let problems = match options.validate() {
        Err(Error::Options(problems)) => problems.len(),
        _ => 0,
    };
    assert_eq!(problems, 6);
}

#[test]
fn sibling_files_extend_the_database_name() {
    assert_eq!(
        valid().sibling(".lock"),
        PathBuf::from("/srv/state/state.db.lock")
    );
}
