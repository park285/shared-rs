use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Key {
    pub name: String,
    pub locale: String,
    pub variant: String,
}

impl Key {
    pub fn new(name: &str, locale: &str, variant: &str) -> Self {
        Self {
            name: name.into(),
            locale: locale.into(),
            variant: variant.into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Base,
    Global,
    Room(String),
    Channel(String),
}
