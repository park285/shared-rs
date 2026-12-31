use serde::Serialize;
use serde_json::json;
use std::assert_matches;

use super::{Bundle, Contract, Entry, Error, Key, Message, Problem, Scope, Spec};

fn key(name: &str) -> Key {
    Key::new(name, "ko", "plain")
}

fn text(name: &str, scope: Scope, body: &str) -> Entry {
    Entry {
        key: key(name),
        scope,
        body: body.into(),
    }
}

fn bundle(entries: Vec<Entry>) -> Bundle {
    Bundle {
        id: "a".into(),
        contract_id: "game".into(),
        defaults_ref: "v1".into(),
        entries,
    }
}

fn problem(spec: Spec, body: &str) -> Problem {
    let entry = text(&spec.key.name, Scope::Base, body);
    let contract = Contract::new("game", [spec]).unwrap();
    let error = contract.validate(bundle(vec![entry])).unwrap_err();
    let Error::Template { problem, .. } = error else {
        panic!("{error}")
    };
    problem
}

#[derive(Serialize)]
struct Status<'a> {
    number: u8,
    question: &'a str,
    answer: &'a str,
}

impl Message for Status<'_> {
    const KEY: &'static str = "status.entry";
}

#[test]
fn typed_messages_are_composed_without_reinterpreting_values() {
    let contract = Contract::new(
        "game",
        [
            Spec::simple(key(Status::KEY), &["number", "question", "answer"]),
            Spec::simple(key("status.latest"), &["entry"]),
            Spec::simple(key("status.history"), &[]),
        ],
    )
    .unwrap();
    let catalog = contract
        .validate(bundle(vec![
            text(Status::KEY, Scope::Base, "Q{number} {question} → {answer}"),
            text("status.latest", Scope::Base, "▶ {entry}"),
            text("status.history", Scope::Base, "이전 문답"),
        ]))
        .unwrap();
    let view = catalog.for_room("a", "ko", "plain");
    let rendered = view
        .render(&Status {
            number: 7,
            question: "{guess}와 {answer}?",
            answer: "예",
        })
        .unwrap();
    let latest = view
        .render_key("status.latest", &json!({"entry":rendered}))
        .unwrap();
    assert_eq!(latest, "▶ Q7 {guess}와 {answer}? → 예");
    assert_eq!(view.render_key("status.history", &()).unwrap(), "이전 문답");
}

#[test]
fn overrides_follow_exact_locale_and_variant() {
    let english = Key::new("key", "en", "plain");
    let rich = Key::new("key", "ko", "richtext");
    let specs = [key("key"), english.clone(), rich.clone()].map(|k| Spec::simple(k, &[]));
    let catalog = Contract::new("game", specs)
        .unwrap()
        .validate(bundle(vec![
            text("key", Scope::Room("a".into()), "방"),
            text("key", Scope::Global, "전역"),
            text("key", Scope::Base, "기본"),
            Entry {
                key: english,
                scope: Scope::Base,
                body: "base".into(),
            },
            Entry {
                key: rich,
                scope: Scope::Base,
                body: "서식".into(),
            },
        ]))
        .unwrap();
    let show = |room, locale, variant| {
        catalog
            .for_room(room, locale, variant)
            .render_key("key", &())
    };
    assert_eq!(show("a", "ko", "plain").unwrap(), "방");
    assert_eq!(show("b", "ko", "plain").unwrap(), "전역");
    assert_eq!(show("a", "en", "plain").unwrap(), "base");
    assert_eq!(show("a", "ko", "richtext").unwrap(), "서식");
    assert!(show("a", "en", "richtext").is_err());
}

#[test]
fn malformed_placeholders_fail_before_activation() {
    let spec = Spec::simple(key("bot.status"), &["Name"]);
    for body in ["{}", "{Name", "}", "{{Name}}", "{Name}{a.b}", "{1}"] {
        assert_matches!(problem(spec.clone(), body), Problem::Syntax);
    }
}

