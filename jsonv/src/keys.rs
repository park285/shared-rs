use std::borrow::Cow;
use std::collections::HashSet;

use crate::error::{Invalid, Reason};

const LINEAR_KEY_LIMIT: usize = 16;

#[derive(Clone)]
pub struct ObjectKey<'de> {
    pub start: usize,
    pub name: Cow<'de, str>,
}

pub enum ObjectKeys<'de> {
    Small(Vec<Cow<'de, str>>),
    Indexed(HashSet<Cow<'de, str>>),
}

impl<'de> ObjectKeys<'de> {
    pub(crate) const fn new() -> Self {
        Self::Small(Vec::new())
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        match self {
            Self::Small(keys) => keys.iter().any(|key| key == name),
            Self::Indexed(keys) => keys.contains(name),
        }
    }

    pub(crate) fn record(&mut self, key: ObjectKey<'de>) -> Result<(), Invalid> {
        if let Self::Small(keys) = self
            && keys.len() == LINEAR_KEY_LIMIT
        {
            let mut index = HashSet::with_capacity(keys.len() + 1);
            index.extend(std::mem::take(keys));
            *self = Self::Indexed(index);
        }
        let previous = match self {
            Self::Small(keys) if keys.contains(&key.name) => Some(key.name),
            Self::Small(keys) => {
                keys.push(key.name);
                None
            }
            Self::Indexed(index) => index.replace(key.name),
        };
        match previous {
            Some(name) => Err(Invalid::at(
                key.start,
                Reason::DuplicateKey(name.into_owned()),
            )),
            None => Ok(()),
        }
    }
}
