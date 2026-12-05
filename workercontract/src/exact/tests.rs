use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{decode, shape};

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Tag {
    a: i64,
}

#[test]
fn shape_signatures_ignore_item_order_and_keep_names_apart() {
    assert_eq!(
        shape(&json!([1, {"a": [null]}])),
        shape(&json!([{"a": ["x"]}, 2]))
    );
    assert_ne!(
        shape(&json!({"a\",\"b": 1})),
        shape(&json!({"a": 1, "b": 1}))
    );
    assert_ne!(
        shape(&json!({"a": [[1], 1]})),
        shape(&json!({"a": [[1, 1]]}))
    );
    assert_ne!(shape(&json!([{}])), shape(&json!({})));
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

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Rule {
    rank: i64,
    limit: Option<Limit>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Limit {
    per_minute: i64,
}

#[test]
fn reordered_set_items_are_matched_by_shape() {
    let reordered = json!([
        {"rank": 2, "limit": {"per_minute": 5}},
        {"rank": 1, "limit": null},
    ]);
    let misspelled = json!([
        {"rank": 2, "limit": {"per_minute": 5, "burst": 1}},
        {"rank": 1, "limit": null},
    ]);
    let accepted = decode::<BTreeSet<Rule>>(&reordered, "settings.rules");
    let refused = decode::<BTreeSet<Rule>>(&misspelled, "settings.rules");
    assert_eq!(
        accepted,
        Ok(BTreeSet::from([
            Rule {
                rank: 1,
                limit: None
            },
            Rule {
                rank: 2,
                limit: Some(Limit { per_minute: 5 })
            },
        ]))
    );
    assert!(refused.is_err(), "{refused:?}");
}
