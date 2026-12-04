use serde_json::json;

use super::{AdmissionResult, AttemptOutcome, Counters, DiscardReason};

#[test]
fn each_vocabulary_value_has_its_own_counter() {
    let counters = Counters::default();
    for (index, result) in [
        AdmissionResult::Accepted,
        AdmissionResult::Duplicate,
        AdmissionResult::Rejected,
        AdmissionResult::Failed,
        AdmissionResult::OutcomeUnknown,
    ]
    .into_iter()
    .enumerate()
    {
        (0..=index).for_each(|_| counters.record_admission(result));
    }
    for outcome in [
        AttemptOutcome::Success,
        AttemptOutcome::Failed,
        AttemptOutcome::Timeout,
        AttemptOutcome::Canceled,
        AttemptOutcome::Panic,
        AttemptOutcome::OutcomeUnknown,
    ] {
        counters.record_attempt(outcome);
    }
    counters.record_discard(DiscardReason::Shutdown);
    assert_eq!(
        serde_json::to_value(counters.snapshot()).unwrap(),
        json!({
            "admissions": {"accepted": 1, "duplicate": 2, "rejected": 3, "failed": 4, "outcomeUnknown": 5},
            "attempts": {"success": 1, "failed": 1, "timeout": 1, "canceled": 1, "panic": 1, "outcomeUnknown": 1},
            "discarded": {"stale": 0, "shutdown": 1},
        })
    );
}
