#![cfg(not(shuttle))]

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::time::{Duration, Instant};

use super::{Admit, EvictionReport, InsertOptions, Limits, Removed, SieveCache, SlotId};

fn assert_invariants<K: Clone + Eq + Hash + std::fmt::Debug, V>(cache: &SieveCache<K, V>) {
    let active = cache.slots.iter().filter(|slot| slot.is_some()).count();
    let within_bytes = cache
        .limits
        .max_bytes
        .is_none_or(|max| cache.bytes() <= max);
    let hand_valid = cache
        .hand
        .is_none_or(|hand| cache.slots[hand.index()].is_some());
    assert_eq!(
        (
            active,
            active + cache.free.len(),
            cache.len() <= cache.limits.max_entries,
            within_bytes,
            hand_valid,
        ),
        (cache.index.len(), cache.slots.len(), true, true, true)
    );
    assert_list_invariants(cache);
}

fn collect_forward<K: Clone + Eq + Hash + std::fmt::Debug, V>(
    cache: &SieveCache<K, V>,
) -> (Vec<SlotId>, usize) {
    let mut forward = Vec::with_capacity(cache.len());
    let mut total_bytes = 0usize;
    let mut cursor = cache.head;
    while let Some(id) = cursor {
        let slot = cache.slots[id.index()]
            .as_ref()
            .expect("head chain slot present");
        assert_eq!(cache.index.get(&slot.key), Some(&id));
        total_bytes += slot.weight;
        forward.push(id);
        cursor = slot.next;
    }
    (forward, total_bytes)
}

fn assert_list_invariants<K: Clone + Eq + Hash + std::fmt::Debug, V>(cache: &SieveCache<K, V>) {
    let (forward, total_bytes) = collect_forward(cache);
    let mut backward = Vec::with_capacity(cache.len());
    let mut back_cursor = cache.tail;
    while let Some(id) = back_cursor {
        let slot = cache.slots[id.index()]
            .as_ref()
            .expect("tail chain slot present");
        backward.push(id);
        back_cursor = slot.prev;
    }
    let deadline = |id: SlotId| cache.slots[id.index()].as_ref().unwrap().expires_at;
    let mut inversions = 0;
    for &[older, newer] in backward.array_windows() {
        if let Some(at) = deadline(newer)
            && deadline(older).is_none_or(|prior| prior > at)
        {
            inversions += 1;
            assert!(cache.expiry.first.is_some_and(|first| first <= at));
        }
    }
    assert_eq!(cache.expiry.inversions, inversions);
    assert_eq!(cache.expiry.first.is_none(), inversions == 0);
    backward.reverse();
    assert_eq!(
        (forward.len(), total_bytes, forward),
        (cache.len(), cache.bytes(), backward)
    );
}