#[test]
fn undeclared_and_missing_names_fail_before_activation() {
    let spec = Spec::simple(key("bot.status"), &["Name"]);
    assert_matches!(problem(spec.clone(), "{name}"), Problem::Unknown(n) if n == "name");
    assert_matches!(problem(spec, "hello"), Problem::Omitted(n) if n == "Name");
}

#[test]
fn optional_fields_need_not_appear_and_missing_values_do_not_leak_placeholders() {
    let mut spec = Spec::simple(key("vote"), &["count"]);
    spec.optional.insert("total".into());
    let catalog = Contract::new("game", [spec])
        .unwrap()
        .validate(bundle(vec![text("vote", Scope::Base, "{count} / {count}")]))
        .unwrap();
    let view = catalog.for_room("a", "ko", "plain");
    assert_eq!(
        view.render_key("vote", &json!({"count":3, "total":5}))
            .unwrap(),
        "3 / 3"
    );
    for args in [json!({}), json!({"count":null}), json!({"count":[]})] {
        assert_matches!(
            view.render_key("vote", &args),
            Err(Error::Template {
                problem: Problem::Argument(_),
                ..
            }),
        );
    }
}

#[test]
fn complete_unique_base_and_known_keys_are_required() {
    let contract = Contract::new("game", [Spec::simple(key("a"), &[])]).unwrap();
    let base = text("a", Scope::Base, "a");
    let mut wrong = bundle(vec![base.clone()]);
    wrong.contract_id = "other".into();
    assert_matches!(contract.validate(wrong), Err(Error::Bundle));
    for entries in [
        vec![],
        vec![text("a", Scope::Global, "g")],
        vec![base.clone(), base.clone()],
        vec![base.clone(), text("b", Scope::Base, "b")],
        vec![base.clone(), text("a", Scope::Room(" ".into()), "r")],
        vec![base, text("a", Scope::Global, "\0")],
    ] {
        assert!(contract.validate(bundle(entries)).is_err());
    }
}

#[test]
fn limits_cover_source_samples_and_runtime_utf8_bytes() {
    let mut spec = Spec::simple(key("x"), &["v"]);
    spec.max_source_bytes = 3;
    spec.max_output_bytes = 3;
    assert_matches!(problem(spec.clone(), "{v}!"), Problem::TooLong);
    spec.samples = vec![json!({"v":""}), json!({"v":"안녕"})];
    assert_matches!(problem(spec.clone(), "{v}"), Problem::TooLong);
    spec.samples.pop();
    let catalog = Contract::new("game", [spec])
        .unwrap()
        .validate(bundle(vec![text("x", Scope::Base, "{v}")]))
        .unwrap();
    let view = catalog.for_room("a", "ko", "plain");
    assert_eq!(view.render_key("x", &json!({"v":"봄"})).unwrap(), "봄");
    assert!(view.render_key("x", &json!({"v":"여름"})).is_err());
}

#[cfg(feature = "minijinja")]
fn jinja_spec() -> Spec {
    let mut spec = Spec::simple(key("x"), &["names"]);
    spec.engine = super::Engine::MiniJinja;
    spec.samples = vec![json!({"names":[]}), json!({"names":["<a>"]})];
    spec.max_output_bytes = 8;
    spec
}

#[cfg(feature = "minijinja")]
#[test]
fn jinja_rejects_unavailable_variables_including_sample_failures() {
    let spec = jinja_spec();
    assert_matches!(
        problem(spec.clone(), "{{ names }}{{ secret }}"),
        Problem::Unknown(_)
    );
    assert_matches!(problem(spec, "{{ names[0] }}"), Problem::Jinja(_));
}

