use std::path::Path;

use tracing::subscriber::with_default;

use super::{POLICY, Sink, config, start};

fn one_line(emit: impl FnOnce()) -> String {
    let sink = Sink::default();
    let mut settings = config(Path::new("unused"));
    settings.dir = None;
    let (subscriber, _guard) = start(&settings, &sink);
    with_default(subscriber, emit);
    let lines = sink.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    lines[0].clone()
}

fn lines_with_dotted(dotted_groups: bool, emit: impl FnOnce()) -> Vec<String> {
    let sink = Sink::default();
    let mut settings = config(Path::new("unused"));
    settings.dir = None;
    settings.policy.dotted_groups = dotted_groups;
    let (subscriber, _guard) = start(&settings, &sink);
    with_default(subscriber, emit);
    sink.lines()
}

#[test]
fn span_fields_with_a_shared_prefix_form_one_group() {
    let line = one_line(|| {
        let span = tracing::info_span!(
            "req",
            http.method = "GET",
            room_id = "r1",
            http.path = "/a",
            a.b.c = 1,
            a.d = 2,
            a.b.e = 3
        );
        let _entered = span.enter();
        tracing::info!("served");
    });
    assert!(
        line.contains(
            r#","http":{"method":"GET","path":"/a"},"room_id":"r1","a":{"b":{"c":1,"e":3},"d":2}}"#
        ),
        "{line}"
    );
    jsonv::validate(line.trim_end_matches('\n')).expect("valid JSON");
}

#[test]
fn event_fields_with_a_shared_prefix_form_one_group() {
    let line = one_line(|| {
        tracing::info!(
            http.method = "GET",
            room_id = "r1",
            http.path = "/a",
            "served"
        );
    });
    assert!(
        line.contains(r#","http":{"method":"GET","path":"/a"},"room_id":"r1"}"#),
        "{line}"
    );
    jsonv::validate(line.trim_end_matches('\n')).expect("valid JSON");
}

#[test]
fn repeated_event_and_span_fields_merge_with_zero_duplicate_keys() {
    let line = one_line(|| {
        let span = tracing::info_span!(
            "req",
            http.method = "GET",
            http.code = 1,
            room = "secret",
            dup = "span"
        );
        let _entered = span.enter();
        tracing::info!(
            http.code = 2,
            http.path = "/v1",
            room_id = "r1",
            dup = "event1",
            dup = "event2",
            "served"
        );
    });
    jsonv::validate(line.trim_end_matches('\n')).expect("valid JSON without duplicate keys");
    assert!(
        line.contains(r#""http":{"method":"GET","code":2,"path":"/v1"}"#),
        "{line}"
    );
    assert!(line.contains(r#""room":"***REDACTED***""#), "{line}");
    assert!(line.contains(r#""dup":"event2""#), "{line}");
    assert_eq!(line.matches("\"dup\"").count(), 1, "{line}");
}

#[test]
fn recorded_span_fields_rejoin_their_group() {
    let line = one_line(|| {
        let span = tracing::info_span!(
            "req",
            http.method = "GET",
            http.status = tracing::field::Empty
        );
        span.record("http.status", 200);
        let _entered = span.enter();
        tracing::info!("served");
    });
    assert!(
        line.contains(r#","http":{"method":"GET","status":200}}"#),
        "{line}"
    );
    jsonv::validate(line.trim_end_matches('\n')).expect("valid JSON");
}

#[test]
fn malformed_group_names_stay_literal_and_keep_field_masking() {
    let line = one_line(|| {
        tracing::info!(
            ".leading" = 1,
            "time..zone" = "KST",
            "trailing." = 2,
            "session..room" = "private",
            http.response.status = 204,
            "served"
        );
    });
    jsonv::validate(line.trim_end_matches('\n')).expect("unique keys");
    let value: serde_json::Value = serde_json::from_str(&line).expect("JSON");
    assert_eq!(value[".leading"], 1);
    assert_eq!(value["time..zone"], "KST");
    assert_eq!(value["trailing."], 2);
    assert_eq!(value["session..room"], "***REDACTED***");
    assert_eq!(value["http"]["response"]["status"], 204);
    assert!(!line.contains("private"));
}

#[test]
fn reserved_dotted_keys_preserve_user_fields_without_collisions() {
    let lines = lines_with_dotted(true, || {
        let span = tracing::info_span!("s", time = "span_time", source = "span_src");
        let _entered = span.enter();
        tracing::info!(
            time = "event_time",
            level = "custom",
            msg = "user_msg",
            time.zone = "KST",
            fields.user = 1,
            "body"
        );
        tracing::info!(
            fields = "literal",
            time = "t2",
            token = "secret_val",
            "second"
        );
    });
    for line in &lines {
        jsonv::validate(line.trim_end_matches('\n')).expect("valid RFC 8259 JSON");
    }
    assert!(lines[0].contains(r#""msg":"body""#), "{}", lines[0]);
    assert!(
        lines[0].contains(r#""fields":{"user":1,"time":{"zone":"KST"},"source":"span_src","level":"custom","msg":"user_msg"}"#),
        "{}",
        lines[0]
    );
    assert!(lines[1].contains(r#""fields":"literal""#), "{}", lines[1]);
    assert!(
        lines[1].contains(r#""_fields":{"time":"t2","source":"span_src"}"#),
        "{}",
        lines[1]
    );
    assert!(
        lines[1].contains(r#""token":"***REDACTED***""#),
        "{}",
        lines[1]
    );
}

#[test]
fn reserved_flat_keys_preserve_user_fields_without_collisions() {
    let flat = lines_with_dotted(false, || {
        tracing::info!(
            time = "flat_time",
            level = "flat_lvl",
            room = "secret",
            "flat"
        );
    });
    jsonv::validate(flat[0].trim_end_matches('\n')).expect("valid flat JSON");
    assert!(
        flat[0].contains(r#""fields":{"time":"flat_time","level":"flat_lvl"}"#),
        "{}",
        flat[0]
    );
    assert!(
        flat[0].contains(r#""room":"***REDACTED***""#),
        "{}",
        flat[0]
    );
}

#[test]
fn all_emitted_lines_pass_jsonv_validate_invariant() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sink = Sink::default();
    let mut settings = config(dir.path());
    settings.policy = POLICY;
    let (subscriber, guard) = start(&settings, &sink);
    let pad = "a".repeat(70_000);
    with_default(subscriber, || {
        let outer = tracing::info_span!("outer", request_id = "r1", a = 1, b.c = 2);
        let _outer = outer.enter();
        tracing::error!(
            nan = f64::NAN,
            inf = f64::INFINITY,
            ninf = f64::NEG_INFINITY,
            finite = 1.25_f64,
            ctrl = "\x00\x08\x0c\n\r\t\"\\",
            b = "override_obj",
            a.nested = true,
            token = "abc",
            "msg token=xyz"
        );
        tracing::warn!(
            event = "big",
            request_id = "r2",
            payload = pad.as_str(),
            "oversized"
        );
    });
    let path = guard.path().expect("file lane").to_path_buf();
    drop(guard);
    for line in sink.lines().into_iter().chain(super::file_lines(&path)) {
        jsonv::validate(line.trim_end_matches('\n'))
            .unwrap_or_else(|err| panic!("invalid JSON line: {err:?}\nline={line}"));
    }
}
