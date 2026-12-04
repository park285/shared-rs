#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use crate::profile::{CapacityMode, DurationMode, WorkerProfile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerShape {
    pub attempt_timeout: DurationMode,
    pub capacity: CapacityMode,
    pub max_age: DurationMode,
}

pub fn shape_problems(
    workers: &BTreeMap<String, WorkerProfile>,
    shapes: &[(&str, WorkerShape)],
) -> Vec<String> {
    let mut problems = Vec::new();
    for &(id, shape) in shapes {
        match workers.get(id) {
            Some(worker) => mode_problems(id, worker, shape, &mut problems),
            None => problems.push(format!("{id} worker is missing")),
        }
    }
    problems.extend(
        workers
            .keys()
            .filter(|id| !shapes.iter().any(|(shape_id, _)| *shape_id == id.as_str()))
            .map(|id| format!("{id} shape is missing")),
    );
    problems.sort();
    problems
}

fn mode_problems(id: &str, worker: &WorkerProfile, shape: WorkerShape, problems: &mut Vec<String>) {
    if worker.executor.attempt_timeout.mode() != shape.attempt_timeout {
        problems.push(format!("{id} attempt_timeout mode mismatch"));
    }
    if worker.queue.capacity.mode() != shape.capacity {
        problems.push(format!("{id} capacity mode mismatch"));
    }
    if worker.queue.max_age.mode() != shape.max_age {
        problems.push(format!("{id} max_age mode mismatch"));
    }
}
