use std::net::IpAddr;
use std::num::NonZeroUsize;
use std::sync::Arc;

use super::Peers;

fn ip(text: &str) -> IpAddr {
    text.parse().expect("address")
}

fn count(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).expect("limit")
}

#[test]
fn one_ipv6_network_shares_a_limit_while_private_addresses_count_alone() {
    for (first, second, shared) in [
        ("192.0.2.1", "::ffff:192.0.2.1", true),
        ("192.0.2.1", "192.0.2.2", false),
        ("2001:db8:0:1::1", "2001:db8:0:1:ffff::2", true),
        ("2001:db8:0:1::1", "2001:db8:0:2::1", false),
        ("fd00::1", "fd00::2", false),
        ("fe80::1", "fe80::2", false),
    ] {
        let peers = Arc::new(Peers::new(NonZeroUsize::MIN, None));
        let held = peers.admit(ip(first));
        assert!(held.is_some(), "{first}");
        assert_eq!(
            peers.admit(ip(second)).is_none(),
            shared,
            "{first} {second}"
        );
        drop(held);
        assert!(peers.admit(ip(second)).is_some(), "{first} {second}");
    }
}

#[test]
fn connections_from_one_peer_share_a_bounded_part_of_the_pending_heads() {
    for (total, share) in [(1, 1), (3, 1), (16, 4), (128, 32), (1024, 32)] {
        let peers = Arc::new(Peers::new(count(2), Some(count(total))));
        let first = peers.admit(ip("192.0.2.1")).expect("first connection");
        let second = peers.admit(ip("192.0.2.1")).expect("second connection");
        let held: Vec<_> = (0..share)
            .map(|_| {
                first
                    .head_limits()
                    .acquire()
                    .expect("within the peer share")
            })
            .collect();
        assert!(second.head_limits().acquire().is_none(), "{total}");
        let other = peers.admit(ip("192.0.2.2")).expect("other peer");
        assert_eq!(
            other.head_limits().acquire().is_some(),
            total > share,
            "{total}"
        );
        drop(held);
        assert!(second.head_limits().acquire().is_some(), "{total}");
    }
}

#[test]
fn peers_together_cannot_exceed_the_pending_heads_of_the_server() {
    let peers = Arc::new(Peers::new(count(1), Some(count(4))));
    let admitted: Vec<_> = (1..=5)
        .map(|host| peers.admit(ip(&format!("192.0.2.{host}"))).expect("peer"))
        .collect();
    let held: Vec<_> = admitted[..4]
        .iter()
        .map(|peer| {
            peer.head_limits()
                .acquire()
                .expect("within the server limit")
        })
        .collect();
    assert!(admitted[4].head_limits().acquire().is_none());
    drop(held);
    assert!(admitted[4].head_limits().acquire().is_some());
}
