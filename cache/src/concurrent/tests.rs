#[cfg(not(shuttle))]
mod unit_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::super::ConcurrentSieveCache;
    use crate::sieve::{InsertOptions, Limits};

    #[test]
    fn shared_reads_mark_visited_without_write_lock() {
        let cache = ConcurrentSieveCache::new(Limits::entries(3));
        for (key, value) in [("hot", 1), ("a", 2), ("b", 3)] {
            let _ = cache.insert(key, value);
        }
        let hit = cache.get_cloned("hot");
        let quiet = cache.peek_cloned("a");
        let _ = cache.insert("c", 4);
        assert_eq!(
            (hit, quiet, cache.peek_cloned("hot"), cache.peek_cloned("a")),
            (Some(1), Some(2), Some(1), None)
        );
    }

    #[test]
    fn expired_shared_read_cleans_up_entry() {
        let start = Instant::now();
        let expired = start + Duration::from_secs(60);
        let cache = ConcurrentSieveCache::new(Limits::with_ttl(4, Duration::from_secs(60)));
        let _ = cache.insert_at("k", 7, start);
        let before = cache.get_cloned_at("k", start);
        let after = cache.get_cloned_at("k", expired);
        assert_eq!((before, after, cache.len()), (Some(7), None, 0));
    }

    #[derive(Clone, Debug, Hash, PartialEq, Eq)]
    struct Fragile(u8);

    impl Drop for Fragile {
        fn drop(&mut self) {
            assert!(
                self.0 != 4 || thread::panicking(),
                "injected destructor failure"
            );
        }
    }

    #[test]
    fn interrupted_sweeps_do_not_strand_an_expired_entry_behind_a_live_tail() {
        let base = Instant::now();
        let at = |seconds| base + Duration::from_secs(seconds);
        for fail_in_key in [false, true] {
            let limits = Limits::with_ttl(5, Duration::from_secs(10)).with_max_bytes(10);
            let cache = ConcurrentSieveCache::new(limits);
            for (id, time) in [(1, 15), (2, 0), (3, 9), (4, 0), (5, 13)] {
                let (key, value) = if fail_in_key { (id, 0) } else { (id + 10, id) };
                let options = InsertOptions::weighted(2).at(at(time));
                assert!(
                    cache
                        .insert_with(Fragile(key), Fragile(value), options)
                        .stored
                );
            }
            thread::scope(|scope| {
                let sweep = scope.spawn(|| cache.purge_expired(at(10)));
                assert!(sweep.join().is_err());
            });
            assert_eq!((cache.len(), cache.bytes()), (4, 8));
            let insert = |id| {
                cache.insert_with(
                    Fragile(id),
                    Fragile(0),
                    InsertOptions::only_if_room(2).at(at(10)),
                )
            };
            assert!(insert(20).stored);
            let next = insert(21);
            assert!(next.stored);
            assert_eq!((next.evicted.expired, next.evicted.bytes), (1, 2));
            assert_eq!(cache.purge_expired(at(19)).count, 1);
            assert_eq!((cache.len(), cache.bytes()), (4, 8));
        }
    }

    #[test]
    fn interrupted_clear_leaves_the_shared_cache_empty_and_reusable() {
        let start = Instant::now();
        let end = start + Duration::from_secs(10);
        let options = InsertOptions::weighted(3).at(start);
        for (key, value) in [(4, 1), (1, 4)] {
            let cache = ConcurrentSieveCache::new(Limits::with_ttl(2, Duration::from_secs(10)));
            assert!(
                cache
                    .insert_with(Fragile(key), Fragile(value), options)
                    .stored
            );
            thread::scope(|scope| assert!(scope.spawn(|| cache.clear()).join().is_err()));
            assert_eq!((cache.len(), cache.bytes()), (0, 0));
            assert!(cache.purge_expired(end).is_empty());
            assert!(cache.insert_with(Fragile(2), Fragile(3), options).stored);
            assert_eq!(cache.purge_expired(end).bytes, 3);
        }
    }

    #[test]
    fn get_or_insert_and_try_insert_preserve_errors_and_cache_successes() {
        let cache = ConcurrentSieveCache::new(Limits::entries(4));
        let calls = AtomicUsize::new(0);
        let failed: Result<usize, &str> = cache.get_or_try_insert_with("k", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("boom")
        });
        let first = cache.get_or_insert_with("k", || {
            calls.fetch_add(1, Ordering::SeqCst);
            42
        });
        let second = cache.get_or_insert_with("k", || {
            calls.fetch_add(1, Ordering::SeqCst);
            99
        });
        assert_eq!(
            (
                failed,
                first,
                second,
                calls.load(Ordering::SeqCst),
                cache.len()
            ),
            (Err("boom"), 42, 42, 2, 1)
        );
    }

    fn run_worker(cache: &ConcurrentSieveCache<usize, usize>, worker: usize) {
        for step in 0..200_usize {
            let key = (worker * 17 + step) % 64;
            if step % 3 == 0 {
                let _ = cache.insert_with(key, step, InsertOptions::weighted(32));
            } else {
                let _ = cache.get_cloned(&key);
            }
        }
    }

    #[test]
    fn multithreaded_reads_and_writes_stay_within_bounds() {
        let cache = Arc::new(ConcurrentSieveCache::new(Limits::with_bytes(32, 1024)));
        let mut handles = Vec::with_capacity(8);
        for worker in 0..8_usize {
            let cache = Arc::clone(&cache);
            handles.push(thread::spawn(move || run_worker(&cache, worker)));
        }
        for handle in handles {
            handle.join().expect("worker");
        }
        assert!(cache.len() <= 32 && cache.bytes() <= 1024);
    }

    #[test]
    fn initialization_rechecks_the_winner_before_weighing() {
        let cache = ConcurrentSieveCache::new(Limits::with_bytes(1, 5));
        let result = cache.get_or_insert_weighted(
            "key",
            |_| panic!("a losing value must not be weighed"),
            || {
                assert!(
                    cache
                        .insert_with("key", "first", InsertOptions::weighted(5))
                        .stored
                );
                "other"
            },
        );
        assert_eq!((result, cache.bytes()), ("first", 5));
        let rejected = cache.get_or_insert_weighted("other", |v| v.len(), || "oversize");
        assert_eq!(rejected, "oversize");
        assert_eq!(cache.get_cloned("key"), Some("first"));
        assert!(!cache.contains_key("other"));
    }

    #[test]
    fn weighted_get_or_insert_and_with_read_and_debug_work_without_deadlock() {
        let cache = ConcurrentSieveCache::new(Limits::with_bytes(4, 16));
        let first = cache.get_or_insert_weighted(
            "a".to_owned(),
            |value: &Vec<u8>| value.len(),
            || vec![1; 6],
        );
        let second = cache.get_or_try_insert_weighted(
            "b".to_owned(),
            |value: &Vec<u8>| value.len(),
            || Ok::<_, &str>(vec![2; 4]),
        );
        let (entries, bytes) = cache.with_read(|inner| (inner.len(), inner.bytes()));
        let locked_debug = cache.with_write(|_| format!("{cache:?}"));
        assert_eq!(
            (first.len(), second.map(|v| v.len()), entries, bytes),
            (6, Ok(4), 2, 10)
        );
        assert!(locked_debug.contains("<locked>"));
    }
}