const fn next_rand(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn optional_slot_links_fit_in_one_machine_word() {
    assert_eq!(size_of::<Option<SlotId>>(), size_of::<usize>());
}

#[test]
fn entry_and_byte_limits_track_eviction_reasons() {
    let mut cache = SieveCache::new(Limits::with_bytes(2, 250));
    let s1 = cache
        .insert_with("a", 1, InsertOptions::weighted(80))
        .stored;
    let s2 = cache
        .insert_with("b", 2, InsertOptions::weighted(80))
        .stored;
    let hit_a = cache.get("a").copied();
    let by_count = cache.insert_with("c", 3, InsertOptions::weighted(80));
    let after_count = (cache.get("b").copied(), cache.get("a").copied());
    let by_bytes = cache.insert_with("d", 4, InsertOptions::weighted(200));
    assert_eq!(
        (
            s1,
            s2,
            hit_a,
            by_count.evicted,
            after_count,
            by_bytes.evicted,
            cache.len(),
            cache.bytes(),
        ),
        (
            true,
            true,
            Some(1),
            EvictionReport {
                by_count: 1,
                by_bytes: 0,
                expired: 0,
                bytes: 80,
            },
            (None, Some(1)),
            EvictionReport {
                by_count: 0,
                by_bytes: 2,
                expired: 0,
                bytes: 160,
            },
            1,
            200,
        )
    );
    assert_invariants(&cache);
}

#[test]
fn zero_weight_and_oversized_entries_are_rejected() {
    let mut disabled = SieveCache::new(Limits::entries(0));
    let disabled_ok = !disabled.insert("a", 1).stored && disabled.is_full();

    let mut cache = SieveCache::new(Limits::with_bytes(4, 100).with_max_entry_bytes(60));
    let results = [
        cache
            .insert_with("zero", 0, InsertOptions::weighted(0))
            .stored,
        cache
            .insert_with("over_entry", 1, InsertOptions::weighted(61))
            .stored,
        cache
            .insert_with("over_total", 2, InsertOptions::weighted(101))
            .stored,
        cache
            .insert_with("ok", 3, InsertOptions::weighted(60))
            .stored,
    ];
    assert_eq!(
        (disabled_ok, results, cache.len(), cache.bytes()),
        (true, [false, false, false, true], 1, 60)
    );
    assert_invariants(&cache);
}

#[test]
fn overflowing_weight_evicts_instead_of_wrapping_total_bytes() {
    let mut cache = SieveCache::new(Limits::entries(4));
    let first = cache.insert_with("a", 1, InsertOptions::weighted(usize::MAX));
    let rejected_room = cache.insert_with("b", 2, InsertOptions::only_if_room(1));
    let second = cache.insert_with("b", 2, InsertOptions::weighted(1));
    assert_eq!(
        (
            first.stored,
            rejected_room.stored,
            second.stored,
            second.evicted.by_bytes,
            cache.len(),
            cache.bytes(),
        ),
        (true, false, true, 1, 1, 1)
    );
    assert_invariants(&cache);
}

#[test]
fn fullness_at_the_byte_limit_depends_on_whether_zero_weight_is_admissible() {
    for (limits, full) in [
        (Limits::entries(2), false),
        (Limits::entries(2).with_max_entry_bytes(usize::MAX), true),
        (Limits::with_bytes(2, usize::MAX), true),
    ] {
        let mut cache = SieveCache::new(limits);
        assert!(
            cache
                .insert_with("a", 1, InsertOptions::weighted(usize::MAX))
                .stored
        );
        assert_eq!(cache.is_full(), full);
        assert!(
            !cache
                .insert_with("b", 2, InsertOptions::only_if_room(1))
                .stored
        );
        assert_eq!(
            cache
                .insert_with("b", 2, InsertOptions::only_if_room(0))
                .stored,
            !full
        );
        let replacement = cache.insert_with("a", 3, InsertOptions::only_if_room(usize::MAX));
        assert!(replacement.stored && replacement.replaced);
        assert_eq!(cache.bytes(), usize::MAX);
        assert_invariants(&cache);
    }
}

#[test]
fn only_if_room_keeps_existing_entries_and_handles_replacement() {
    let mut cache = SieveCache::new(Limits::with_bytes(2, 100));
    let s1 = cache
        .insert_with("a", 1, InsertOptions::only_if_room(60))
        .stored;
    let s2 = cache
        .insert_with("b", 2, InsertOptions::only_if_room(60))
        .stored;
    let s3 = cache
        .insert_with("c", 3, InsertOptions::only_if_room(40))
        .stored;
    let full = cache.is_full();
    let reject_grow = cache
        .insert_with("a", 4, InsertOptions::only_if_room(70))
        .stored;
    let kept = cache.peek("a").copied();
    let replaced = cache.insert_with("a", 5, InsertOptions::only_if_room(50));
    assert_eq!(
        (
            [s1, s2, s3, full, reject_grow],
            kept,
            replaced.stored,
            replaced.replaced,
            cache.len(),
            cache.bytes(),
            cache.peek("a").copied(),
        ),
        (
            [true, false, true, true, false],
            Some(1),
            true,
            true,
            2,
            90,
            Some(5)
        )
    );
    assert_invariants(&cache);
}

#[test]
fn ttl_expiration_prefers_expired_before_live_and_cleans_on_lookup() {
    let start = Instant::now();
    let later = start + Duration::from_secs(90);
    let mut cache = SieveCache::new(Limits::with_ttl(2, Duration::from_secs(60)));
    let _ = cache.insert_at("old".to_owned(), 1, start);
    let _ = cache.insert_at("live".to_owned(), 2, later);
    let outcome = cache.insert_at("new".to_owned(), 3, later);
    let live_vals = (
        cache.get_at("live", later).copied(),
        cache.get_at("new", later).copied(),
    );
    let expired_at = later + Duration::from_secs(60);
    let peek_none = cache.peek_at("live", expired_at).is_none();
    let len_after_peek = cache.len();
    let quiet_none = cache.peek_quiet_at("live", expired_at).is_none();
    let len_after_quiet = cache.len();
    let get_none = cache.get_at("new", expired_at).is_none();
    assert_eq!(
        (
            outcome.stored,
            outcome.evicted.expired,
            outcome.evicted.total_evicted(),
            live_vals,
            peek_none,
            len_after_peek,
            quiet_none,
            len_after_quiet,
            get_none,
            cache.len(),
        ),
        (true, 1, 0, (Some(2), Some(3)), true, 2, true, 1, true, 0)
    );
    assert_invariants(&cache);
}

#[test]
fn only_if_room_reclaims_expired_entries_before_rejecting() {
    let start = Instant::now();
    let later = start + Duration::from_secs(61);
    let mut cache =
        SieveCache::new(Limits::with_bytes(1, 100).with_opt_ttl(Some(Duration::from_secs(60))));
    let first = cache.insert_with("old", 1, InsertOptions::only_if_room(80).at(start));
    let second = cache.insert_with("fresh", 2, InsertOptions::only_if_room(80).at(later));
    assert_eq!(
        (
            first.stored,
            second.stored,
            second.evicted.expired,
            second.evicted.bytes,
            cache.get_at("fresh", later).copied(),
        ),
        (true, true, 1, 80, Some(2))
    );
    assert_invariants(&cache);
}

#[test]
fn expiry_sweep_preserves_collection_order_and_sieve_hand() {
    let start = Instant::now();
    let mut cache = SieveCache::new(Limits::with_ttl(5, Duration::from_secs(5)));
    for key in 0..5 {
        let _ = cache.insert_at(key, key, start + Duration::from_secs(key));
    }
    let _ = cache.get_at(&0, start);
    assert_eq!(cache.evict_one(), Some(1));
    let mut expired = vec![99];
    let result = cache.purge_expired_into(start + Duration::from_secs(7), &mut expired);
    assert_eq!(result, Removed { count: 2, bytes: 0 });
    assert_eq!(expired, [99, 2, 0]);
    assert_eq!(cache.evict_one(), Some(3));
    assert_eq!(cache.get_at(&4, start + Duration::from_secs(8)), Some(&4));
    assert_invariants(&cache);
}

#[test]
fn the_newest_deadline_expires_the_whole_ordered_cache_in_collection_order() {
    let start = Instant::now();
    let mut cache = SieveCache::new(Limits::with_ttl(4, Duration::from_secs(5)));
    for key in 1..=4 {
        let at = start + Duration::from_secs(key);
        let _ = cache.insert_with(key, key, InsertOptions::weighted(2).at(at));
    }
    let mut values = vec![7];
    let end = start + Duration::from_secs(9);
    let removed = cache.purge_expired_into(end, &mut values);
    assert_eq!(
        (removed, values, cache.len()),
        (Removed { count: 4, bytes: 8 }, vec![7, 4, 3, 2, 1], 0)
    );
    assert_invariants(&cache);
    for key in 5..=8 {
        assert!(cache.insert_at(key, key, end).stored);
    }
    assert_eq!(cache.slots.len(), 4);
    assert_eq!(cache.evict_one(), Some(5));
    assert_invariants(&cache);
}

#[test]
fn an_unbounded_deadline_cannot_hide_a_later_insertion_that_expires() {
    let start = Instant::now();
    let mut cache = SieveCache::new(Limits::with_ttl(4, Duration::from_secs(1)));
    for (key, expires_at) in [Some(start), None, Some(start), None]
        .into_iter()
        .enumerate()
    {
        cache.push_head(super::NewEntry {
            key,
            value: key,
            weight: 0,
            now: Some(start),
            expires_at,
        });
    }
    assert!(cache.expiry.first.is_some());
    let mut values = Vec::new();
    let removed = cache.purge_expired_into(start, &mut values);
    assert_eq!((removed.count, values), (2, vec![2, 0]));
    assert!(cache.expiry.first.is_none());
    assert_eq!(cache.purge_expired(start), Removed::default());
    assert_invariants(&cache);
}

#[test]
fn removing_between_inverted_deadlines_preserves_the_surviving_expiration() {
    let base = Instant::now();
    let at = |seconds| base + Duration::from_secs(seconds);
    let mut cache = SieveCache::new(Limits::with_ttl(4, Duration::from_secs(10)));
    for (key, time) in [(1, 9), (2, 6), (3, 0), (4, 8)] {
        assert!(cache.insert_at(key, key, at(time)).stored);
    }
    assert_eq!(cache.remove(&2), Some(2));
    assert_invariants(&cache);
    let mut replaced = cache.clone();
    let outcome = replaced.insert_at(3, 30, at(10));
    assert_eq!(outcome.evicted.expired, 1);
    assert_invariants(&replaced);
    assert_eq!(replaced.purge_expired(at(18)).count, 1);
    assert_eq!(replaced.get_at(&3, at(18)), Some(&30));
    let mut expired = Vec::new();
    cache.purge_expired_into(at(10), &mut expired);
    assert_eq!(expired, [3]);
    assert_invariants(&cache);
}

#[test]
fn expiring_the_tail_preserves_earlier_deadlines_inside_the_list() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut cache = SieveCache::new(Limits::with_ttl(6, Duration::from_secs(10)));
    for seconds in [0, 10, 5, 15, 3, 20] {
        let _ = cache.insert_at(seconds, seconds, at(seconds));
    }
    let mut removed = Vec::new();
    let _ = cache.purge_expired_into(at(10), &mut removed);
    assert_eq!(removed, [0]);
    let _ = cache.insert_at(21, 21, at(21));
    let admit = cache.insert_with(22, 22, InsertOptions::only_if_room(0).at(at(13)));
    assert!(admit.stored);
    assert_eq!(admit.evicted.expired, 1);
    assert!(!cache.contains_key_at(&3, start));
    let _ = cache.purge_expired_into(at(15), &mut removed);
    assert_eq!(removed, [0, 5]);
    let _ = cache.purge_expired_into(at(23), &mut removed);
    assert_eq!(removed, [0, 5, 22, 10]);
    assert_invariants(&cache);
}

