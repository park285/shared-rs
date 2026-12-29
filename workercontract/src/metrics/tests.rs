use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tempfile::TempDir;

use super::{Labels, MetricFamily, MetricSample, MetricType, MetricValue, write_prometheus};
use crate::registry::tests::{OBSERVED, fixture_registry, memory, running};
use crate::tests::{VALID_HASH, at, load_workers, sample_at, worker, write_file};
use crate::{Identity, ProfileFileChecker, Registry, RegistryBuilder, Totals, load_profile_file};

const WORKER_LABELS: [&str; 6] = [
    "queue_backend",
    "queue_scope",
    "runtime",
    "stack_role",
    "stack_service",
    "worker",
];

fn family<'a>(families: &'a [MetricFamily], suffix: &str) -> &'a MetricFamily {
    families
        .iter()
        .find(|family| family.name == format!("iris_stack_worker_{suffix}"))
        .unwrap()
}

fn workers_in(family: &MetricFamily) -> Vec<&str> {
    family
        .samples
        .iter()
        .map(|sample| sample.labels["worker"].as_str())
        .collect()
}

fn label_names(sample: &MetricSample) -> BTreeSet<&str> {
    sample.labels.keys().copied().collect()
}

#[test]
fn families_use_the_exact_names_and_types_in_order() {
    let families = fixture_registry().metrics(sample_at(OBSERVED));
    let names: Vec<&str> = families
        .iter()
        .map(|family| family.name.trim_start_matches("iris_stack_worker_"))
        .collect();
    assert_eq!(
        names,
        [
            "profile_info",
            "profile_file_match",
            "profile_file_last_check_timestamp_seconds",
            "policy_info",
            "enabled",
            "configured_workers",
            "running_workers",
            "attempt_timeout_seconds",
            "max_queue_age_seconds",
            "queue_bounded",
            "queue_capacity",
            "queue_depth",
            "in_flight",
            "oldest_queued_age_seconds",
            "oldest_in_flight_age_seconds",
            "queue_snapshot_success",
            "queue_snapshot_last_success_timestamp_seconds",
            "admissions_total",
            "attempts_total",
            "discarded_total",
        ]
    );
    let counters: Vec<String> = families
        .iter()
        .filter(|family| family.kind == MetricType::Counter)
        .map(|family| family.name.to_owned())
        .collect();
    assert_eq!(
        counters,
        names_with_prefix(&["admissions_total", "attempts_total", "discarded_total"])
    );
}

fn names_with_prefix(suffixes: &[&str]) -> Vec<String> {
    suffixes
        .iter()
        .map(|suffix| format!("iris_stack_worker_{suffix}"))
        .collect()
}

#[test]
fn profile_and_worker_series_use_the_exact_labels() {
    let families = fixture_registry().metrics(sample_at(OBSERVED));
    let profile = &family(&families, "profile_info").samples[0];
    let policy = &family(&families, "policy_info").samples[0];
    let admission = &family(&families, "admissions_total").samples[0];
    let mut policy_labels = BTreeSet::from(WORKER_LABELS);
    policy_labels.extend(["attempt_timeout_mode", "queue_age_mode"]);
    let mut admission_labels = BTreeSet::from(WORKER_LABELS);
    admission_labels.insert("result");
    assert_eq!(
        [
            label_names(profile),
            label_names(&family(&families, "profile_file_match").samples[0]),
            label_names(&family(&families, "enabled").samples[0]),
            label_names(policy),
            label_names(admission)
        ],
        [
            BTreeSet::from([
                "contract_version",
                "profile_hash",
                "profile_id",
                "runtime",
                "stack_role",
                "stack_service"
            ]),
            BTreeSet::from(["runtime", "stack_role", "stack_service"]),
            BTreeSet::from(WORKER_LABELS),
            policy_labels,
            admission_labels,
        ]
    );
    let values = [
        &profile.labels["profile_hash"],
        &profile.labels["runtime"],
        &policy.labels["attempt_timeout_mode"],
        &policy.labels["queue_age_mode"],
    ];
    assert_eq!(values, [VALID_HASH, "rust", "per_job", "fixed"]);
}

