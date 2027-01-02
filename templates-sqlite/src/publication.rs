use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Operation {
    pub id: String,
    pub expected_generation: i64,
    pub actor: String,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Publish,
    Rollback,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Publication {
    pub generation: i64,
    pub bundle_id: String,
    pub action: Action,
    pub operation_id: String,
    pub actor: String,
    pub reason: String,
    pub published_at_ms: i64,
}