#[test]
fn out_of_order_expirations_survive_replacement_clone_and_slot_reuse() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut cache =
        SieveCache::new(Limits::with_ttl(4, Duration::from_secs(10)).with_max_bytes(10));
    for (key, time) in [(1, 9), (2, 0), (3, 8), (4, 2)] {
        let _ = cache.insert_with(key, key, InsertOptions::weighted(key).at(at(time)));
    }
    let mut copy = cache.clone();
    let mut expired = Vec::new();
    let purged = copy.purge_expired_into(at(12), &mut expired);
    assert_eq!(
        (purged, expired, cache.len()),
        (Removed { count: 2, bytes: 6 }, vec![4, 2], 4)
    );
    let inserted = cache.insert_with(2, 20, InsertOptions::only_if_room(6).at(at(12)));
    assert_eq!(
        (
            inserted.stored,
            inserted.replaced,
            inserted.evicted.expired,
            inserted.evicted.bytes,
            cache.bytes()
        ),
        (true, false, 2, 6, 10)
    );
    assert_eq!(cache.purge_expired(at(18)), Removed { count: 1, bytes: 3 });
    assert_eq!(cache.get_at(&1, at(18)), Some(&1));
    assert_eq!(cache.get_at(&2, at(18)), Some(&20));
    assert_invariants(&cache);
    cache.clear();
    let _ = cache.insert_with(1, 8, InsertOptions::weighted(4).at(at(0)));
    assert_eq!(cache.purge_expired(at(10)), Removed { count: 1, bytes: 4 });
    assert_invariants(&cache);
}