#[test]
fn policy_series_exist_only_for_fixed_or_bounded_policies() {
    let families = fixture_registry().metrics(sample_at(OBSERVED));
    assert_eq!(
        [
            workers_in(family(&families, "attempt_timeout_seconds")),
            workers_in(family(&families, "queue_capacity"))
        ],
        [
            ["compaction", "draw", "summary", "webhook_inbox"],
            ["command", "compaction", "draw", "summary"],
        ]
    );
    assert_eq!(
        family(&families, "attempt_timeout_seconds").samples[0].value,
        MetricValue::Seconds { millis: 20_000 }
    );
}

#[test]
fn observation_series_follow_availability() {
    let families = fixture_registry().metrics(sample_at(OBSERVED));
    assert_eq!(
        [
            workers_in(family(&families, "queue_depth")),
            workers_in(family(&families, "oldest_queued_age_seconds")),
            workers_in(family(&families, "running_workers")),
            workers_in(family(&families, "in_flight")),
            workers_in(family(&families, "oldest_in_flight_age_seconds"))
        ],
        [
            ["command", "compaction", "draw", "summary"],
            ["command", "compaction", "draw", "summary"],
            ["command", "compaction", "summary", "webhook_inbox"],
            ["command", "compaction", "summary", "webhook_inbox"],
            ["command", "compaction", "summary", "webhook_inbox"],
        ]
    );
    let success: Vec<MetricValue> = family(&families, "queue_snapshot_success")
        .samples
        .iter()
        .map(|sample| sample.value)
        .collect();
    assert_eq!(
        success,
        [true, true, true, true, false].map(MetricValue::Flag)
    );
    let counts = [
        "queue_snapshot_last_success_timestamp_seconds",
        "admissions_total",
        "attempts_total",
        "discarded_total",
    ]
    .map(|suffix| family(&families, suffix).samples.len());
    assert_eq!(counts, [5, 25, 30, 10]);
}

#[test]
fn worker_values_keep_counts_durations_and_timestamps_distinct() {
    let families = fixture_registry().metrics(sample_at(OBSERVED));
    let value = |suffix| {
        family(&families, suffix)
            .samples
            .iter()
            .find(|sample| sample.labels["worker"] == "webhook_inbox")
            .map(|sample| sample.value)
    };
    assert_eq!(value("enabled"), Some(MetricValue::Flag(true)));
    assert_eq!(value("in_flight"), Some(MetricValue::Count(2)));
    assert_eq!(
        value("max_queue_age_seconds"),
        Some(MetricValue::Seconds { millis: 600_000 })
    );
    assert_eq!(
        value("oldest_in_flight_age_seconds"),
        Some(MetricValue::Seconds { millis: 481 })
    );
    assert_eq!(
        value("queue_snapshot_last_success_timestamp_seconds"),
        Some(MetricValue::Timestamp {
            millis: OBSERVED - 16_000
        })
    );
    assert_eq!(value("queue_depth"), None);
}

#[test]
fn values_render_without_float_rounding() {
    for (value, text) in [
        (MetricValue::Flag(true), "1"),
        (MetricValue::Flag(false), "0"),
        (MetricValue::Count(u64::MAX), "18446744073709551615"),
        (MetricValue::Seconds { millis: 0 }, "0"),
        (MetricValue::Seconds { millis: 1 }, "0.001"),
        (MetricValue::Seconds { millis: 1_050 }, "1.05"),
        (MetricValue::Seconds { millis: 1_120 }, "1.12"),
        (MetricValue::Seconds { millis: 1_500 }, "1.5"),
        (
            MetricValue::Seconds {
                millis: 1_787_126_400_123,
            },
            "1787126400.123",
        ),
        (MetricValue::Timestamp { millis: -1_500 }, "-1.5"),
        (MetricValue::Timestamp { millis: -1 }, "-0.001"),
        (
            MetricValue::Timestamp {
                millis: 1_787_126_400_123,
            },
            "1787126400.123",
        ),
    ] {
        assert_eq!(value.to_string(), text);
    }
}

