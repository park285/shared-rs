use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub(super) const PEER_SHARE: usize = 4;
const MAX_PENDING_HEADS_PER_PEER: usize = 32;

struct Peer {
    connections: usize,
    heads: Arc<Semaphore>,
}

pub(super) struct Peers {
    active: Mutex<HashMap<IpAddr, Peer>>,
    max_connections: NonZeroUsize,
    max_pending_heads: usize,
    heads: Arc<Semaphore>,
}

pub(super) struct Admitted {
    peers: Arc<Peers>,
    peer: IpAddr,
    heads: HeadLimits,
}

#[derive(Clone)]
pub(super) struct HeadLimits {
    peer: Arc<Semaphore>,
    server: Arc<Semaphore>,
}

pub(super) struct HeadPermit {
    _peer: OwnedSemaphorePermit,
    _server: OwnedSemaphorePermit,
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
    pub(super) fn new(
        max_connections: NonZeroUsize,
        max_pending_heads: Option<NonZeroUsize>,
    ) -> Self {
        let (server, peer) =
            max_pending_heads.map_or((Semaphore::MAX_PERMITS, Semaphore::MAX_PERMITS), |limit| {
                let server = limit.get().min(Semaphore::MAX_PERMITS);
                let peer = (server / PEER_SHARE).clamp(1, MAX_PENDING_HEADS_PER_PEER);
                (server, peer)
            });
        Self {
            active: Mutex::default(),
            max_connections,
            max_pending_heads: peer,
            heads: Arc::new(Semaphore::new(server)),
        }
    }

    pub(super) fn admit(self: &Arc<Self>, ip: IpAddr) -> Option<Admitted> {
        let key = limit_key(ip);
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        let peer = active.entry(key).or_insert_with(|| Peer {
            connections: 0,
            heads: Arc::new(Semaphore::new(self.max_pending_heads)),
        });
        if peer.connections >= self.max_connections.get() {
            return None;
        }
        peer.connections += 1;
        let heads = HeadLimits {
            peer: Arc::clone(&peer.heads),
            server: Arc::clone(&self.heads),
        };
        drop(active);
        Some(Admitted {
            peers: Arc::clone(self),
            peer: key,
            heads,
        })
    }
}

impl Admitted {
    pub(super) fn head_limits(&self) -> HeadLimits {
        self.heads.clone()
    }
}

impl HeadLimits {
    pub(super) fn acquire(self) -> Option<HeadPermit> {
        Some(HeadPermit {
            _peer: self.peer.try_acquire_owned().ok()?,
            _server: self.server.try_acquire_owned().ok()?,
        })
    }
}

impl Drop for Admitted {
    fn drop(&mut self) {
        let mut active = self
            .peers
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(peer) = active.get_mut(&self.peer) {
            peer.connections -= 1;
            if peer.connections == 0 {
                active.remove(&self.peer);
            }
        }
    }
}

#[cfg(test)]
mod tests;