#[test]
fn a_mixed_sweep_keeps_the_hand_and_rebuilds_deadlines_across_removed_runs() {
    let base = Instant::now();
    let at = |seconds| base + Duration::from_secs(seconds);
    let mut cache = SieveCache::new(Limits::with_ttl(8, Duration::from_secs(10)));
    for (key, time) in [
        (1, 18),
        (2, 16),
        (3, 0),
        (4, 1),
        (5, 6),
        (6, 0),
        (7, 15),
        (8, 1),
    ] {
        assert!(
            cache
                .insert_with(key, key, InsertOptions::weighted(key).at(at(time)))
                .stored
        );
    }
    assert_eq!(cache.get_at(&1, base), Some(&1));
    assert_eq!(cache.evict_one(), Some(2));
    let mut values = vec![99];
    let removed = cache.purge_expired_into(at(11), &mut values);
    assert_eq!(
        removed,
        Removed {
            count: 4,
            bytes: 21
        }
    );
    assert_eq!(values, [99, 8, 6, 4, 3]);
    assert_eq!(cache.bytes(), 13);
    assert_invariants(&cache);
    let mut copy = cache.clone();
    assert_eq!(copy.evict_one(), Some(5));
    assert_eq!(cache.purge_expired(at(16)), Removed { count: 1, bytes: 5 });
    assert_eq!(cache.purge_expired(at(25)), Removed { count: 1, bytes: 7 });
    assert_eq!(cache.evict_one(), Some(1));
    assert_invariants(&cache);
}