#[cfg(feature = "minijinja")]
#[test]
fn jinja_runtime_is_strict_and_bounded() {
    let spec = jinja_spec();
    let body = "{% for name in names %}{{ name }}{% endfor %}\n";
    let catalog = Contract::new("game", [spec])
        .unwrap()
        .validate(bundle(vec![text("x", Scope::Base, body)]))
        .unwrap();
    let view = catalog.for_room("a", "ko", "plain");
    assert_eq!(
        view.render_key("x", &json!({"names":["<a>", "b"]}))
            .unwrap(),
        "<a>b\n"
    );
    assert!(view.render_key("x", &json!({})).is_err());
    assert_matches!(
        view.render_key("x", &json!({"names":["12345678"]})),
        Err(Error::Template {
            problem: Problem::TooLong,
            ..
        }),
    );
}

#[test]
fn legacy_substitution_only_replaces_known_names_once() {
    let params: [super::LegacyParam<'_>; 2] = [("Name", &"{Usage}"), ("Usage", &3)];
    for (input, expected) in [
        ("{Name} {Usage}", "{Usage} 3"),
        ("{{Name}}", "{{Usage}}"),
        ("{a{Name}", "{a{Usage}"),
        ("{Name", "{Name"),
        ("{Unknown}{Usage}", "{Unknown}3"),
        ("}{Name}{", "}{Usage}{"),
        ("", ""),
    ] {
        assert_eq!(super::fill_legacy(input, &params), expected);
    }
    let prefix = "{a".repeat(100_000);
    let result = super::fill_legacy(&format!("{prefix}{{Usage}}"), &params);
    assert_eq!(result, format!("{prefix}3"));
}

#[test]
fn rebase_carries_over_overrides_and_exposes_removed_keys() {
    let old = bundle(vec![
        text("a", Scope::Base, "v1"),
        text("a", Scope::Room("r".into()), "local"),
    ]);
    let next = old.rebase("b", "git/v2", [(key("a"), "v2".into())]);
    let contract = Contract::new("game", [Spec::simple(key("a"), &[])]).unwrap();
    let catalog = contract.validate(next).unwrap();
    let show = |room| {
        catalog
            .for_room(room, "ko", "plain")
            .render_key("a", &())
            .unwrap()
    };
    assert_eq!(show("r"), "local");
    assert_eq!(show("other"), "v2");
    assert!(contract.validate(old.rebase("c", "git/v3", [])).is_err());
}

#[test]
fn batches_preserve_positions_and_separate_channel_and_room_ids() {
    use super::RenderRequest;

    let contract = Contract::new("game", [Spec::simple(key("post"), &["name"])]).unwrap();
    let catalog = contract
        .validate(bundle(vec![
            text("post", Scope::Base, "default {name}"),
            text("post", Scope::Global, "global {name}"),
            text("post", Scope::Room("A".into()), "room {name}"),
            text("post", Scope::Channel("A".into()), "channel {name}"),
        ]))
        .unwrap();
    let ask = |scope| RenderRequest::new(key("post"), scope, &json!({"name":"x"})).unwrap();
    let channel = ask(Scope::Channel("A".into()));
    let mut missing = channel.clone();
    missing.key.variant = "richtext".into();
    let results = catalog.render_batch(&[
        channel.clone(),
        missing,
        ask(Scope::Room("A".into())),
        ask(Scope::Channel("B".into())),
        channel,
    ]);
    assert_eq!(results.len(), 5);
    assert_eq!(results[0].as_ref().unwrap(), "channel x");
    assert!(results[1].is_err());
    assert_eq!(results[2].as_ref().unwrap(), "room x");
    assert_eq!(results[3].as_ref().unwrap(), "global x");
    assert_eq!(results[4].as_ref().unwrap(), "channel x");
    assert!(catalog.render_batch(&[]).is_empty());
}

#[test]
fn paired_channels_must_cover_the_same_variants_per_locale() {
    let rich = Key::new("post", "ko", "richtext");
    let contract = Contract::new(
        "game",
        [
            Spec::simple(key("post"), &[]),
            Spec::simple(rich.clone(), &[]),
        ],
    )
    .unwrap()
    .require_channel_variants();
    let channel = Scope::Channel("A".into());
    let mut candidate = bundle(vec![
        text("post", Scope::Base, "plain"),
        Entry {
            key: rich.clone(),
            scope: Scope::Base,
            body: "rich".into(),
        },
        text("post", channel.clone(), "custom"),
    ]);
    assert_matches!(
        contract.validate(candidate.clone()),
        Err(Error::Template {
            problem: Problem::ChannelVariants,
            ..
        }),
    );
    candidate.entries.push(Entry {
        key: rich,
        scope: channel,
        body: "custom rich".into(),
    });
    let catalog = contract.validate(candidate).unwrap();
    assert_eq!(
        catalog
            .for_channel("A", "ko", "richtext")
            .render_key("post", &())
            .unwrap(),
        "custom rich"
    );
}

#[test]
fn channel_variants_compare_channel_ids_within_each_name_and_locale() {
    let keys = [
        Key::new("a", "en", "plain"),
        Key::new("a", "ko", "plain"),
        Key::new("a", "ko", "rich"),
        Key::new("b", "ko", "plain"),
    ];
    let contract = Contract::new(
        "game",
        keys.iter().cloned().map(|key| Spec::simple(key, &[])),
    )
    .unwrap()
    .require_channel_variants();
    let mut entries: Vec<_> = keys
        .iter()
        .map(|key| Entry {
            key: key.clone(),
            scope: Scope::Base,
            body: "base".into(),
        })
        .collect();
    for key in &keys[1..=2] {
        entries.push(Entry {
            key: key.clone(),
            scope: Scope::Channel("A".into()),
            body: "custom".into(),
        });
    }
    let catalog = contract.validate(bundle(entries.clone())).unwrap();
    assert_eq!(
        catalog
            .for_channel("A", "en", "plain")
            .render_key("a", &())
            .unwrap(),
        "base"
    );
    entries.last_mut().unwrap().scope = Scope::Channel("B".into());
    assert_matches!(
        contract.validate(bundle(entries)),
        Err(Error::Template { key, problem: Problem::ChannelVariants }) if key == keys[2],
    );
}

#[test]
fn literals_keep_application_format_tokens_and_braces_intact() {
    let mut spec = Spec::simple(key("time/short"), &[]);
    spec.engine = super::Engine::Literal;
    let contract = Contract::new("game", [spec]).unwrap();
    let body = "%H:%M {} {user}";
    let catalog = contract
        .validate(bundle(vec![text("time/short", Scope::Base, body)]))
        .unwrap();
    assert_eq!(
        catalog
            .for_channel("A", "ko", "plain")
            .render_key("time/short", &())
            .unwrap(),
        body
    );
}

#[cfg(feature = "minijinja")]
#[test]
fn application_filters_are_used_for_validation_and_rendering_with_the_same_limits() {
    fn register(env: &mut minijinja::Environment<'_>) {
        env.add_filter("displayline", |value: &str| value.replace('\n', " "));
        env.add_filter("mdsafe", |value: &str| value.replace('*', "\\*"));
    }
    let mut spec = Spec::simple(key("alert"), &["title"]);
    spec.engine = super::Engine::MiniJinja;
    spec.samples.push(json!({"title":"sample"}));
    spec.max_output_bytes = 12;
    let draft = bundle(vec![text(
        "alert",
        Scope::Base,
        "{{ title | displayline | mdsafe }}",
    )]);
    let contract = Contract::new("game", [spec]).unwrap();
    assert!(contract.validate(draft.clone()).is_err());
    let catalog = contract
        .with_jinja_filters(register)
        .validate(draft)
        .unwrap();
    let view = catalog.for_channel("channel", "ko", "plain");
    assert_eq!(
        view.render_key("alert", &json!({"title":"A\nB*"})).unwrap(),
        "A B\\*"
    );
    assert!(
        view.render_key("alert", &json!({"title":"*******"}))
            .is_err()
    );
}
