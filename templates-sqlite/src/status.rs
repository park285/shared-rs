use serde::Serialize;

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Status {
    pub stored_generation: i64,
    pub applied_generation: i64,
    pub reconcile_failures: u64,
    pub exported_generation: Option<i64>,
    pub export_failures: u64,
}
