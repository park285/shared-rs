use std::collections::HashMap;
use std::fmt;
#[cfg(feature = "tokio")]
use std::future::Future;
use std::hash::Hash;

use crate::sieve::{Limits, SieveCache};
use crate::sync::{Mutex, lock, try_lock};

#[cfg(test)]
mod tests;

pub const COMMIT_STRIPES: usize = 64;
pub const DEFAULT_WRITTEN_CAPACITY: usize = 4096;

#[derive(Clone, Copy)]
struct Written {
    generation: u64,
    content_version: i64,
}

struct State<S> {
    seq: u64,
    global: u64,
    scopes: HashMap<S, u64>,
    written: SieveCache<String, Written>,
}

impl<S: Eq + Hash> State<S> {
    fn current(&self, scope: &S) -> u64 {
        self.global
            .max(self.scopes.get(scope).copied().unwrap_or(0))
    }

    fn can_commit(&mut self, commit: &Commit<'_, S>) -> bool {
        let superseded = self.written.get(commit.shared_key).is_some_and(|prev| {
            (commit.generation, commit.content_version) < (prev.generation, prev.content_version)
        });
        commit.generation >= self.current(commit.scope) && !superseded
    }

    fn record_written(&mut self, commit: &Commit<'_, S>) {
        let incoming = Written {
            generation: commit.generation,
            content_version: commit.content_version,
        };
        if let Some(existing) = self.written.get_mut(commit.shared_key) {
            if (incoming.generation, incoming.content_version)
                >= (existing.generation, existing.content_version)
            {
                *existing = incoming;
            }
            return;
        }
        let _ = self.written.insert(commit.shared_key.to_owned(), incoming);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Commit<'a, S> {
    pub scope: &'a S,
    pub shared_key: &'a str,
    pub generation: u64,
    pub content_version: i64,
}

pub struct Generations<S> {
    state: Mutex<State<S>>,
    #[cfg(feature = "tokio")]
    stripes: [tokio::sync::Mutex<()>; COMMIT_STRIPES],
}

impl<S> fmt::Debug for Generations<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Generations");
        match try_lock(&self.state) {
            Some(state) => {
                debug
                    .field("seq", &state.seq)
                    .field("global", &state.global)
                    .field("scopes", &state.scopes.len())
                    .field("written", &state.written.len());
            }
            None => {
                debug.field("state", &"<locked>");
            }
        }
        debug.finish_non_exhaustive()
    }
}

impl<S: Eq + Hash> Default for Generations<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: Eq + Hash> Generations<S> {
    pub fn new() -> Self {
        Self::with_written_capacity(DEFAULT_WRITTEN_CAPACITY)
    }

    pub fn with_written_capacity(max_written: usize) -> Self {
        Self {
            state: Mutex::new(State {
                seq: 0,
                global: 0,
                scopes: HashMap::new(),
                written: SieveCache::new(Limits::entries(max_written.max(1))),
            }),
            #[cfg(feature = "tokio")]
            stripes: std::array::from_fn(|_| tokio::sync::Mutex::new(())),
        }
    }

    pub fn current(&self, scope: &S) -> u64 {
        lock(&self.state).current(scope)
    }

    pub fn advance_scope(&self, scope: S) -> u64 {
        let mut state = lock(&self.state);
        state.seq += 1;
        let next = state.seq;
        state.scopes.insert(scope, next);
        next
    }

    pub fn advance_all(&self) -> u64 {
        let mut state = lock(&self.state);
        state.seq += 1;
        state.global = state.seq;
        state.scopes.clear();
        state.seq
    }

    pub fn is_stale(&self, scope: &S, generation: u64) -> bool {
        generation < lock(&self.state).current(scope)
    }

    pub fn try_reserve(&self, commit: &Commit<'_, S>) -> bool {
        let mut state = lock(&self.state);
        if !state.can_commit(commit) {
            return false;
        }
        state.record_written(commit);
        true
    }

    pub fn written_len(&self) -> usize {
        lock(&self.state).written.len()
    }
}

#[cfg(feature = "tokio")]
impl<S: Eq + Hash + Send + Sync> Generations<S> {
    pub async fn commit<F>(&self, commit: Commit<'_, S>, write: impl FnOnce() -> F + Send) -> bool
    where
        F: Future<Output = ()> + Send,
    {
        let _stripe = self.stripes[stripe(commit.shared_key)].lock().await;
        if !lock(&self.state).can_commit(&commit) {
            return false;
        }
        write().await;
        lock(&self.state).record_written(&commit);
        true
    }
}

pub fn stripe(key: &str) -> usize {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let hash = key.bytes().fold(OFFSET, |acc, byte| {
        (acc ^ u64::from(byte)).wrapping_mul(PRIME)
    });
    usize::try_from(hash % COMMIT_STRIPES as u64).unwrap_or(0)
}
