use std::future::{Ready, ready};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::time::Instant;

use super::{Failure, candidates, connect, race};
use crate::testing::{accept, pair, server_endpoint};
use crate::{Error, Kind, QuicSettings, client_config, parse_trust_anchors};

fn address(text: &str) -> SocketAddr {
    text.parse().expect("address")
}

#[test]
fn candidates_alternate_families_starting_with_the_preferred_one() {
    let v4 = [
        address("192.0.2.1:443"),
        address("192.0.2.2:443"),
        address("192.0.2.3:443"),
    ];
    let v6 = [address("[2001:db8::1]:443"), address("[2001:db8::2]:443")];
    let mixed = [v4[0], v4[1], v4[2], v6[0], v6[1]];
    assert_eq!(candidates(&mixed, false), [v4[0], v6[0], v4[1], v6[1]]);
    assert_eq!(candidates(&mixed, true), [v6[0], v4[0], v6[1], v4[1]]);
    assert_eq!(
        candidates(&[v4[0], v6[0], v6[0], v4[0]], false),
        [v4[0], v6[0]]
    );
    assert_eq!(candidates(&v4, true), v4);
    assert_eq!(candidates(&[], false), Vec::<SocketAddr>::new());
}

#[test]
fn candidates_keep_the_other_family_within_the_limit() {
    let mut addresses: Vec<SocketAddr> = (1..=6)
        .map(|host| SocketAddr::from(([192, 0, 2, host], 443)))
        .collect();
    let v6 = address("[2001:db8::1]:443");
    addresses.push(v6);
    assert_eq!(
        candidates(&addresses, false),
        [addresses[0], v6, addresses[1], addresses[2]]
    );
}

#[tokio::test(start_paused = true)]
async fn a_silent_candidate_starts_the_next_after_the_attempt_delay() {
    let [first, second] = [address("192.0.2.1:443"), address("192.0.2.2:443")];
    let started = Instant::now();
    let won = race(&[first, second], |candidate| async move {
        if candidate == first {
            std::future::pending::<()>().await;
        }
        Ok(candidate)
    })
    .await
    .expect("second candidate");
    assert_eq!(
        (won, started.elapsed()),
        (second, Duration::from_millis(250))
    );
}

#[tokio::test(start_paused = true)]
async fn a_failed_candidate_starts_the_next_at_once() {
    let [first, second] = [address("192.0.2.1:443"), address("192.0.2.2:443")];
    let started = Instant::now();
    let won = race(&[first, second], |candidate| async move {
        if candidate == first {
            return Err(Failure::Address(Error::new(Kind::Failed, "first refused")));
        }
        Ok(candidate)
    })
    .await
    .expect("second candidate");
    assert_eq!((won, started.elapsed()), (second, Duration::ZERO));
}

#[tokio::test(start_paused = true)]
async fn when_every_candidate_fails_the_most_preferred_error_wins() {
    let [first, second] = [address("192.0.2.1:443"), address("192.0.2.2:443")];
    let started = Instant::now();
    let error = race(&[first, second], |candidate| async move {
        if candidate == first {
            tokio::time::sleep(Duration::from_secs(1)).await;
            return Err::<SocketAddr, _>(Failure::Address(Error::new(
                Kind::TimedOut,
                "first timed out",
            )));
        }
        Err(Failure::Address(Error::new(Kind::Denied, "second denied")))
    })
    .await
    .expect_err("every candidate fails");
    assert_eq!(
        (error.kind(), started.elapsed()),
        (Kind::TimedOut, Duration::from_secs(1))
    );
}

fn refused_by(first: SocketAddr, candidate: SocketAddr) -> Ready<Result<SocketAddr, Failure>> {
    ready(if candidate == first {
        Err(Failure::Final(Error::new(
            Kind::Protocol,
            "h3 ALPN was not negotiated",
        )))
    } else {
        Ok(candidate)
    })
}