#[test]
fn closing_a_gap_preserves_the_new_deadline_inversion_before_the_ordered_tail() {
    let base = Instant::now();
    let at = |seconds| base + Duration::from_secs(seconds);
    let mut cache = SieveCache::new(Limits::with_ttl(8, Duration::from_secs(10)));
    for (key, time) in [0, 1, 12, 14, 0, 2, 8, 10].into_iter().enumerate() {
        assert!(cache.insert_at(key, key, at(time)).stored);
    }
    let mut values = Vec::new();
    for (time, expected) in [
        (12, &[5, 4, 1, 0][..]),
        (18, &[6]),
        (20, &[7]),
        (22, &[2]),
        (24, &[3]),
    ] {
        values.clear();
        cache.purge_expired_into(at(time), &mut values);
        assert_eq!(values, expected);
        assert_invariants(&cache);
    }
}

#[test]
fn expired_entries_match_individual_deadlines_for_nonmonotonic_times() {
    let start = Instant::now();
    let mut rng = 0xab3a_7d3f_8e71_92db;
    for _ in 0..200 {
        let mut cache = SieveCache::new(Limits::with_ttl(64, Duration::from_secs(30)));
        let mut times = HashMap::new();
        for _ in 0..96 {
            let key = next_rand(&mut rng) % 48;
            let time = next_rand(&mut rng) % 25;
            let _ = cache.insert_at(key, key, start + Duration::from_secs(time));
            times.insert(key, time);
        }
        for time in [30, 31, 39, 53, 54] {
            let before = times.len();
            times.retain(|_, inserted| *inserted + 30 > time);
            let result = cache.purge_expired(start + Duration::from_secs(time));
            assert_eq!(result.count, (before - times.len()) as u64);
            assert_eq!(cache.len(), times.len());
            assert!(cache.iter().all(|(key, _)| times.contains_key(key)));
            assert_invariants(&cache);
        }
    }
}

#[test]
fn overwritten_key_refreshes_position_and_does_not_double_count_bytes() {
    let mut cache = SieveCache::new(Limits::with_bytes(2, 100));
    let _ = cache.insert_with("a", 1, InsertOptions::weighted(40));
    let _ = cache.insert_with("b", 2, InsertOptions::weighted(40));
    let updated = cache.insert_with("a", 3, InsertOptions::weighted(50));
    let mid = (cache.len(), cache.bytes());
    let third = cache.insert_with("c", 4, InsertOptions::weighted(40));
    assert_eq!(
        (
            updated.stored,
            updated.replaced,
            mid,
            third.stored,
            cache.peek("a").copied(),
            cache.peek("b").copied(),
            cache.peek("c").copied(),
        ),
        (true, true, (2, 90), true, Some(3), None, Some(4))
    );
    assert_invariants(&cache);
}

#[test]
fn sieve_retains_hot_entries_during_one_shot_scan_and_quiet_peek() {
    let mut cache = SieveCache::new(Limits::entries(3));
    for (key, value) in [("hot", 1), ("a", 2), ("b", 3)] {
        let _ = cache.insert(key, value);
    }
    let touch_hot = cache.get("hot").copied();
    let quiet_a = (cache.peek("a").copied(), cache.peek_quiet("a").copied());
    let _ = cache.insert("c", 4);
    let after_scan = (cache.peek("hot").copied(), cache.peek("a").copied());
    let _ = cache.get("b");
    let _ = cache.get("c");
    let _ = cache.get("hot");
    let wrap = cache.insert("d", 5).stored;
    assert_eq!(
        (touch_hot, quiet_a, after_scan, wrap, cache.len()),
        (Some(1), (Some(2), Some(2)), (Some(1), None), true, 3)
    );
    assert_invariants(&cache);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CollidingKey(u8);

thread_local! {
    static HASHES_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

impl Hash for CollidingKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if let Some(left) = HASHES_LEFT.get() {
            if left == 0 {
                std::panic::panic_any(self.0);
            }
            HASHES_LEFT.set(Some(left - 1));
        }
        0_u8.hash(state);
    }
}

