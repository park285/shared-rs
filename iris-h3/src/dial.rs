#[cfg(test)]
mod tests;

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::time::{Instant, Sleep};

use crate::connection::{
    ClientConfig, Connection, client_endpoint, establish, handshake_deadline, start, within,
};
use crate::error::{Error, Kind};

const MAX_CANDIDATES: usize = 4;
const ATTEMPT_DELAY: Duration = Duration::from_millis(250);

pub fn candidates(addresses: &[SocketAddr], prefer_ipv6: bool) -> Vec<SocketAddr> {
    ordered_candidates(addresses.iter().copied(), prefer_ipv6)
}

fn ordered_candidates(
    addresses: impl IntoIterator<Item = SocketAddr>,
    prefer_ipv6: bool,
) -> Vec<SocketAddr> {
    let mut preferred = Vec::with_capacity(MAX_CANDIDATES);
    let mut other = Vec::with_capacity(MAX_CANDIDATES);
    for address in addresses {
        let family = if address.is_ipv6() == prefer_ipv6 {
            &mut preferred
        } else {
            &mut other
        };
        if family.len() < MAX_CANDIDATES && !family.contains(&address) {
            family.push(address);
        }
    }
    (0..preferred.len().max(other.len()))
        .flat_map(|index| [preferred.get(index), other.get(index)])
        .flatten()
        .take(MAX_CANDIDATES)
        .copied()
        .collect()
}

pub async fn resolve(host: &str, port: u16, prefer_ipv6: bool) -> Result<Vec<SocketAddr>, Error> {
    let addresses = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| Error::caused(Kind::Resolve, "lookup IP address", error))?;
    let ordered = ordered_candidates(addresses, prefer_ipv6);
    if ordered.is_empty() {
        return Err(Error::new(
            Kind::Resolve,
            format!("no addresses for {host}"),
        ));
    }
    Ok(ordered)
}

pub enum Failure {
    Address(Error),
    Final(Error),
}

impl Failure {
    pub fn handshake(error: Error) -> Self {
        if error.kind() == Kind::TimedOut || refused(&error) {
            Self::Address(error)
        } else {
            Self::Final(error)
        }
    }
}

fn refused(error: &Error) -> bool {
    std::error::Error::source(error)
        .and_then(|source| source.downcast_ref::<quinn::ConnectionError>())
        .is_some_and(|error| {
            matches!(
                error,
                quinn::ConnectionError::ConnectionClosed(close)
                    if close.error_code == quinn::TransportErrorCode::CONNECTION_REFUSED
            )
        })
}

pub async fn connect(
    config: &ClientConfig,
    addresses: &[SocketAddr],
    server_name: &str,
    handshake_timeout: Option<Duration>,
) -> Result<Connection, Error> {
    let deadline = handshake_deadline(handshake_timeout);
    let attempt = |address| async move {
        let endpoint = client_endpoint(config, address).map_err(Failure::Address)?;
        let connecting = start(&endpoint, config, address, server_name)
            .map_err(|error| Failure::Address(Error::wrapped(Kind::Failed, error)))?;
        establish(endpoint, connecting)
            .await
            .map_err(Failure::handshake)
    };
    let dialing: Pin<Box<dyn Future<Output = Result<Connection, Error>> + Send + '_>> =
        Box::pin(within(deadline, race(addresses, attempt)));
    dialing.await
}

pub async fn race<T, A, F>(addresses: &[SocketAddr], attempt: F) -> Result<T, Error>
where
    F: Fn(SocketAddr) -> A,
    A: Future<Output = Result<T, Failure>>,
{
    let addresses = &addresses[..addresses.len().min(MAX_CANDIDATES)];
    let mut race = Race {
        addresses,
        attempt,
        running: Vec::with_capacity(addresses.len()),
        earliest: None,
        delay: Box::pin(tokio::time::sleep(ATTEMPT_DELAY)),
    };
    if !race.start_next() {
        return Err(Error::new(Kind::Resolve, "no addresses to dial"));
    }
    std::future::poll_fn(|context| race.poll(context)).await
}

type Running<A> = Option<Pin<Box<A>>>;

enum Round<T> {
    Settled(Result<T, Error>),
    Failed,
    Waiting,
}

struct Race<'a, A, F> {
    addresses: &'a [SocketAddr],
    attempt: F,
    running: Vec<Running<A>>,
    earliest: Option<(usize, Error)>,
    delay: Pin<Box<Sleep>>,
}

impl<T, A, F> Race<'_, A, F>
where
    F: Fn(SocketAddr) -> A,
    A: Future<Output = Result<T, Failure>>,
{
    fn start_next(&mut self) -> bool {
        let Some(&address) = self.addresses.get(self.running.len()) else {
            return false;
        };
        self.running.push(Some(Box::pin((self.attempt)(address))));
        self.delay.as_mut().reset(Instant::now() + ATTEMPT_DELAY);
        true
    }

    fn poll(&mut self, context: &mut Context<'_>) -> Poll<Result<T, Error>> {
        loop {
            let failed = match self.poll_running(context) {
                Round::Settled(outcome) => return Poll::Ready(outcome),
                Round::Failed => true,
                Round::Waiting => false,
            };
            let waiting = self.running.len() < self.addresses.len();
            if waiting && (failed || self.delay.as_mut().poll(context).is_ready()) {
                self.start_next();
                continue;
            }
            if !waiting
                && self.running.iter().all(Option::is_none)
                && let Some((_, error)) = self.earliest.take()
            {
                return Poll::Ready(Err(error));
            }
            return Poll::Pending;
        }
    }

    fn poll_running(&mut self, context: &mut Context<'_>) -> Round<T> {
        let mut round = Round::Waiting;
        for index in 0..self.running.len() {
            let Some(attempt) = self.running[index].as_mut() else {
                continue;
            };
            let Poll::Ready(outcome) = attempt.as_mut().poll(context) else {
                continue;
            };
            self.running[index] = None;
            match outcome {
                Ok(value) => return Round::Settled(Ok(value)),
                Err(Failure::Final(error)) => {
                    logged(self.addresses[index], &error);
                    return Round::Settled(Err(error));
                }
                Err(Failure::Address(error)) => {
                    logged(self.addresses[index], &error);
                    self.record(index, error);
                    round = Round::Failed;
                }
            }
        }
        round
    }

    fn record(&mut self, index: usize, error: Error) {
        if self
            .earliest
            .as_ref()
            .is_none_or(|(earliest, _)| index < *earliest)
        {
            self.earliest = Some((index, error));
        }
    }
}

fn logged(address: SocketAddr, error: &Error) {
    tracing::debug!(%address, %error, "h3 dial candidate failed");
}
