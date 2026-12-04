#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionResult {
    Accepted,
    Duplicate,
    Rejected,
    Failed,
    OutcomeUnknown,
}

impl AdmissionResult {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Duplicate => "duplicate",
            Self::Rejected => "rejected",
            Self::Failed => "failed",
            Self::OutcomeUnknown => "outcome_unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptOutcome {
    Success,
    Failed,
    Timeout,
    Canceled,
    Panic,
    OutcomeUnknown,
}

impl AttemptOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
            Self::Canceled => "canceled",
            Self::Panic => "panic",
            Self::OutcomeUnknown => "outcome_unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscardReason {
    Stale,
    Shutdown,
}

impl DiscardReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stale => "stale",
            Self::Shutdown => "shutdown",
        }
    }
}

#[derive(Debug, Default)]
pub struct Counters {
    admissions: [AtomicU64; 5],
    attempts: [AtomicU64; 6],
    discarded: [AtomicU64; 2],
}

impl Counters {
    pub fn record_admission(&self, result: AdmissionResult) {
        self.admissions[result as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_attempt(&self, outcome: AttemptOutcome) {
        self.attempts[outcome as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_discard(&self, reason: DiscardReason) {
        self.discarded[reason as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> WorkerTotals {
        let [accepted, duplicate, rejected, failed, outcome_unknown] = load(&self.admissions);
        let [
            success,
            attempt_failed,
            timeout,
            canceled,
            panic,
            attempt_unknown,
        ] = load(&self.attempts);
        let [stale, shutdown] = load(&self.discarded);
        WorkerTotals {
            admissions: AdmissionTotals {
                accepted,
                duplicate,
                rejected,
                failed,
                outcome_unknown,
            },
            attempts: AttemptTotals {
                success,
                failed: attempt_failed,
                timeout,
                canceled,
                panic,
                outcome_unknown: attempt_unknown,
            },
            discarded: DiscardTotals { stale, shutdown },
        }
    }
}

fn load<const N: usize>(counters: &[AtomicU64; N]) -> [u64; N] {
    counters
        .each_ref()
        .map(|counter| counter.load(Ordering::Relaxed))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdmissionTotals {
    pub accepted: u64,
    pub duplicate: u64,
    pub rejected: u64,
    pub failed: u64,
    pub outcome_unknown: u64,
}

impl AdmissionTotals {
    pub const fn entries(&self) -> [(AdmissionResult, u64); 5] {
        [
            (AdmissionResult::Accepted, self.accepted),
            (AdmissionResult::Duplicate, self.duplicate),
            (AdmissionResult::Rejected, self.rejected),
            (AdmissionResult::Failed, self.failed),
            (AdmissionResult::OutcomeUnknown, self.outcome_unknown),
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptTotals {
    pub success: u64,
    pub failed: u64,
    pub timeout: u64,
    pub canceled: u64,
    pub panic: u64,
    pub outcome_unknown: u64,
}

impl AttemptTotals {
    pub const fn entries(&self) -> [(AttemptOutcome, u64); 6] {
        [
            (AttemptOutcome::Success, self.success),
            (AttemptOutcome::Failed, self.failed),
            (AttemptOutcome::Timeout, self.timeout),
            (AttemptOutcome::Canceled, self.canceled),
            (AttemptOutcome::Panic, self.panic),
            (AttemptOutcome::OutcomeUnknown, self.outcome_unknown),
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardTotals {
    pub stale: u64,
    pub shutdown: u64,
}

impl DiscardTotals {
    pub const fn entries(&self) -> [(DiscardReason, u64); 2] {
        [
            (DiscardReason::Stale, self.stale),
            (DiscardReason::Shutdown, self.shutdown),
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerTotals {
    pub admissions: AdmissionTotals,
    pub attempts: AttemptTotals,
    pub discarded: DiscardTotals,
}