#[tokio::test(start_paused = true)]
async fn a_final_failure_ends_the_race_without_trying_others() {
    let [first, second] = [address("192.0.2.1:443"), address("192.0.2.2:443")];
    let attempts = AtomicUsize::new(0);
    let error = race(&[first, second], |candidate| {
        attempts.fetch_add(1, Ordering::Relaxed);
        refused_by(first, candidate)
    })
    .await
    .expect_err("the peer answered");
    assert_eq!(
        (error.kind(), attempts.load(Ordering::Relaxed)),
        (Kind::Protocol, 1)
    );
}

#[test]
fn without_a_refusal_only_a_handshake_timeout_moves_to_the_next_candidate() {
    let moves = |kind| {
        matches!(
            Failure::handshake(Error::new(kind, "handshake")),
            Failure::Address(_)
        )
    };
    assert_eq!(
        [Kind::TimedOut, Kind::Failed, Kind::Protocol].map(moves),
        [true, false, false]
    );
}

#[tokio::test(start_paused = true)]
async fn at_most_four_candidates_are_attempted() {
    let addresses: Vec<SocketAddr> = (1..=6)
        .map(|host| SocketAddr::from(([192, 0, 2, host], 443)))
        .collect();
    let attempts = AtomicUsize::new(0);
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        race(&addresses, |_| {
            attempts.fetch_add(1, Ordering::Relaxed);
            std::future::pending::<Result<SocketAddr, Failure>>()
        }),
    )
    .await;
    assert!(outcome.is_err());
    assert_eq!(attempts.load(Ordering::Relaxed), 4);
}

#[tokio::test]
async fn no_candidates_is_a_resolve_error() {
    let error = race(&[], |candidate| async move { Ok(candidate) })
        .await
        .expect_err("nothing to dial");
    assert_eq!(error.kind(), Kind::Resolve);
}

#[tokio::test]
async fn connect_reaches_a_later_candidate_when_the_first_refuses_the_connection() {
    let pair = pair();
    let refusing = server_endpoint(&pair.certificate, &pair.key);
    let refused = refusing.local_addr().expect("refusing address");
    let live = server_endpoint(&pair.certificate, &pair.key);
    let reachable = live.local_addr().expect("live address");
    let refusal = tokio::spawn(async move {
        if let Some(incoming) = refusing.accept().await {
            incoming.refuse();
        }
        refusing.wait_idle().await;
    });
    let accepting = tokio::spawn(async move { accept(&live).await.map(|(quic, _)| quic) });
    let anchors = parse_trust_anchors(pair.authority.as_bytes()).expect("anchors");
    let config = client_config(&anchors, QuicSettings::STACK).expect("client config");
    let connection = connect(
        &config,
        &[refused, reachable],
        "localhost",
        Some(Duration::from_secs(5)),
    )
    .await;
    refusal.abort();
    assert!(connection.is_ok(), "{connection:?}");
    let accepted = tokio::time::timeout(Duration::from_secs(5), accepting)
        .await
        .expect("accept within the deadline")
        .expect("accept task");
    assert!(accepted.is_some());
}

#[tokio::test]
async fn connect_reaches_a_later_candidate_when_the_first_stays_silent() {
    let pair = pair();
    let server = server_endpoint(&pair.certificate, &pair.key);
    let live = server.local_addr().expect("server address");
    let silent = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("silent peer");
    let quiet = silent.local_addr().expect("silent address");
    let accepting = tokio::spawn(async move { accept(&server).await.map(|(quic, _)| quic) });
    let anchors = parse_trust_anchors(pair.authority.as_bytes()).expect("anchors");
    let config = client_config(&anchors, QuicSettings::STACK).expect("client config");
    let started = Instant::now();
    let connection = connect(
        &config,
        &[quiet, live],
        "localhost",
        Some(Duration::from_secs(5)),
    )
    .await;
    let accepted = accepting.await.expect("accept task");
    assert!(connection.is_ok() && accepted.is_some());
    assert!(started.elapsed() >= Duration::from_millis(250));
}