#[test]
fn exposition_escapes_help_and_label_values() {
    let families = [MetricFamily {
        name: "requests_total",
        help: "line1\nline2 C:\\path",
        kind: MetricType::Counter,
        samples: vec![
            MetricSample {
                labels: Labels::from([
                    ("status", "ok".to_owned()),
                    ("path", "a\\b\"c\nd".to_owned()),
                ]),
                value: MetricValue::Count(12),
            },
            MetricSample {
                labels: Labels::new(),
                value: MetricValue::Flag(true),
            },
        ],
    }];
    let mut text = Vec::new();
    write_prometheus(&mut text, &families).unwrap();
    assert_eq!(
        String::from_utf8(text).unwrap(),
        "# HELP requests_total line1\\nline2 C:\\\\path\n# TYPE requests_total counter\nrequests_total{path=\"a\\\\b\\\"c\\nd\",status=\"ok\"} 12\nrequests_total 1\n"
    );
}

#[test]
fn dense_escapes_do_not_fragment_unbuffered_writes() {
    #[derive(Default)]
    struct Sink {
        calls: usize,
        bytes: Vec<u8>,
    }

    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.calls += 1;
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let family = MetricFamily {
        name: "items",
        help: "queue\nsize",
        kind: MetricType::Gauge,
        samples: vec![MetricSample {
            labels: Labels::from([("key", "한\"\\\n".repeat(1024))]),
            value: MetricValue::Count(3),
        }],
    };
    let mut out = Sink::default();
    write_prometheus(&mut out, &[family]).unwrap();
    let label = "한\\\"\\\\\\n".repeat(1024);
    let expected =
        format!("# HELP items queue\\nsize\n# TYPE items gauge\nitems{{key=\"{label}\"}} 3\n");
    assert_eq!(out.bytes, expected.as_bytes());
    assert!(out.calls <= 2, "{} writes", out.calls);
}

#[test]
fn large_plain_labels_are_written_directly_without_copying_the_sample() {
    struct Sink<'a> {
        label: &'a [u8],
        direct: bool,
        other: Vec<u8>,
    }

    impl std::io::Write for Sink<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if std::ptr::eq(bytes, self.label) {
                self.direct = true;
            } else {
                assert!(bytes.len() < 1024);
                self.other.extend_from_slice(bytes);
            }
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            panic!("the caller owns flushing")
        }
    }

    let families = [MetricFamily {
        name: "items",
        help: "size",
        kind: MetricType::Gauge,
        samples: vec![MetricSample {
            labels: Labels::from([("key", "a".repeat(64 << 20))]),
            value: MetricValue::Count(3),
        }],
    }];
    let mut out = Sink {
        label: families[0].samples[0].labels["key"].as_bytes(),
        direct: false,
        other: Vec::new(),
    };
    write_prometheus(&mut out, &families).unwrap();
    assert!(out.direct);
    assert_eq!(
        out.other,
        b"# HELP items size\n# TYPE items gauge\nitems{key=\"\"} 3\n"
    );
}