fn interrupted_insert(
    cache: &mut SieveCache<CollidingKey, u8>,
    options: InsertOptions,
    successful_hashes: usize,
) -> u8 {
    std::thread::scope(|scope| {
        let insert = scope.spawn(|| {
            HASHES_LEFT.set(Some(successful_hashes));
            cache.insert_with(CollidingKey(0), 0, options)
        });
        *insert.join().unwrap_err().downcast::<u8>().unwrap()
    })
}

#[test]
fn a_panicking_hash_cannot_publish_a_slot_without_its_index_entry() {
    let mut cache = SieveCache::new(Limits::with_ttl(2, Duration::from_secs(10)));
    let start = Instant::now();
    let options = InsertOptions::weighted(3).at(start);
    assert!(cache.insert_with(CollidingKey(1), 1, options).stored);
    for key in 2..=3 {
        assert_eq!(interrupted_insert(&mut cache, options, 1), 0);
        assert_eq!(cache.values().copied().collect::<Vec<_>>(), [1]);
        assert_invariants(&cache);
        assert!(cache.insert_with(CollidingKey(key), key, options).stored);
        assert_eq!(cache.remove(&CollidingKey(key)), Some(key));
    }
    assert_eq!(
        cache.purge_expired(start + Duration::from_secs(10)),
        Removed { count: 1, bytes: 3 }
    );
    assert_invariants(&cache);
}

#[test]
fn an_interrupted_in_place_rehash_keeps_only_reachable_entries() {
    let mut cache = SieveCache::new(Limits::with_ttl(28, Duration::from_secs(10)));
    let start = Instant::now();
    let options = InsertOptions::weighted(3).at(start);
    for key in 1..=28 {
        let at = start + Duration::from_secs(u64::from(key % 2));
        assert!(
            cache
                .insert_with(CollidingKey(key), key, options.at(at))
                .stored
        );
    }
    for key in 1..=15 {
        assert_eq!(cache.remove(&CollidingKey(key)), Some(key));
    }
    let interrupted = interrupted_insert(&mut cache, options, 3);
    assert!((16..=28).contains(&interrupted));
    assert_invariants(&cache);
    let survivor = *cache.values().next().expect("already rehashed");
    assert_eq!(
        cache.peek_at(&CollidingKey(survivor), start),
        Some(&survivor)
    );
    assert_eq!(cache.peek_at(&CollidingKey(interrupted), start), None);
    let replacement = cache.insert_with(CollidingKey(interrupted), 99, options);
    assert!(replacement.stored && !replacement.replaced);
    assert_eq!(cache.evict_one(), Some(survivor));
    assert_eq!(cache.peek_at(&CollidingKey(interrupted), start), Some(&99));
    assert_eq!(
        cache.purge_expired(start + Duration::from_secs(10)),
        Removed { count: 1, bytes: 3 }
    );
    assert_invariants(&cache);
}

#[test]
fn retain_and_clear_preserve_slab_invariants() {
    let mut cache = SieveCache::new(Limits::with_bytes(10, 1000));
    for file in 0..3_usize {
        let _ = cache.insert_with((1_u64, file), file, InsertOptions::weighted(10));
        let _ = cache.insert_with((2_u64, file), file, InsertOptions::weighted(20));
    }
    let removed = cache.retain(|(generation, _), _| *generation != 1);
    let after_retain = (
        cache.len(),
        cache.bytes(),
        cache.peek(&(1, 0)).copied(),
        cache.peek(&(2, 0)).copied(),
    );
    assert_invariants(&cache);

    cache.clear();
    let after_clear = (cache.is_empty(), cache.bytes());
    assert_invariants(&cache);
    let reused = cache
        .insert_with((3, 0), 99, InsertOptions::weighted(50))
        .stored;
    assert_eq!(
        (removed, after_retain, after_clear, reused),
        (
            Removed {
                count: 3,
                bytes: 30
            },
            (3, 60, None, Some(0)),
            (true, 0),
            true,
        )
    );
    assert_invariants(&cache);
}

