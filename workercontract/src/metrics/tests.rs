use std::collections::BTreeSet;

use super::{Labels, MetricFamily, MetricSample, MetricType, MetricValue, write_prometheus};
use crate::registry::tests::{OBSERVED, fixture_registry};
use crate::tests::{VALID_HASH, at};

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
    let families = fixture_registry().metrics(at(OBSERVED));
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
    let families = fixture_registry().metrics(at(OBSERVED));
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
    let families = fixture_registry().metrics(at(OBSERVED));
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
    let families = fixture_registry().metrics(at(OBSERVED));
    assert_eq!(
        [
            workers_in(family(&families, "queue_depth")),
            workers_in(family(&families, "running_workers"))
        ],
        [
            ["command", "compaction", "draw", "summary"],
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
