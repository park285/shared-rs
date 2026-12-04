use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::decode;

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Tag {
    a: i64,
}

#[test]
fn collapsed_collections_are_refused() {
    let outcomes = [
        json!([{"a": 1}, {"a": 2}]),
        json!([{"a": 1}, {"a": 1, "typo": 5}]),
        json!([{"a": 1}, {"a": 1}]),
    ]
    .map(|raw| decode::<BTreeSet<Tag>>(&raw, "settings.tags"));
    assert_eq!(
        outcomes,
        [
            Ok(BTreeSet::from([Tag { a: 1 }, Tag { a: 2 }])),
            Err("settings.tags: 2 items decode to 1".to_owned()),
            Err("settings.tags: 2 items decode to 1".to_owned()),
        ]
    );
}
