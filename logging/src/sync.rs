#[cfg(not(all(test, shuttle)))]
pub use std::sync::{Mutex, MutexGuard, PoisonError, atomic, mpsc};
#[cfg(not(all(test, shuttle)))]
pub use std::thread;

#[cfg(all(test, shuttle))]
pub use shuttle::sync::{Mutex, MutexGuard, PoisonError, atomic, mpsc};
#[cfg(all(test, shuttle))]
pub use shuttle::thread;