#[cfg(shuttle)]
mod shuttle_tests {
    use std::time::{Duration, Instant};

    use shuttle::sync::Arc;
    use shuttle::thread;

    use super::super::ConcurrentSieveCache;
    use crate::sieve::{InsertOptions, Limits};

    #[test]
    fn shuttle_mixed_expiry_and_replacement_account_for_each_old_entry_once() {
        shuttle::check_random(
            || {
                let base = Instant::now();
                let at = |seconds| base + Duration::from_secs(seconds);
                let cache = Arc::new(ConcurrentSieveCache::new(Limits::with_ttl(
                    5,
                    Duration::from_secs(10),
                )));
                for (key, time) in [(1, 20), (2, 0), (3, 7), (4, 0), (5, 12)] {
                    assert!(
                        cache
                            .insert_with(key, key, InsertOptions::weighted(2).at(at(time)))
                            .stored
                    );
                }
                let end = at(10);
                let sweep = thread::spawn({
                    let cache = Arc::clone(&cache);
                    move || cache.purge_expired(end)
                });
                let fresh = cache.insert_with(2, 22, InsertOptions::weighted(3).at(end));
                let removed = sweep.join().expect("sweep");
                assert!(fresh.stored && !fresh.replaced);
                assert_eq!(removed.count + fresh.evicted.expired, 2);
                assert_eq!(removed.bytes + fresh.evicted.bytes, 4);
                assert_eq!((cache.len(), cache.bytes()), (4, 9));
                assert_eq!(cache.get_cloned_at(&2, end), Some(22));
                assert_eq!(cache.purge_expired(at(17)).count, 1);
            },
            200,
        );
    }

    #[test]
    fn shuttle_concurrent_sieve_reads_and_inserts_stay_bounded() {
        shuttle::check_random(
            || {
                let cache = Arc::new(ConcurrentSieveCache::new(Limits::entries(2)));
                let _ = cache.insert(0_u8, 10_u8);
                let reader = thread::spawn({
                    let cache = Arc::clone(&cache);
                    move || cache.get_cloned(&0)
                });
                let writer = thread::spawn({
                    let cache = Arc::clone(&cache);
                    move || {
                        let _ = cache.insert(1, 20);
                        let _ = cache.insert(2, 30);
                    }
                });
                let _ = reader.join().expect("reader");
                writer.join().expect("writer");
                assert!(cache.len() <= 2);
            },
            200,
        );
    }
}
