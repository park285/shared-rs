#[cfg(feature = "tokio")]
mod async_flight;
mod outcome;
mod sync_flight;
#[cfg(test)]
mod tests;

#[cfg(feature = "tokio")]
pub use async_flight::{CancelPolicy, FlightContext, FlightOptions, SingleFlight, WaitLimit};
pub use outcome::{FlightError, FlightOutcome};
pub use sync_flight::SyncFlight;
