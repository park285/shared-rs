#[cfg(all(test, shuttle))]
use shuttle as runtime;
#[cfg(not(all(test, shuttle)))]
use std as runtime;

pub use runtime::sync::{Mutex, MutexGuard, PoisonError};
#[cfg(feature = "file")]
pub use runtime::sync::{atomic, mpsc};
#[cfg(feature = "file")]
pub use runtime::thread;
