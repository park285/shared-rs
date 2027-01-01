mod catalog;
mod simple;

mod error;
#[cfg(feature = "minijinja")]
mod jinja;
mod key;
mod model;

#[cfg(feature = "minijinja")]
pub use minijinja;

#[cfg(test)]
mod tests;

pub use catalog::{Catalog, Contract, View};
pub use error::{Error, Problem};
pub use key::{Key, Scope};
pub use model::{Bundle, Engine, Entry, Message, RenderRequest, Spec};
pub use simple::{LegacyParam, fill_legacy};