#[test]
fn a_failed_buffered_write_is_not_retried_on_drop() {
    #[derive(Default)]
    struct FailOnce {
        calls: usize,
        bytes: Vec<u8>,
    }

    impl std::io::Write for FailOnce {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.calls += 1;
            if self.calls == 2 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            let size = bytes.len().min(3);
            self.bytes.extend_from_slice(&bytes[..size]);
            Ok(size)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut out = FailOnce::default();
    let family = MetricFamily {
        name: "items",
        help: "size",
        kind: MetricType::Gauge,
        samples: vec![MetricSample {
            labels: Labels::from([("key", "\"".repeat(32_768))]),
            value: MetricValue::Count(3),
        }],
    };
    let error = write_prometheus(&mut out, &[family]).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    assert_eq!(out.bytes, b"# H");
}

#[test]
fn family_output_propagates_write_errors_inside_an_escaped_label() {
    struct ShortWriter {
        remaining: usize,
        written: Vec<u8>,
    }

    impl std::io::Write for ShortWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.remaining == 0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            let size = self.remaining.min(bytes.len()).min(3);
            self.written.extend_from_slice(&bytes[..size]);
            self.remaining -= size;
            Ok(size)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let family = MetricFamily {
        name: "items",
        help: "queue\nsize",
        kind: MetricType::Gauge,
        samples: vec![MetricSample {
            labels: Labels::from([("key", "한\"줄".to_owned())]),
            value: MetricValue::Count(3),
        }],
    };
    let prefix = "# HELP items queue\\nsize\n# TYPE items gauge\nitems{key=\"한\\";
    let mut out = ShortWriter {
        remaining: prefix.len(),
        written: Vec::new(),
    };
    let error = write_prometheus(&mut out, &[family]).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    assert_eq!(out.written, prefix.as_bytes());
}

#[test]
fn streaming_write_prometheus_matches_family_output_byte_for_byte() {
    let registry = fixture_registry();
    let observed = sample_at(OBSERVED);
    let families = registry.metrics(observed);
    let mut expected = Vec::new();
    write_prometheus(&mut expected, &families).unwrap();
    let mut streamed = String::new();
    registry.write_prometheus(&mut streamed, observed).unwrap();
    assert_eq!(streamed, String::from_utf8(expected).unwrap());
}

#[test]
fn a_recorded_envelope_writes_the_same_text_as_its_registry() {
    let registry = fixture_registry();
    let observed = sample_at(OBSERVED);
    let mut expected = String::new();
    registry.write_prometheus(&mut expected, observed).unwrap();
    let envelope = registry.diagnostics(observed);
    let mut recorded = String::new();
    envelope
        .write_prometheus(registry.loaded().profile(), &mut recorded)
        .unwrap();
    assert_eq!(recorded, expected);
}

#[test]
fn an_envelope_is_not_written_against_another_worker_set() {
    let envelope = fixture_registry().diagnostics(sample_at(OBSERVED));
    let other = load_workers(&[("solo", worker(true, "{}"))]).unwrap();
    let mut text = String::new();
    assert!(
        envelope
            .write_prometheus(other.profile(), &mut text)
            .is_err()
    );
    assert_eq!(text, "");
}

fn observed_registry(reads: &Arc<AtomicUsize>) -> Registry {
    let loaded = load_workers(&[("solo", worker(true, "{}"))]).unwrap();
    let checker = Arc::new(ProfileFileChecker::new(&loaded, at(OBSERVED)));
    let mut builder = RegistryBuilder::new(loaded, checker);
    let mut registration = memory("solo", Some(running(1, 0, 0)));
    let reads = Arc::clone(reads);
    registration.totals = Totals::Snapshot(Box::new(move || {
        reads.fetch_add(1, Ordering::Relaxed);
        crate::WorkerTotals::default()
    }));
    builder.register(registration).unwrap();
    builder.seal().unwrap()
}

#[test]
fn each_exposition_observes_each_worker_once() {
    let reads = Arc::new(AtomicUsize::new(0));
    let registry = observed_registry(&reads);
    let observed = sample_at(OBSERVED);
    let families = registry.metrics(observed);
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    let mut text = String::new();
    registry.write_prometheus(&mut text, observed).unwrap();
    assert_eq!(reads.load(Ordering::Relaxed), 2);
    assert_eq!(family(&families, "attempts_total").samples.len(), 6);
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("iris_stack_worker_attempts_total{"))
            .count(),
        6
    );
}

struct FailOnceAfter(usize);

impl fmt::Write for FailOnceAfter {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if let Some(remaining) = self.0.checked_sub(text.len()) {
            self.0 = remaining;
            Ok(())
        } else {
            self.0 = usize::MAX;
            Err(fmt::Error)
        }
    }
}

