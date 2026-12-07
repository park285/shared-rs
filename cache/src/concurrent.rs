use std::borrow::Borrow;
use std::fmt;
use std::hash::Hash;
use std::time::Instant;

use crate::sieve::{InsertOptions, InsertOutcome, Limits, Removed, SharedLookup, SieveCache};
use crate::sync::{RwLock, read_lock, try_read_lock, write_lock};

#[cfg(test)]
mod tests;

pub struct ConcurrentSieveCache<K, V> {
    inner: RwLock<SieveCache<K, V>>,
}

impl<K, V> fmt::Debug for ConcurrentSieveCache<K, V> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("ConcurrentSieveCache");
        match try_read_lock(&self.inner) {
            Some(inner) => debug.field("inner", &*inner),
            None => debug.field("inner", &"<locked>"),
        };
        debug.finish()
    }
}

impl<K: Clone + Eq + Hash, V> ConcurrentSieveCache<K, V> {
    pub fn new(limits: Limits) -> Self {
        Self {
            inner: RwLock::new(SieveCache::new(limits)),
        }
    }

    pub fn limits(&self) -> Limits {
        read_lock(&self.inner).limits()
    }

    pub fn len(&self) -> usize {
        read_lock(&self.inner).len()
    }

    pub fn is_empty(&self) -> bool {
        read_lock(&self.inner).is_empty()
    }

    pub fn bytes(&self) -> usize {
        read_lock(&self.inner).bytes()
    }

    pub fn is_full(&self) -> bool {
        read_lock(&self.inner).is_full()
    }

    pub fn get_with<Q, R>(&self, key: &Q, f: impl FnOnce(&V) -> R) -> Option<R>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.lookup_with(
            key,
            LookupSpec {
                now: None,
                touch: true,
            },
            f,
        )
    }

    pub fn get_with_at<Q, R>(&self, key: &Q, now: Instant, f: impl FnOnce(&V) -> R) -> Option<R>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.lookup_with(
            key,
            LookupSpec {
                now: Some(now),
                touch: true,
            },
            f,
        )
    }

    pub fn peek_with<Q, R>(&self, key: &Q, f: impl FnOnce(&V) -> R) -> Option<R>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.lookup_with(
            key,
            LookupSpec {
                now: None,
                touch: false,
            },
            f,
        )
    }

    pub fn peek_with_at<Q, R>(&self, key: &Q, now: Instant, f: impl FnOnce(&V) -> R) -> Option<R>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.lookup_with(
            key,
            LookupSpec {
                now: Some(now),
                touch: false,
            },
            f,
        )
    }

    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        read_lock(&self.inner).contains_key(key)
    }

    pub fn contains_key_at<Q>(&self, key: &Q, now: Instant) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        read_lock(&self.inner).contains_key_at(key, now)
    }

    pub fn insert(&self, key: K, value: V) -> InsertOutcome {
        write_lock(&self.inner).insert(key, value)
    }

    pub fn insert_at(&self, key: K, value: V, now: Instant) -> InsertOutcome {
        write_lock(&self.inner).insert_at(key, value, now)
    }

    pub fn insert_with(&self, key: K, value: V, options: InsertOptions) -> InsertOutcome {
        write_lock(&self.inner).insert_with(key, value, options)
    }

    pub fn remove<Q>(&self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        write_lock(&self.inner).remove(key)
    }

    pub fn retain(&self, keep: impl FnMut(&K, &V) -> bool) -> Removed {
        write_lock(&self.inner).retain(keep)
    }

    pub fn purge_expired(&self, now: Instant) -> Removed {
        write_lock(&self.inner).purge_expired(now)
    }

    pub fn clear(&self) {
        write_lock(&self.inner).clear();
    }

    pub fn with_read<R>(&self, f: impl FnOnce(&SieveCache<K, V>) -> R) -> R {
        f(&read_lock(&self.inner))
    }

    pub fn with_write<R>(&self, f: impl FnOnce(&mut SieveCache<K, V>) -> R) -> R {
        f(&mut write_lock(&self.inner))
    }

    fn lookup_with<Q, R>(&self, key: &Q, spec: LookupSpec, f: impl FnOnce(&V) -> R) -> Option<R>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        {
            let guard = read_lock(&self.inner);
            let now = spec
                .now
                .or_else(|| guard.limits().ttl.map(|_| Instant::now()));
            match guard.lookup_shared(key, now, spec.touch) {
                SharedLookup::Hit(value) => return Some(f(value)),
                SharedLookup::Miss => return None,
                SharedLookup::Expired => {}
            }
        }
        let mut guard = write_lock(&self.inner);
        let value = match (spec.now, spec.touch) {
            (Some(instant), true) => guard.get_at(key, instant),
            (Some(instant), false) => guard.peek_quiet_at(key, instant),
            (None, true) => guard.get(key),
            (None, false) => guard.peek_quiet(key),
        };
        value.map(f)
    }
}

