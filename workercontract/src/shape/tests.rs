use super::{WorkerShape, shape_problems};
use crate::profile::{CapacityMode, DurationMode};
use crate::tests::{load_workers, worker};

#[test]
fn reports_missing_workers_shapes_and_mode_mismatches() {
    let loaded = load_workers(&[
        ("alpha", worker(true, "{}")),
        ("beta", worker(true, "{}")),
        ("gamma", worker(true, "{}")),
    ])
    .unwrap();
    let fixed = WorkerShape {
        attempt_timeout: DurationMode::Fixed,
        capacity: CapacityMode::Bounded,
        max_age: DurationMode::Fixed,
    };
    let mismatched = WorkerShape {
        attempt_timeout: DurationMode::PerJob,
        capacity: CapacityMode::Unbounded,
        max_age: DurationMode::None,
    };
    let workers = &loaded.profile().workers;
    assert_eq!(
        shape_problems(
            workers,
            &[("alpha", fixed), ("beta", fixed), ("gamma", fixed)]
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        shape_problems(
            workers,
            &[("beta", mismatched), ("alpha", fixed), ("delta", fixed)]
        ),
        [
            "beta attempt_timeout mode mismatch",
            "beta capacity mode mismatch",
            "beta max_age mode mismatch",
            "delta worker is missing",
            "gamma shape is missing",
        ]
    );
}
