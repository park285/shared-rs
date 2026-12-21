use std::borrow::Borrow;
use std::collections::HashMap;
use std::fmt;
use std::hash::Hash;
use std::num::NonZeroUsize;
use std::time::Instant;

use crate::sync::{AtomicBool, Ordering};

#[cfg(test)]
mod tests;
mod types;

pub use types::{Admit, EvictionReport, InsertOptions, InsertOutcome, Limits, Removed};

pub(crate) enum SharedLookup<'a, V> {
    Hit(&'a V),
    Miss,
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
struct SlotId(NonZeroUsize);

impl SlotId {
    const fn index(self) -> usize {
        self.0.get() - 1
    }
}

struct Slot<K, V> {
    key: K,
    value: V,
    weight: usize,
    visited: AtomicBool,
    expires_at: Option<Instant>,
    prev: Option<SlotId>,
    next: Option<SlotId>,
}

impl<K, V> Slot<K, V> {
    fn is_visited(&self) -> bool {
        self.visited.load(Ordering::Relaxed)
    }

    fn mark_visited(&self) {
        if !self.visited.load(Ordering::Relaxed) {
            self.visited.store(true, Ordering::Relaxed);
        }
    }

    fn clear_visited(&self) {
        self.visited.store(false, Ordering::Relaxed);
    }

    fn is_expired(&self, now: Instant) -> bool {
        self.expires_at.is_some_and(|deadline| now >= deadline)
    }
}

fn record_expiry_inversion(
    first: &mut Option<Instant>,
    older: Option<Instant>,
    newer: Option<Instant>,
) {
    if let Some(deadline) = newer
        && older.is_none_or(|prior| prior > deadline)
    {
        *first = Some(first.map_or(deadline, |at| at.min(deadline)));
    }
}

impl<K: Clone, V: Clone> Clone for Slot<K, V> {
    fn clone(&self) -> Self {
        Self {
            key: self.key.clone(),
            value: self.value.clone(),
            weight: self.weight,
            visited: AtomicBool::new(self.is_visited()),
            expires_at: self.expires_at,
            prev: self.prev,
            next: self.next,
        }
    }
}

struct NewEntry<K, V> {
    key: K,
    value: V,
    weight: usize,
    now: Option<Instant>,
    expires_at: Option<Instant>,
}

type Slots<K, V> = Vec<Option<Slot<K, V>>>;

pub struct SieveCache<K, V> {
    limits: Limits,
    index: HashMap<K, SlotId>,
    slots: Slots<K, V>,
    free: Vec<SlotId>,
    head: Option<SlotId>,
    tail: Option<SlotId>,
    hand: Option<SlotId>,
    first_inverted_expiry: Option<Instant>,
    bytes: usize,
}

impl<K: Clone, V: Clone> Clone for SieveCache<K, V> {
    fn clone(&self) -> Self {
        Self {
            limits: self.limits,
            index: self.index.clone(),
            slots: self.slots.clone(),
            free: self.free.clone(),
            head: self.head,
            tail: self.tail,
            hand: self.hand,
            first_inverted_expiry: self.first_inverted_expiry,
            bytes: self.bytes,
        }
    }
}

impl<K, V> fmt::Debug for SieveCache<K, V> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SieveCache")
            .field("entries", &self.index.len())
            .field("bytes", &self.bytes)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl<K: Clone + Eq + Hash, V> SieveCache<K, V> {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            index: HashMap::new(),
            slots: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
            hand: None,
            first_inverted_expiry: None,
            bytes: 0,
        }
    }

    pub const fn limits(&self) -> Limits {
        self.limits
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn is_full(&self) -> bool {
        self.limits.max_entries == 0
            || self.limits.max_entry_bytes == Some(0)
            || self.index.len() >= self.limits.max_entries
            || self.limits.max_bytes.is_some_and(|max| self.bytes >= max)
    }

    pub fn get<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let now = self.limits.ttl.map(|_| Instant::now());
        self.lookup_slot_mut(key, now, true).map(|slot| &slot.value)
    }

    pub fn get_at<Q>(&mut self, key: &Q, now: Instant) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.lookup_slot_mut(key, Some(now), true)
            .map(|slot| &slot.value)
    }

    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let now = self.limits.ttl.map(|_| Instant::now());
        self.lookup_slot_mut(key, now, true)
            .map(|slot| &mut slot.value)
    }

    pub fn get_mut_at<Q>(&mut self, key: &Q, now: Instant) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.lookup_slot_mut(key, Some(now), true)
            .map(|slot| &mut slot.value)
    }

    pub fn get_shared<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let now = self.limits.ttl.map(|_| Instant::now());
        self.lookup_shared(key, now, true).into_option()
    }

    pub fn get_shared_at<Q>(&self, key: &Q, now: Instant) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.lookup_shared(key, Some(now), true).into_option()
    }

    pub fn peek<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let now = self.limits.ttl.map(|_| Instant::now());
        self.lookup_shared(key, now, false).into_option()
    }

    pub fn peek_at<Q>(&self, key: &Q, now: Instant) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.lookup_shared(key, Some(now), false).into_option()
    }

    pub fn peek_quiet<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let now = self.limits.ttl.map(|_| Instant::now());
        self.lookup_slot_mut(key, now, false)
            .map(|slot| &slot.value)
    }

    pub fn peek_quiet_at<Q>(&mut self, key: &Q, now: Instant) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.lookup_slot_mut(key, Some(now), false)
            .map(|slot| &slot.value)
    }

    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.peek(key).is_some()
    }

    pub fn contains_key_at<Q>(&self, key: &Q, now: Instant) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.peek_at(key, now).is_some()
    }

    pub fn insert(&mut self, key: K, value: V) -> InsertOutcome {
        self.insert_with(key, value, InsertOptions::default())
    }

    pub fn insert_at(&mut self, key: K, value: V, now: Instant) -> InsertOutcome {
        self.insert_with(key, value, InsertOptions::default().at(now))
    }

    pub fn insert_with(&mut self, key: K, value: V, options: InsertOptions) -> InsertOutcome {
        if !self.admits_weight(options.weight) {
            return InsertOutcome::default();
        }
        let now = self
            .limits
            .ttl
            .map(|_| options.now.unwrap_or_else(Instant::now));
        let expires_at =
            now.and_then(|instant| self.limits.ttl.and_then(|ttl| instant.checked_add(ttl)));
        let entry = NewEntry {
            key,
            value,
            weight: options.weight,
            now,
            expires_at,
        };
        if options.admit == Admit::OnlyIfRoom {
            return self.insert_only_if_room(entry);
        }
        self.insert_evicting(entry)
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let slot_id = *self.index.get(key)?;
        self.remove_slot(slot_id).map(|(value, _)| value)
    }

    pub fn evict_one(&mut self) -> Option<V> {
        let victim = self.next_victim()?;
        self.remove_slot(victim).map(|(value, _)| value)
    }

    pub fn retain(&mut self, keep: impl FnMut(&K, &V) -> bool) -> Removed {
        self.retain_inner(keep, None)
    }

    pub fn retain_into(
        &mut self,
        keep: impl FnMut(&K, &V) -> bool,
        removed: &mut Vec<V>,
    ) -> Removed {
        self.retain_inner(keep, Some(removed))
    }

    pub fn purge_expired(&mut self, now: Instant) -> Removed {
        self.purge_expired_inner(now, None)
    }

    pub fn purge_expired_into(&mut self, now: Instant, removed: &mut Vec<V>) -> Removed {
        self.purge_expired_inner(now, Some(removed))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.slots
            .iter()
            .filter_map(|slot| slot.as_ref().map(|entry| (&entry.key, &entry.value)))
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.slots
            .iter()
            .filter_map(|slot| slot.as_ref().map(|entry| &entry.value))
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.slots
            .iter_mut()
            .filter_map(|slot| slot.as_mut().map(|entry| &mut entry.value))
    }

    pub fn clear(&mut self) {
        self.index.clear();
        self.slots.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
        self.hand = None;
        self.first_inverted_expiry = None;
        self.bytes = 0;
    }

    pub(crate) fn lookup_shared<Q>(
        &self,
        key: &Q,
        now: Option<Instant>,
        touch: bool,
    ) -> SharedLookup<'_, V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let Some(&slot_id) = self.index.get(key) else {
            return SharedLookup::Miss;
        };
        let Some(slot) = self.slots[slot_id.index()].as_ref() else {
            return SharedLookup::Miss;
        };
        if let Some(instant) = now
            && slot.is_expired(instant)
        {
            return SharedLookup::Expired;
        }
        if touch {
            slot.mark_visited();
        }
        SharedLookup::Hit(&slot.value)
    }

    fn lookup_slot_mut<Q>(
        &mut self,
        key: &Q,
        now: Option<Instant>,
        touch: bool,
    ) -> Option<&mut Slot<K, V>>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let slot_id = *self.index.get(key)?;
        let expired = now.is_some_and(|instant| {
            self.slots[slot_id.index()]
                .as_ref()
                .is_some_and(|slot| slot.is_expired(instant))
        });
        if expired {
            self.remove_slot(slot_id);
            return None;
        }
        let slot = self.slots[slot_id.index()].as_mut()?;
        if touch {
            slot.mark_visited();
        }
        Some(slot)
    }

    fn retain_inner(
        &mut self,
        mut keep: impl FnMut(&K, &V) -> bool,
        mut collected: Option<&mut Vec<V>>,
    ) -> Removed {
        let mut doomed = Vec::new();
        let mut cursor = self.head;
        while let Some(slot_id) = cursor {
            let Some(slot) = self.slots[slot_id.index()].as_ref() else {
                break;
            };
            if !keep(&slot.key, &slot.value) {
                doomed.push(slot_id);
            }
            cursor = slot.next;
        }
        self.reserve_removals(doomed.len(), collected.as_deref_mut());
        let mut removed = Removed::default();
        for slot_id in doomed {
            self.remove_into(slot_id, &mut removed, collected.as_deref_mut());
        }
        removed
    }

    fn expired_suffix(&self, now: Instant) -> Option<(SlotId, usize)> {
        let head = self.head?;
        if self.slots[head.index()].as_ref()?.is_expired(now) {
            return Some((head, self.len()));
        }
        let mut cursor = self.tail;
        let mut first = None;
        let mut count = 0;
        while let Some(slot_id) = cursor {
            let slot = self.slots[slot_id.index()].as_ref()?;
            if !slot.is_expired(now) {
                break;
            }
            first = Some(slot_id);
            count += 1;
            cursor = slot.prev;
        }
        first.map(|id| (id, count))
    }

    fn purge_expired_inner(&mut self, now: Instant, mut collected: Option<&mut Vec<V>>) -> Removed {
        if self.limits.ttl.is_none() {
            return Removed::default();
        }
        let suffix_only = self.first_inverted_expiry.is_none_or(|at| now < at);
        let mut cursor = if suffix_only {
            let Some((start, count)) = self.expired_suffix(now) else {
                return Removed::default();
            };
            self.reserve_removals(count, collected.as_deref_mut());
            Some(start)
        } else {
            self.head
        };
        let mut removed = Removed::default();
        let mut first_inverted_expiry = None;
        let mut newer = None;
        while let Some(slot_id) = cursor {
            let Some(slot) = self.slots[slot_id.index()].as_ref() else {
                break;
            };
            cursor = slot.next;
            if suffix_only || slot.is_expired(now) {
                self.remove_into(slot_id, &mut removed, collected.as_deref_mut());
            } else {
                record_expiry_inversion(&mut first_inverted_expiry, slot.expires_at, newer);
                newer = slot.expires_at;
            }
        }
        if !suffix_only {
            self.first_inverted_expiry = first_inverted_expiry;
        }
        removed
    }

    fn insert_evicting(&mut self, entry: NewEntry<K, V>) -> InsertOutcome {
        let mut evicted = EvictionReport::default();
        let replaced = self.remove_for_reinsert(&entry.key, entry.now, &mut evicted);
        if !self.has_room_for(entry.weight)
            && let Some(instant) = entry.now
        {
            self.collect_expired(instant, &mut evicted);
        }
        self.evict_for(entry.weight, &mut evicted);
        let stored = self.has_room_for(entry.weight);
        if stored {
            self.push_head(entry);
        }
        InsertOutcome {
            stored,
            replaced,
            evicted,
        }
    }

    fn insert_only_if_room(&mut self, entry: NewEntry<K, V>) -> InsertOutcome {
        let mut evicted = EvictionReport::default();
        let mut fits = self.fits_without_eviction(&entry.key, entry.weight);
        if !fits && let Some(instant) = entry.now {
            self.collect_expired(instant, &mut evicted);
            fits = evicted.expired > 0 && self.fits_without_eviction(&entry.key, entry.weight);
        }
        if !fits {
            return InsertOutcome {
                stored: false,
                replaced: false,
                evicted,
            };
        }
        let replaced = self.remove_for_reinsert(&entry.key, entry.now, &mut evicted);
        self.push_head(entry);
        InsertOutcome {
            stored: true,
            replaced,
            evicted,
        }
    }

    fn remove_for_reinsert(
        &mut self,
        key: &K,
        now: Option<Instant>,
        report: &mut EvictionReport,
    ) -> bool {
        let Some(&slot_id) = self.index.get(key) else {
            return false;
        };
        let expired = now.is_some_and(|instant| {
            self.slots[slot_id.index()]
                .as_ref()
                .is_some_and(|slot| slot.is_expired(instant))
        });
        let Some((_, weight)) = self.remove_slot(slot_id) else {
            return false;
        };
        if expired {
            report.expired += 1;
            report.bytes += u64::try_from(weight).unwrap_or(u64::MAX);
            return false;
        }
        true
    }

    const fn admits_weight(&self, weight: usize) -> bool {
        if self.limits.max_entries == 0 {
            return false;
        }
        if self.limits.tracks_bytes() && weight == 0 {
            return false;
        }
        if let Some(max_entry) = self.limits.max_entry_bytes
            && weight > max_entry
        {
            return false;
        }
        if let Some(max_bytes) = self.limits.max_bytes
            && weight > max_bytes
        {
            return false;
        }
        true
    }

    fn has_room_for(&self, incoming: usize) -> bool {
        let Some(next_bytes) = self.bytes.checked_add(incoming) else {
            return false;
        };
        self.index.len() < self.limits.max_entries
            && self.limits.max_bytes.is_none_or(|max| next_bytes <= max)
    }

    fn fits_without_eviction(&self, key: &K, incoming: usize) -> bool {
        let (existing_count, existing_bytes) = match self.index.get(key) {
            Some(&slot_id) => (
                1,
                self.slots[slot_id.index()]
                    .as_ref()
                    .map_or(0, |slot| slot.weight),
            ),
            None => (0, 0),
        };
        let next_entries = self
            .index
            .len()
            .saturating_sub(existing_count)
            .saturating_add(1);
        let Some(next_bytes) = self
            .bytes
            .saturating_sub(existing_bytes)
            .checked_add(incoming)
        else {
            return false;
        };
        next_entries <= self.limits.max_entries
            && self.limits.max_bytes.is_none_or(|max| next_bytes <= max)
    }

    fn collect_expired(&mut self, now: Instant, report: &mut EvictionReport) {
        let removed = self.purge_expired(now);
        report.expired += removed.count;
        report.bytes += removed.bytes;
    }

    fn evict_for(&mut self, incoming: usize, report: &mut EvictionReport) {
        while !self.index.is_empty() {
            let over_bytes = match self.bytes.checked_add(incoming) {
                None => true,
                Some(next) => self.limits.max_bytes.is_some_and(|max| next > max),
            };
            if !over_bytes && self.index.len() < self.limits.max_entries {
                break;
            }
            let Some(victim) = self.next_victim() else {
                break;
            };
            let Some((_, weight)) = self.remove_slot(victim) else {
                break;
            };
            report.bytes += u64::try_from(weight).unwrap_or(u64::MAX);
            if over_bytes {
                report.by_bytes += 1;
            } else {
                report.by_count += 1;
            }
        }
    }

    fn next_victim(&mut self) -> Option<SlotId> {
        let mut cursor = self.hand.or(self.tail)?;
        loop {
            let Some(slot) = self.slots[cursor.index()].as_ref() else {
                self.hand = None;
                return None;
            };
            if !slot.is_visited() {
                self.hand = slot.prev;
                return Some(cursor);
            }
            slot.clear_visited();
            cursor = slot.prev.or(self.tail)?;
        }
    }

    fn push_head(&mut self, entry: NewEntry<K, V>) {
        let old_head = self.head;
        let slot = Slot {
            key: entry.key.clone(),
            value: entry.value,
            weight: entry.weight,
            visited: AtomicBool::new(false),
            expires_at: entry.expires_at,
            prev: None,
            next: old_head,
        };
        let slot_id = self.allocate_slot(slot);
        if let Some(prev_head) = old_head
            && let Some(node) = self.slots[prev_head.index()].as_mut()
        {
            record_expiry_inversion(
                &mut self.first_inverted_expiry,
                node.expires_at,
                entry.expires_at,
            );
            node.prev = Some(slot_id);
        } else {
            self.first_inverted_expiry = None;
            self.tail = Some(slot_id);
        }
        self.head = Some(slot_id);
        self.index.insert(entry.key, slot_id);
        self.bytes += entry.weight;
    }

    fn allocate_slot(&mut self, slot: Slot<K, V>) -> SlotId {
        if let Some(reused) = self.free.pop() {
            self.slots[reused.index()] = Some(slot);
            reused
        } else {
            self.slots.push(Some(slot));
            SlotId(NonZeroUsize::new(self.slots.len()).expect("just pushed a slot"))
        }
    }

    fn reserve_removals(&mut self, count: usize, collected: Option<&mut Vec<V>>) {
        self.free.reserve(count);
        if let Some(out) = collected {
            out.reserve(count);
        }
    }

    fn remove_into(
        &mut self,
        slot_id: SlotId,
        removed: &mut Removed,
        collected: Option<&mut Vec<V>>,
    ) {
        let Some((value, weight)) = self.remove_slot(slot_id) else {
            return;
        };
        if let Some(out) = collected {
            out.push(value);
        }
        removed.count += 1;
        removed.bytes += u64::try_from(weight).unwrap_or(u64::MAX);
    }

    fn remove_slot(&mut self, slot_id: SlotId) -> Option<(V, usize)> {
        let slot = self.slots[slot_id.index()].take()?;
        self.index.remove(&slot.key);
        self.bytes -= slot.weight;
        if self.hand == Some(slot_id) {
            self.hand = slot.prev;
        }
        self.unlink_neighbors(slot.prev, slot.next);
        self.free.push(slot_id);
        Some((slot.value, slot.weight))
    }

    fn unlink_neighbors(&mut self, prev: Option<SlotId>, next: Option<SlotId>) {
        match prev {
            Some(prev_id) => {
                if let Some(node) = self.slots[prev_id.index()].as_mut() {
                    node.next = next;
                }
            }
            None => self.head = next,
        }
        match next {
            Some(next_id) => {
                if let Some(node) = self.slots[next_id.index()].as_mut() {
                    node.prev = prev;
                }
            }
            None => self.tail = prev,
        }
    }
}

impl<'a, V> SharedLookup<'a, V> {
    const fn into_option(self) -> Option<&'a V> {
        match self {
            Self::Hit(value) => Some(value),
            Self::Miss | Self::Expired => None,
        }
    }
}