#[test]
fn evict_one_and_into_collectors_return_removed_values() {
    let start = Instant::now();
    let later = start + Duration::from_secs(60);
    let mut cache = SieveCache::new(Limits::with_ttl(4, Duration::from_secs(30)));
    let _ = cache.insert_at("old", 1, start);
    let _ = cache.insert_at("keep", 2, later);
    let _ = cache.insert_at("drop", 3, later);

    let mut expired = Vec::new();
    let purged = cache.purge_expired_into(later, &mut expired);
    let mut retained = Vec::new();
    let pruned = cache.retain_into(|k, _| *k == "keep", &mut retained);
    let _ = cache.insert_at("hot", 4, later);
    let _ = cache.get_shared_at("hot", later);
    let evicted = cache.evict_one();
    assert_eq!(
        (
            purged.count,
            expired,
            pruned.count,
            retained,
            evicted,
            cache.len()
        ),
        (1, vec![1], 1, vec![3], Some(2), 1)
    );
    assert_invariants(&cache);
}

#[test]
fn randomized_operations_preserve_all_invariants() {
    let mut cache =
        SieveCache::new(Limits::with_bytes(32, 1024).with_opt_ttl(Some(Duration::from_secs(20))));
    let base = Instant::now();
    let mut rng = 0x51e7_cafe_1234_5678_u64;
    for step in 0..4_000_u64 {
        apply_random_step(&mut cache, &mut rng, base, step);
        assert_invariants(&cache);
    }
}

fn apply_random_step(cache: &mut SieveCache<u64, u64>, rng: &mut u64, base: Instant, step: u64) {
    let now = base + Duration::from_secs(step / 50);
    let key = next_rand(rng) % 80;
    match next_rand(rng) % 6 {
        0 | 1 => {
            let weight = usize::try_from((next_rand(rng) % 120) + 1).expect("fits");
            let admit = if next_rand(rng).is_multiple_of(4) {
                Admit::OnlyIfRoom
            } else {
                Admit::Evict
            };
            let _ = cache.insert_with(key, step, InsertOptions::with_admit(weight, admit).at(now));
        }
        2 => {
            let _ = cache.get_at(&key, now);
        }
        3 => {
            let _ = cache.peek_quiet_at(&key, now);
        }
        4 => {
            let _ = cache.remove(&key);
        }
        _ => {
            let _ = cache.retain(|k, _| *k % 7 != 0);
        }
    }
}

struct LruRef {
    cap: usize,
    order: VecDeque<u64>,
    map: HashMap<u64, u64>,
}

impl LruRef {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            order: VecDeque::new(),
            map: HashMap::new(),
        }
    }

    fn access(&mut self, key: u64) -> bool {
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| *k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key);
            return true;
        }
        if self.map.len() >= self.cap
            && let Some(old) = self.order.pop_front()
        {
            self.map.remove(&old);
        }
        self.order.push_back(key);
        self.map.insert(key, key);
        false
    }
}

struct FifoRef {
    cap: usize,
    order: VecDeque<u64>,
    map: HashMap<u64, u64>,
}

impl FifoRef {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            order: VecDeque::new(),
            map: HashMap::new(),
        }
    }

    fn access(&mut self, key: u64) -> bool {
        if self.map.contains_key(&key) {
            return true;
        }
        if self.map.len() >= self.cap
            && let Some(old) = self.order.pop_front()
        {
            self.map.remove(&old);
        }
        self.order.push_back(key);
        self.map.insert(key, key);
        false
    }
}

fn build_zipf_scan_workload() -> Vec<u64> {
    let mut trace = Vec::with_capacity(6_000);
    let mut rng = 0x9e37_79b9_7f4a_7c15_u64;
    let mut scan_key = 10_000_u64;
    for round in 0..40_u64 {
        for _ in 0..80 {
            let draw = next_rand(&mut rng) % 100;
            let key = if draw < 70 {
                next_rand(&mut rng) % 24
            } else {
                24 + (next_rand(&mut rng) % 80)
            };
            trace.push(key);
        }
        if round % 2 == 1 {
            for _ in 0..64 {
                trace.push(scan_key);
                scan_key += 1;
            }
        }
    }
    trace
}

