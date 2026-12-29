use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Default)]
pub(super) struct Peers(Mutex<HashMap<IpAddr, usize>>);

pub(super) struct Admitted {
    peers: Arc<Peers>,
    peer: IpAddr,
}

const fn limit_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6)
            if !v6.is_unique_local() && !v6.is_unicast_link_local() && !v6.is_loopback() =>
        {
            let [a, b, c, d, ..] = v6.segments();
            IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
        exact => exact,
    }
}

impl Peers {
    pub(super) fn admit(self: &Arc<Self>, ip: IpAddr, limit: NonZeroUsize) -> Option<Admitted> {
        let peer = limit_key(ip);
        let mut counts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let connections = counts.entry(peer).or_default();
        if *connections >= limit.get() {
            return None;
        }
        *connections += 1;
        drop(counts);
        Some(Admitted {
            peers: Arc::clone(self),
            peer,
        })
    }
}

impl Drop for Admitted {
    fn drop(&mut self) {
        let mut counts = self.peers.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(connections) = counts.get_mut(&self.peer) {
            *connections -= 1;
            if *connections == 0 {
                counts.remove(&self.peer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use super::Peers;

    fn ip(text: &str) -> IpAddr {
        text.parse().expect("address")
    }

    #[test]
    fn one_ipv6_network_shares_a_limit_while_private_addresses_count_alone() {
        let limit = NonZeroUsize::MIN;
        for (first, second, shared) in [
            ("192.0.2.1", "::ffff:192.0.2.1", true),
            ("192.0.2.1", "192.0.2.2", false),
            ("2001:db8:0:1::1", "2001:db8:0:1:ffff::2", true),
            ("2001:db8:0:1::1", "2001:db8:0:2::1", false),
            ("fd00::1", "fd00::2", false),
            ("fe80::1", "fe80::2", false),
        ] {
            let peers = Arc::new(Peers::default());
            let held = peers.admit(ip(first), limit);
            assert!(held.is_some(), "{first}");
            assert_eq!(
                peers.admit(ip(second), limit).is_none(),
                shared,
                "{first} {second}"
            );
            drop(held);
            assert!(peers.admit(ip(second), limit).is_some(), "{first} {second}");
        }
    }
}
