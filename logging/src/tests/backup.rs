use time::macros::datetime;

use super::super::backup::{Names, format_stamp, parse_stamp};

#[test]
fn names_split_at_the_last_extension_dot() {
    let names = Names::of("bot-chatbotgo.log");
    assert_eq!(
        names.backup(datetime!(2026-12-02 22:34:32.592 UTC)),
        "bot-chatbotgo-2026-12-02T22-34-32.592.log"
    );
    assert_eq!(
        Names::of("bot").backup(datetime!(2026-01-01 0:00 UTC)),
        "bot-2026-01-01T00-00-00.000"
    );
    assert_eq!(Names::of("a.b.log").ext(), ".log");
    assert_eq!(
        Names::of(".log").backup(datetime!(2026-01-01 0:00 UTC)),
        "-2026-01-01T00-00-00.000.log"
    );
}

#[test]
fn backup_stamps_are_utc_and_truncate_to_milliseconds() {
    let kst = datetime!(2026-12-03 07:34:32.592_999 +09:00);
    assert_eq!(format_stamp(kst), "2026-12-02T22-34-32.592");
}

#[test]
fn parse_accepts_valid_backup_timestamps() {
    let accepted = [
        (
            "2026-12-02T22-34-32.592",
            datetime!(2026-12-02 22:34:32.592 UTC),
        ),
        (
            "2026-12-02T2-34-32.592",
            datetime!(2026-12-02 2:34:32.592 UTC),
        ),
        (
            "2026-12-02T22-34-32,592",
            datetime!(2026-12-02 22:34:32.592 UTC),
        ),
        (
            "2026-12-02T22-34-32.-00",
            datetime!(2026-12-02 22:34:32 UTC),
        ),
        (
            "2026-12-02T22-34-32.+05",
            datetime!(2026-12-02 22:34:32.005 UTC),
        ),
        ("0000-02-29T00-00-00.000", datetime!(0000-02-29 0:00 UTC)),
    ];
    for (stamp, expected) in accepted {
        assert_eq!(parse_stamp(stamp), Some(expected), "stamp {stamp}");
    }
}

#[test]
fn parse_rejects_malformed_backup_timestamps() {
    let rejected = [
        "2026-12-02T22-34-32",
        "2026-12-02T22-34-32.59",
        "2026-12-02T22-34-32.5921",
        "2026-12-02T24-00-00.000",
        "2026-13-02T22-34-32.592",
        "2026-02-30T22-34-32.592",
        "2026-2-02T22-34-32.592",
        "2026-12-02T22-60-32.592",
        "2026-12-02T22-34-60.592",
        "2026-12-02T22-34-32.-01",
        "2026-12-02t22-34-32.592",
        "+026-12-02T22-34-32.592",
        "2026-12-02T22-34-32.5a2",
        "",
    ];
    for stamp in rejected {
        assert_eq!(parse_stamp(stamp), None, "stamp {stamp}");
    }
}

#[test]
fn names_parse_only_matching_prefix_and_suffix() {
    let names = Names::of("bot.log");
    let at = datetime!(2026-12-02 22:34:32.592 UTC);
    assert_eq!(
        names.parse("bot-2026-12-02T22-34-32.592.log", ".log"),
        Some(at)
    );
    assert_eq!(
        names.parse("bot-2026-12-02T22-34-32.592.log.gz", ".log.gz"),
        Some(at)
    );
    assert_eq!(
        names.parse("bot-2026-12-02T22-34-32.592.log.gz", ".log"),
        None
    );
    assert_eq!(
        names.parse("other-2026-12-02T22-34-32.592.log", ".log"),
        None
    );
    assert!(names.matches("bot-anything.log.gz", ".log.gz"));
}
