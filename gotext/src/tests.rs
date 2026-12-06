use std::time::{Duration, UNIX_EPOCH};

use crate::{duration, float, time};

const ORACLE: &str = include_str!("../testdata/go-oracle.tsv");

fn bits(hex: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(hex, 16).expect("float bits"))
}

fn computed(kind: &str, input: &str) -> String {
    match kind {
        "F" => float::format_g(bits(input)),
        "J" => float::format_json(bits(input)).expect("finite oracle value"),
        "D" => duration::format(Duration::from_nanos(input.parse().expect("nanoseconds"))),
        "P" => duration::parse(input).map_or_else(|| "ERR".to_owned(), |nanos| nanos.to_string()),
        _ => panic!("oracle kind {kind:?}"),
    }
}

#[test]
fn every_go_oracle_record_matches() {
    let mut checked = 0;
    let mut mismatches = Vec::new();
    for line in ORACLE.lines() {
        let mut fields = line.splitn(3, '\t');
        let (Some(kind), Some(input), Some(want)) = (fields.next(), fields.next(), fields.next())
        else {
            panic!("oracle record {line:?}");
        };
        let got = computed(kind, input);
        if got != want {
            mismatches.push(format!("{kind} {input:?}: {got} != {want}"));
        }
        checked += 1;
    }
    assert!(mismatches.is_empty(), "{mismatches:#?}");
    assert_eq!(checked, 14_732);
}

#[test]
fn unix_milli_floors_like_go() {
    let millis = [
        UNIX_EPOCH - Duration::from_micros(500),
        UNIX_EPOCH - Duration::from_millis(1_500),
        UNIX_EPOCH - Duration::from_millis(1),
        UNIX_EPOCH + Duration::from_nanos(1_999_999),
    ]
    .map(time::unix_milli);
    assert_eq!(millis, [-1, -1_500, -1, 1]);
}
