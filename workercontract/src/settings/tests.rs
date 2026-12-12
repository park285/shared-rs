use std::collections::BTreeMap;

use serde::Deserialize;

use crate::LoadedProfile;
use crate::tests::{load_workers, worker};

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Sample {
    poll_interval_ms: i64,
    max_attempts: i32,
    #[serde(rename = "Untagged")]
    untagged: bool,
    #[serde(skip)]
    ignored: i32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
struct Inner {
    a: i64,
    b: bool,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Node {
    value: i64,
    next: Option<Box<Self>>,
}

fn one(settings: &str) -> LoadedProfile {
    load_workers(&[("inbox", worker(true, settings))]).unwrap()
}

fn decode<T: serde::de::DeserializeOwned>(settings: &str) -> Result<T, crate::Error> {
    one(settings).decode_settings(|set| set.decode("inbox"))
}

#[test]
fn keys_must_match_the_deserialized_fields_without_serialize() {
    let decoded: Sample =
        decode(r#"{"poll_interval_ms":250,"max_attempts":3,"Untagged":true}"#).unwrap();
    assert_eq!(
        decoded,
        Sample {
            poll_interval_ms: 250,
            max_attempts: 3,
            untagged: true,
            ignored: 0,
        }
    );
    for raw in [
        r#"{"poll_interval_ms":250,"max_attempts":3}"#,
        r#"{"poll_interval_ms":250,"max_attempts":3,"Untagged":true,"extra":1}"#,
        r#"{"poll_interval_ms":250,"max_attempts":3,"Untagged":true,"ignored":1}"#,
        r#"{"poll_interval_ms":250.0,"max_attempts":3,"Untagged":true}"#,
    ] {
        assert!(decode::<Sample>(raw).is_err(), "{raw}");
    }
}

#[test]
fn every_profile_worker_is_decoded_exactly_once() {
    let loaded = load_workers(&[
        ("alpha", worker(true, r#"{"a":11,"b":true}"#)),
        ("zeta", worker(true, r#"{"a":22,"b":false}"#)),
    ])
    .unwrap();
    let (alpha, zeta) = loaded
        .decode_settings(|set| Ok((set.decode::<Inner>("zeta")?, set.decode::<Inner>("alpha")?)))
        .map(|(zeta, alpha)| (alpha, zeta))
        .unwrap();
    assert_eq!((alpha.a, zeta.a), (11, 22));
    assert!(
        loaded
            .decode_settings(|set| set.decode::<Inner>("alpha"))
            .is_err()
    );
    assert!(
        loaded
            .decode_settings(|set| Ok((
                set.decode::<Inner>("alpha")?,
                set.decode::<Inner>("alpha")?
            )))
            .is_err()
    );
    assert!(
        loaded
            .decode_settings(|set| {
                set.decode::<Inner>("alpha")?;
                set.decode::<Inner>("zeta")?;
                set.decode::<Inner>("extra")
            })
            .is_err()
    );
}

#[test]
fn ignored_decode_failures_remain_undecoded_and_cannot_be_retried() {
    let loaded = one(r#"{"a":11,"b":true}"#);
    let result = loaded.decode_settings(|set| {
        assert!(set.decode::<u8>("inbox").is_err());
        let retry = set.decode::<Inner>("inbox").unwrap_err();
        assert!(matches!(
            retry,
            crate::Error::Settings {
                problem: crate::SettingsProblem::AlreadyDecoded,
                ..
            }
        ));
        Ok(())
    });
    assert!(matches!(
        result,
        Err(crate::Error::UndecodedSettings(missing)) if missing == ["inbox"]
    ));
}

#[test]
fn only_successful_workers_count_toward_complete_settings() {
    let loaded = load_workers(&[
        ("alpha", worker(true, r#"{"a":11,"b":true}"#)),
        ("zeta", worker(true, r#"{"a":22,"b":false}"#)),
    ])
    .unwrap();
    let result = loaded.decode_settings(|set| {
        set.decode::<Inner>("alpha")?;
        assert!(set.decode::<u8>("zeta").is_err());
        Ok(())
    });
    assert!(matches!(
        result,
        Err(crate::Error::UndecodedSettings(missing)) if missing == ["zeta"]
    ));
}

#[derive(Debug, Deserialize)]
struct Holder<T> {
    value: T,
}

fn rejects_null<T: serde::de::DeserializeOwned>() -> bool {
    decode::<Holder<T>>(r#"{"value":null}"#).is_err()
}

#[test]
fn null_requires_an_option_field() {
    let rejected = [
        rejects_null::<i64>(),
        rejects_null::<bool>(),
        rejects_null::<String>(),
        rejects_null::<Inner>(),
        rejects_null::<Vec<i64>>(),
        rejects_null::<BTreeMap<String, i64>>(),
        rejects_null::<[i64; 1]>(),
        rejects_null::<Option<i64>>(),
    ];
    assert_eq!(rejected, [true, true, true, true, true, true, true, false]);
    let decoded = [r#"{"value":null}"#, r#"{"value":0}"#]
        .map(|raw| decode::<Holder<Option<i64>>>(raw).unwrap().value);
    assert_eq!(decoded, [None, Some(0)]);
    assert!(decode::<Holder<Option<i64>>>("{}").is_err());
}

#[derive(Debug, Deserialize)]
struct Nested {
    inner: Option<Inner>,
    items: Vec<Inner>,
    array: [Inner; 1],
    named: BTreeMap<String, Inner>,
}

const NESTED: &str = r#"{"inner":{"a":1,"b":false},"items":[{"a":2,"b":true}],"array":[{"a":3,"b":false}],"named":{"first":{"a":4,"b":true}}}"#;

fn nested_rejected(from: &str, to: &str) -> bool {
    let raw = NESTED.replacen(from, to, 1);
    assert_ne!(raw, NESTED, "{from}");
    decode::<Nested>(&raw).is_err()
}

#[test]
fn nested_structures_need_exact_keys() {
    let decoded: Nested = decode(NESTED).unwrap();
    assert_eq!(
        (
            decoded.inner,
            decoded.items,
            decoded.array,
            decoded.named["first"]
        ),
        (
            Some(Inner { a: 1, b: false }),
            vec![Inner { a: 2, b: true }],
            [Inner { a: 3, b: false }],
            Inner { a: 4, b: true },
        )
    );
    let rejected = [
        (r#"{"a":1,"b":false}"#, r#"{"a":1}"#),
        (r#"{"a":1,"b":false}"#, r#"{"a":1,"b":false,"extra":0}"#),
        (r#"{"a":1,"b":false}"#, r#"{"A":1,"b":false}"#),
        (r#"{"a":1,"b":false}"#, r#"{"a":1,"b":null}"#),
        (r#"{"a":2,"b":true}"#, r#"{"a":2}"#),
        (r#"[{"a":2,"b":true}]"#, "[null]"),
        (r#"[{"a":3,"b":false}]"#, r#"[{"b":false}]"#),
        (r#"{"a":4,"b":true}"#, r#"{"a":4}"#),
        (r#"{"a":4,"b":true}"#, "null"),
        (r#""inner":{"a":1,"b":false},"#, ""),
    ]
    .map(|(from, to)| nested_rejected(from, to));
    assert_eq!(rejected, [true; 10]);
}

#[test]
fn nested_struct_positions_must_be_objects() {
    let rejected = [
        (r#"{"a":1,"b":false}"#, "[1,false]"),
        (r#"[{"a":2,"b":true}]"#, "[[2,true]]"),
        (r#"{"first":{"a":4,"b":true}}"#, r#"{"first":[4,true]}"#),
    ]
    .map(|(from, to)| nested_rejected(from, to));
    assert_eq!(rejected, [true; 3]);
}

#[test]
fn intentional_nulls_survive_through_options() {
    #[derive(Debug, Deserialize)]
    struct Pointers {
        primary_timeout_ms: Option<i64>,
        inner: Option<Node>,
        items: Vec<Option<Node>>,
        named: BTreeMap<String, Option<Node>>,
    }
    let raw = r#"{"primary_timeout_ms":null,"inner":{"value":1,"next":null},"items":[null,{"value":2,"next":null}],"named":{"empty":null}}"#;
    let decoded: Pointers = decode(raw).unwrap();
    assert_eq!(decoded.primary_timeout_ms, None);
    assert_eq!(
        decoded.inner,
        Some(Node {
            value: 1,
            next: None
        })
    );
    assert_eq!(
        decoded.items,
        [
            None,
            Some(Node {
                value: 2,
                next: None
            })
        ]
    );
    assert_eq!(decoded.named["empty"], None);
    assert!(
        decode::<Pointers>(&raw.replacen(r#""next":null"#, r#""next":{"value":3}"#, 1)).is_err()
    );
}

#[test]
fn duplicate_and_trailing_settings_fail_profile_loading() {
    for settings in [r#"{"a":1,"a":2,"b":true}"#, r#"{"a":1,"b":true} {}"#] {
        assert!(
            load_workers(&[("inbox", worker(true, settings))]).is_err(),
            "{settings}"
        );
    }
}

#[test]
fn failures_name_the_worker_and_the_problem() {
    let loaded = load_workers(&[
        ("alpha", worker(true, r#"{"a":11,"b":true}"#)),
        ("zeta", worker(true, r#"{"a":22,"b":false}"#)),
    ])
    .unwrap();
    let failures = [
        loaded.decode_settings(|set| set.decode::<Inner>("missing")),
        loaded.decode_settings(|set| {
            set.decode::<Inner>("alpha")?;
            set.decode::<Inner>("alpha")
        }),
        loaded.decode_settings(|set| set.decode::<Inner>("alpha")),
        loaded.decode_settings(|set| {
            set.decode::<Inner>("zeta")?;
            set.decode::<Holder<i64>>("alpha").map(|_| Inner::default())
        }),
    ]
    .map(|result| result.unwrap_err().to_string());
    assert_eq!(
        failures[..3],
        [
            "workercontract: decode missing settings: worker is missing",
            "workercontract: decode alpha settings: worker was already decoded",
            r#"workercontract: worker settings: decoder worker set must match profile; missing ["zeta"]"#,
        ]
    );
    assert!(failures[3].starts_with("workercontract: decode alpha settings: settings:"));
    assert!(failures[3].contains("unknown field `a`"));
    let empty_err = one("{}")
        .decode_settings(|set| set.decode::<Holder<i64>>("inbox"))
        .unwrap_err()
        .to_string();
    assert!(empty_err.contains("missing field `value`"));
}