#[test]
fn failed_profile_output_stops_before_observing_workers() {
    let reads = Arc::new(AtomicUsize::new(0));
    let registry = observed_registry(&reads);
    let result = registry.write_prometheus(&mut FailOnceAfter(0), sample_at(OBSERVED));
    assert!(result.is_err());
    assert_eq!(reads.load(Ordering::Relaxed), 0);
}

#[test]
fn streaming_propagates_a_single_error_in_worker_samples() {
    let registry = fixture_registry();
    let observed = sample_at(OBSERVED);
    let mut text = String::new();
    registry.write_prometheus(&mut text, observed).unwrap();
    for suffix in ["enabled", "running_workers", "attempts_total"] {
        let start = text.find(&format!("iris_stack_worker_{suffix}{{")).unwrap();
        let mut writer = FailOnceAfter(start);
        assert!(
            registry.write_prometheus(&mut writer, observed).is_err(),
            "{suffix}"
        );
    }
}

#[test]
fn process_labels_are_escaped_identically_for_each_worker_and_counter() {
    let dir = TempDir::new().unwrap();
    let names = ["first", "second"];
    let service = "a\"b\\c\n다";
    let json = crate::tests::profile_text(&names.map(|name| (name, worker(true, "{}"))))
        .replace("\"svc\"", &serde_json::to_string(service).unwrap());
    let loaded = load_profile_file(
        write_file(&dir, "profile.json", json),
        Identity {
            service,
            role: "worker",
            worker_ids: &names,
        },
    )
    .unwrap();
    let checker = Arc::new(ProfileFileChecker::new(&loaded, at(OBSERVED)));
    let mut builder = RegistryBuilder::new(loaded, checker);
    for name in names {
        builder
            .register(memory(name, Some(running(1, 0, 0))))
            .unwrap();
    }
    let registry = builder.seal().unwrap();
    let observed = sample_at(OBSERVED);
    let mut expected = Vec::new();
    write_prometheus(&mut expected, &registry.metrics(observed)).unwrap();
    let mut streamed = String::new();
    registry.write_prometheus(&mut streamed, observed).unwrap();
    assert_eq!(streamed.as_bytes(), expected);
    for name in names {
        assert!(streamed.contains(&format!(r#"stack_service="a\"b\\c\n다",worker="{name}""#)));
    }
}

#[test]
fn streaming_write_prometheus_handles_pre_epoch_and_none_max_age() {
    let dir = TempDir::new().unwrap();
    let json = r#"{"contract_version":1,"service":"svc-a","role":"r-1","profile_id":"p.1","workers":{"solo":{"executor":{"enabled":true,"configured_workers":1,"attempt_timeout":{"mode":"fixed","milliseconds":500}},"queue":{"capacity":{"mode":"unbounded","items":null},"max_age":{"mode":"none","milliseconds":null}},"settings":{}}}}"#;
    let path = write_file(&dir, "p.json", json);
    let loaded = load_profile_file(
        path,
        Identity {
            service: "svc-a",
            role: "r-1",
            worker_ids: &["solo"],
        },
    )
    .unwrap();
    let checker = Arc::new(ProfileFileChecker::new(&loaded, at(-1_500)));
    let mut builder = RegistryBuilder::new(loaded, checker);
    builder
        .register(memory("solo", Some(running(1, 0, 0))))
        .unwrap();
    let registry = builder.seal().unwrap();
    let observed = sample_at(OBSERVED);
    let mut expected = Vec::new();
    write_prometheus(&mut expected, &registry.metrics(observed)).unwrap();
    let mut streamed = String::new();
    registry.write_prometheus(&mut streamed, observed).unwrap();
    assert_eq!(streamed, String::from_utf8(expected).unwrap());
    assert!(!streamed.contains("iris_stack_worker_max_queue_age_seconds{"));
    assert!(streamed.contains("iris_stack_worker_profile_file_last_check_timestamp_seconds{runtime=\"rust\",stack_role=\"r-1\",stack_service=\"svc-a\"} -1.5\n"));
}
