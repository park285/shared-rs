use crate::contract::MAX_PROFILE_BYTES;
use std::os::unix::fs::symlink;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use envutil::Env;
use rustix::fs::{CWD, FileType, Mode, mknodat};
use tempfile::TempDir;

use super::{PROFILE_FILE_ENV, PROFILE_SOURCE_FILE_ENV, load_profile_file, load_profile_from};
use crate::tests::{
    CHATBOT, VALID_HASH, load_workers, valid_profile_path, valid_profile_text, worker, write_file,
};
use crate::{LoadedProfile, PositiveDuration, QueueMaxAge};

fn load_text(text: &str) -> Result<LoadedProfile, crate::Error> {
    let dir = TempDir::new().unwrap();
    load_profile_file(write_file(&dir, "profile.json", text), CHATBOT)
}

fn rejects(from: &str, to: &str) {
    let valid = valid_profile_text();
    let mutated = valid.replacen(from, to, 1);
    assert_ne!(mutated, valid, "fixture lacks {from}");
    assert!(load_text(&mutated).is_err(), "{to} accepted");
}

#[test]
fn positive_duration_rejects_zero() {
    assert!(PositiveDuration::new(Duration::ZERO).is_none());
    assert!(PositiveDuration::from_millis(0).is_none());
    assert!(PositiveDuration::try_from(Duration::ZERO).is_err());
    let nanos = PositiveDuration::new(Duration::from_nanos(1)).unwrap();
    assert_eq!(nanos.as_duration(), Duration::from_nanos(1));
    let millis = PositiveDuration::from_millis(1).unwrap();
    assert_eq!(millis.as_millis(), 1);
}

#[test]
fn size_limit_counts_exact_bytes() {
    let valid = valid_profile_text();
    let padded = valid.clone() + &" ".repeat(MAX_PROFILE_BYTES - valid.len());
    assert_eq!(padded.len(), MAX_PROFILE_BYTES);
    assert!(load_text(&padded).is_ok());
    assert!(load_text(&format!("{padded} ")).is_err());
    assert!(load_text("").is_err());
    assert!(load_text(&format!("\u{feff}{valid}")).is_err());
}

#[test]
fn bytes_load_like_the_file_that_holds_them() {
    let text = valid_profile_text();
    let path = valid_profile_path();
    let from_file = load_profile_file(&path, CHATBOT).unwrap();
    let from_bytes = LoadedProfile::from_bytes(text.as_bytes(), &path, CHATBOT).unwrap();
    assert_eq!(from_bytes.hash(), VALID_HASH);
    assert_eq!(from_bytes.profile(), from_file.profile());
    assert_eq!(from_bytes.path, path);
    for rejected in [
        String::new(),
        format!("\u{feff}{text}"),
        format!("{text}{{}}"),
    ] {
        assert!(LoadedProfile::from_bytes(rejected.as_bytes(), &path, CHATBOT).is_err());
    }
}

#[test]
fn symlinks_directories_and_fifos_are_rejected() {
    let dir = TempDir::new().unwrap();
    let target = write_file(&dir, "target.json", valid_profile_text());
    let link = dir.path().join("link.json");
    symlink(&target, &link).unwrap();
    let fifo = dir.path().join("fifo.json");
    mknodat(CWD, &fifo, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
    assert!(load_profile_file(&target, CHATBOT).is_ok());
    for path in [link, dir.path().to_owned()] {
        assert!(
            load_profile_file(&path, CHATBOT).is_err(),
            "{path:?} accepted"
        );
    }
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(load_profile_file(&fifo, CHATBOT).is_err()));
    assert_eq!(receiver.recv_timeout(Duration::from_secs(5)), Ok(true));
}

