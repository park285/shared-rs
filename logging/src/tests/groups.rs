use std::path::Path;

use tracing::subscriber::with_default;

use super::{Sink, config, start};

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
}

#[test]
fn repeated_event_fields_are_all_written() {
    let line = one_line(|| {
        tracing::info!(http.code = 1, room_id = "r1", http.code = 2, "served");
    });
    assert!(
        line.contains(r#","http":{"code":1,"code":2},"room_id":"r1"}"#),
        "{line}"
    );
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
}