#[test]
fn sieve_outperforms_lru_and_fifo_on_zipf_plus_oneshot_scan() {
    let cap = 64;
    let workload = build_zipf_scan_workload();
    let mut sieve = SieveCache::new(Limits::entries(cap));
    let mut lru = LruRef::new(cap);
    let mut fifo = FifoRef::new(cap);
    let (mut sieve_hits, mut lru_hits, mut fifo_hits) = (0usize, 0usize, 0usize);
    for key in workload {
        if sieve.get(&key).is_some() {
            sieve_hits += 1;
        } else {
            let _ = sieve.insert(key, key);
        }
        lru_hits += usize::from(lru.access(key));
        fifo_hits += usize::from(fifo.access(key));
    }
    assert!(
        sieve_hits > lru_hits && sieve_hits > fifo_hits,
        "expected SIEVE ({sieve_hits}) > LRU ({lru_hits}) and FIFO ({fifo_hits})"
    );
    assert_invariants(&sieve);
}

#[test]
fn get_mut_marks_visited_and_expires_stale_entries() {
    let base = Instant::now();
    let mut cache = SieveCache::new(Limits::with_ttl(2, Duration::from_secs(10)));
    let _ = cache.insert_at("a", 1usize, base);
    let _ = cache.insert_at("b", 2usize, base);
    if let Some(value) = cache.get_mut_at("a", base + Duration::from_secs(1)) {
        *value = 10;
    }
    let _ = cache.insert_at("c", 3usize, base + Duration::from_secs(2));
    assert_eq!(cache.peek_at("a", base + Duration::from_secs(2)), Some(&10));
    assert_eq!(cache.peek_at("b", base + Duration::from_secs(2)), None);
    assert_eq!(cache.get_mut_at("a", base + Duration::from_secs(10)), None);
    assert_eq!(cache.len(), 1);
    assert_invariants(&cache);
}

#[test]
fn iter_and_values_mut_visit_only_live_slots() {
    let mut cache = SieveCache::new(Limits::entries(3));
    let _ = cache.insert("a", 1usize);
    let _ = cache.insert("b", 2usize);
    let _ = cache.insert("c", 3usize);
    assert_eq!(cache.remove("b"), Some(2));
    for value in cache.values_mut() {
        *value *= 10;
    }
    let mut pairs = cache.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>();
    pairs.sort_unstable();
    assert_eq!(pairs, vec![("a", 10), ("c", 30)]);
    let mut vals = cache.values().copied().collect::<Vec<_>>();
    vals.sort_unstable();
    assert_eq!(vals, vec![10, 30]);
    assert_invariants(&cache);
}

#[test]
fn clone_preserves_sieve_visited_state_and_isolation() {
    let mut cache = SieveCache::new(Limits::entries(2));
    let _ = cache.insert("a", 1usize);
    let _ = cache.insert("b", 2usize);
    assert_eq!(cache.get("a"), Some(&1));

    let mut cloned = cache.clone();
    assert_invariants(&cloned);
    let _ = cloned.insert("c", 3usize);
    assert_eq!(cloned.peek("a"), Some(&1));
    assert_eq!(cloned.peek("b"), None);
    assert_eq!(cloned.peek("c"), Some(&3));
    assert_eq!(cache.peek("b"), Some(&2));
    assert_eq!(cache.peek("c"), None);
    assert_invariants(&cache);
    assert_invariants(&cloned);
}

#[test]
fn expired_same_key_reinsert_reports_expired_consistently() {
    let base = Instant::now();
    let limits = Limits::with_ttl(2, Duration::from_secs(10));
    let mut evicting = SieveCache::new(limits);
    let mut room_only = SieveCache::new(limits);
    let _ = evicting.insert_at("a", 1usize, base);
    let _ = room_only.insert_at("a", 1usize, base);

    let later = base + Duration::from_secs(10);
    let out_evict = evicting.insert_at("a", 2usize, later);
    let out_room = room_only.insert_with("a", 2usize, InsertOptions::only_if_room(0).at(later));
    assert_eq!(
        (
            out_evict.stored,
            out_evict.replaced,
            out_evict.evicted.expired
        ),
        (true, false, 1)
    );
    assert_eq!(
        (out_room.stored, out_room.replaced, out_room.evicted.expired),
        (true, false, 1)
    );
    assert_invariants(&evicting);
    assert_invariants(&room_only);
}

#[test]
fn zero_max_entry_bytes_reports_is_full() {
    let mut cache = SieveCache::<&str, usize>::new(Limits::entries(4).with_max_entry_bytes(0));
    assert!(cache.is_full());
    let outcome = cache.insert_with("a", 1, InsertOptions::weighted(1));
    assert!(!outcome.stored);
    assert_invariants(&cache);
}
