#[cfg(feature = "file")]
mod archive;
#[cfg(feature = "file")]
mod backup;
#[cfg(feature = "file")]
mod builder;
mod console;
#[cfg(feature = "file")]
mod file;
mod filter;
mod json;
mod layer;
#[cfg(feature = "file")]
mod maintenance;
#[cfg(feature = "file")]
mod perm;
mod record;
mod redact;
mod span;
mod state;
#[cfg(feature = "file")]
mod stdout;
mod sync;
#[cfg(test)]
#[cfg(feature = "file")]
mod tests;
#[cfg(feature = "file")]
mod zone;

use sync::{Mutex, MutexGuard, PoisonError};

use tracing_subscriber::Registry;
use tracing_subscriber::layer::Layered;

#[cfg(feature = "file")]
use builder::{ARCHIVE_DIR, COMPRESS_SUFFIX, Counters, dir_of, summary_line};
use state::Stamp;

#[cfg(feature = "file")]
pub use builder::{Builder, Config, Error, Guard, LogLevel, Stats, install, stats};
pub use console::Console;
pub use filter::{FilterError, rust_log_filter};
pub use json::civil_date;
pub use layer::JsonLayer;
#[cfg(feature = "file")]
pub use perm::PermError;
pub use redact::redact_diagnostic;
pub use state::{Clock, SystemClock};
#[cfg(feature = "file")]
pub use zone::ZoneError;

pub type Subscriber = Layered<JsonLayer, Registry>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub privacy_keys: &'static [&'static str],
    pub dotted_groups: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