#[derive(Clone, Copy)]
struct LookupSpec {
    now: Option<Instant>,
    touch: bool,
}

impl<K: Clone + Eq + Hash, V: Clone> ConcurrentSieveCache<K, V> {
    pub fn get_cloned<Q>(&self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.get_with(key, Clone::clone)
    }

    pub fn get_cloned_at<Q>(&self, key: &Q, now: Instant) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.get_with_at(key, now, Clone::clone)
    }

    pub fn peek_cloned<Q>(&self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.peek_with(key, Clone::clone)
    }

    pub fn peek_cloned_at<Q>(&self, key: &Q, now: Instant) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.peek_with_at(key, now, Clone::clone)
    }

    pub fn get_or_insert_with(&self, key: K, init: impl FnOnce() -> V) -> V {
        if let Some(existing) = self.get_cloned(&key) {
            return existing;
        }
        let value = init();
        let mut guard = write_lock(&self.inner);
        debug_assert!(
            guard.limits().max_bytes.is_none() && guard.limits().max_entry_bytes.is_none(),
            "use get_or_insert_weighted for byte-bounded ConcurrentSieveCache"
        );
        if let Some(existing) = guard.get(&key) {
            return existing.clone();
        }
        let _ = guard.insert(key, value.clone());
        value
    }

    pub fn get_or_try_insert_with<E>(
        &self,
        key: K,
        init: impl FnOnce() -> Result<V, E>,
    ) -> Result<V, E> {
        if let Some(existing) = self.get_cloned(&key) {
            return Ok(existing);
        }
        let value = init()?;
        let mut guard = write_lock(&self.inner);
        debug_assert!(
            guard.limits().max_bytes.is_none() && guard.limits().max_entry_bytes.is_none(),
            "use get_or_try_insert_weighted for byte-bounded ConcurrentSieveCache"
        );
        if let Some(existing) = guard.get(&key) {
            return Ok(existing.clone());
        }
        let _ = guard.insert(key, value.clone());
        Ok(value)
    }

    pub fn get_or_insert_weighted(
        &self,
        key: K,
        weight: impl FnOnce(&V) -> usize,
        init: impl FnOnce() -> V,
    ) -> V {
        if let Some(existing) = self.get_cloned(&key) {
            return existing;
        }
        let value = init();
        let mut guard = write_lock(&self.inner);
        if let Some(existing) = guard.get(&key) {
            return existing.clone();
        }
        let options = InsertOptions::weighted(weight(&value));
        let _ = guard.insert_with(key, value.clone(), options);
        value
    }

    pub fn get_or_try_insert_weighted<E>(
        &self,
        key: K,
        weight: impl FnOnce(&V) -> usize,
        init: impl FnOnce() -> Result<V, E>,
    ) -> Result<V, E> {
        if let Some(existing) = self.get_cloned(&key) {
            return Ok(existing);
        }
        let value = init()?;
        let mut guard = write_lock(&self.inner);
        if let Some(existing) = guard.get(&key) {
            return Ok(existing.clone());
        }
        let options = InsertOptions::weighted(weight(&value));
        let _ = guard.insert_with(key, value.clone(), options);
        Ok(value)
    }
}
