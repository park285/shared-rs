#[cfg(feature = "tokio")]
mod async_flight;
mod sync_flight;
#[cfg(test)]
mod tests;

use std::fmt;

#[cfg(feature = "tokio")]
pub use async_flight::{CancelPolicy, FlightContext, FlightOptions, SingleFlight, WaitLimit};
pub use sync_flight::SyncFlight;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlightOutcome<T> {
    pub value: T,
    pub coalesced: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlightError {
    TimedOut,
    Panicked,
    Abandoned,
}

impl fmt::Display for FlightError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TimedOut => formatter.write_str("flight wait timed out"),
            Self::Panicked => formatter.write_str("flight leader panicked"),
            Self::Abandoned => formatter.write_str("flight abandoned before completion"),
        }
    }
}

impl std::error::Error for FlightError {}