#[test]
fn null_and_non_integer_tokens_are_rejected() {
    rejects(r#""enabled": true"#, r#""enabled": null"#);
    rejects(
        r#""configured_workers": 16"#,
        r#""configured_workers": 16.0"#,
    );
    rejects(
        r#""configured_workers": 16"#,
        r#""configured_workers": 1.6e1"#,
    );
    rejects(r#""contract_version": 1"#, r#""contract_version": 1.0"#);
    rejects(r#""items": null"#, r#""items": 5"#);
    rejects(r#""mode": "unbounded","#, r#""mode": "bounded","#);
    rejects(r#""milliseconds": null"#, r#""milliseconds": 5"#);
    rejects(r#""milliseconds": 120000"#, r#""milliseconds": null"#);
    rejects(r#""mode": "per_job""#, r#""mode": "none""#);
    for settings in ["[]", "null", "1", "\"text\""] {
        assert!(
            load_workers(&[("solo", worker(true, settings))]).is_err(),
            "{settings}"
        );
    }
}

#[test]
fn policy_errors_identify_the_worker_and_the_exact_field() {
    for (from, to, expected) in [
        (
            "120000",
            "0",
            "executor.attempt_timeout.milliseconds: out of range",
        ),
        (
            "\"items\": null",
            "\"items\": 0",
            "queue.capacity.items: must be null",
        ),
        ("600000", "0", "queue.max_age.milliseconds: out of range"),
    ] {
        let text = valid_profile_text().replacen(from, to, 1);
        let error = load_text(&text).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("workercontract: worker profile: workers.webhook_inbox.{expected}")
        );
    }
}

#[test]
fn struct_positions_must_be_objects() {
    rejects(
        "\"attempt_timeout\": {\n          \"mode\": \"fixed\",\n          \"milliseconds\": 120000\n        }",
        "\"attempt_timeout\": [\"fixed\", 120000]",
    );
    rejects(
        "\"capacity\": {\n          \"mode\": \"bounded\",\n          \"items\": 100\n        }",
        "\"capacity\": [\"bounded\", 100]",
    );
    let document: serde_json::Value = serde_json::from_str(&valid_profile_text()).unwrap();
    let positional = serde_json::json!([
        document["contract_version"],
        document["service"],
        document["role"],
        document["profile_id"],
        document["workers"],
    ]);
    assert!(load_text(&positional.to_string()).is_err());
    let mut worker_array = document;
    let compaction = &mut worker_array["workers"]["compaction"];
    *compaction = serde_json::json!([
        compaction["executor"],
        compaction["queue"],
        compaction["settings"]
    ]);
    assert!(load_text(&worker_array.to_string()).is_err());
}

#[test]
fn ranges_include_their_bounds() {
    for (from, to, accepted) in [
        ("16,", "4096,", true),
        ("16,", "4097,", false),
        ("16,", "0,", false),
        ("16,", "-1,", false),
        ("120000\n", "86400000\n", true),
        ("120000\n", "86400001\n", false),
        ("120000\n", "0\n", false),
        ("\"items\": 100", "\"items\": 1048576", true),
        ("\"items\": 100", "\"items\": 1048577", false),
        ("\"items\": 100", "\"items\": 0", false),
    ] {
        let mutated = valid_profile_text().replacen(from, to, 1);
        assert_eq!(load_text(&mutated).is_ok(), accepted, "{to}");
    }
}

#[test]
fn identifiers_are_canonical() {
    let valid = valid_profile_text();
    let long = "a".repeat(64);
    let id = |value: &str| valid.replacen("chatbotrs-contract-fixture", value, 1);
    assert!(load_text(&id(&long)).is_ok());
    for value in [
        format!("{long}a"),
        "Upper".to_owned(),
        "-lead".to_owned(),
        String::new(),
    ] {
        assert!(load_text(&id(&value)).is_err(), "{value}");
    }
    assert!(load_workers(&[("1bad", worker(true, "{}"))]).is_err());
    assert!(load_workers(&[("bad-id", worker(true, "{}"))]).is_err());
    assert!(load_workers(&[("w".repeat(65).as_str(), worker(true, "{}"))]).is_err());
    assert!(load_workers(&[("w".repeat(64).as_str(), worker(true, "{}"))]).is_ok());
}

#[test]
fn identity_and_roster_must_match() {
    let valid = valid_profile_text();
    assert!(load_text(&valid.replacen(r#""role": "bot""#, r#""role": "api""#, 1)).is_err());
    let reordered = ["compaction", "summary", "draw", "command", "webhook_inbox"];
    let identity = crate::Identity {
        worker_ids: &reordered,
        ..CHATBOT
    };
    assert!(load_profile_file(valid_profile_path(), identity).is_ok());
    let missing = crate::Identity {
        worker_ids: &reordered[1..],
        ..CHATBOT
    };
    assert!(load_profile_file(valid_profile_path(), missing).is_err());
    let none_age = worker(true, "{}").replacen(
        r#""max_age":{"mode":"fixed","milliseconds":1000}"#,
        r#""max_age":{"mode":"none","milliseconds":null}"#,
        1,
    );
    let loaded = load_workers(&[("solo", none_age)]).unwrap();
    assert_eq!(
        loaded.profile().workers["solo"].queue.max_age,
        QueueMaxAge::None
    );
}

fn lookup(file: Option<&str>, source: Option<&str>) -> Env {
    Env::from_pairs(
        [(PROFILE_FILE_ENV, file), (PROFILE_SOURCE_FILE_ENV, source)]
            .into_iter()
            .filter_map(|(name, value)| value.map(|value| (name, value))),
    )
}

#[test]
fn environment_paths_must_be_present_and_unpadded() {
    let path = valid_profile_path().to_string_lossy().into_owned();
    assert!(load_profile_from(CHATBOT, &lookup(Some(&path), None)).is_ok());
    for file in [
        None,
        Some(String::new()),
        Some(format!(" {path}")),
        Some(format!("{path}\n")),
    ] {
        assert!(
            load_profile_from(CHATBOT, &lookup(file.as_deref(), None)).is_err(),
            "{file:?}"
        );
    }
    for source in [
        String::new(),
        " ".to_owned(),
        format!(" {path}"),
        format!("{path}\n"),
    ] {
        assert!(
            load_profile_from(CHATBOT, &lookup(Some(&path), Some(&source))).is_err(),
            "{source:?}"
        );
    }
}

#[test]
fn source_is_observed_but_never_loaded() {
    let dir = TempDir::new().unwrap();
    let source = write_file(&dir, "desired.json", "not a profile");
    let release = valid_profile_path().to_string_lossy().into_owned();
    let desired = source.to_string_lossy().into_owned();
    let loaded = load_profile_from(CHATBOT, &lookup(Some(&release), Some(&desired))).unwrap();
    assert_eq!(loaded.hash(), VALID_HASH);
    assert_eq!(loaded.observed_path(), source.as_path());
    let invalid = write_file(&dir, "release.json", "{}")
        .to_string_lossy()
        .into_owned();
    let valid = valid_profile_path().to_string_lossy().into_owned();
    assert!(load_profile_from(CHATBOT, &lookup(Some(&invalid), Some(&valid))).is_err());
}

#[test]
fn load_failures_keep_their_wording() {
    let path = valid_profile_path().to_string_lossy().into_owned();
    let dir = TempDir::new().unwrap();
    let newer =
        valid_profile_text().replacen("\"contract_version\": 1", "\"contract_version\": 2", 1);
    let failures = [
        load_profile_from(CHATBOT, &lookup(None, None)),
        load_profile_from(CHATBOT, &lookup(Some(&format!(" {path}")), None)),
        load_profile_from(CHATBOT, &lookup(Some(&path), Some(" "))),
        load_profile_file("/nonexistent/profile.json", CHATBOT),
        load_profile_file(write_file(&dir, "empty.json", ""), CHATBOT),
        load_profile_file(write_file(&dir, "newer.json", newer), CHATBOT),
    ]
    .map(|result| result.err().unwrap().to_string());
    assert_eq!(
        failures,
        [
            "workercontract: STACK_WORKER_PROFILE_FILE is required",
            "workercontract: STACK_WORKER_PROFILE_FILE must not contain surrounding whitespace",
            "workercontract: STACK_WORKER_PROFILE_SOURCE_FILE must be non-empty without surrounding whitespace",
            "workercontract: worker profile: profile_file_missing",
            "workercontract: worker profile: invalid file content",
            "workercontract: worker profile: contract_version: got 2, want 1",
        ]
    );
}
