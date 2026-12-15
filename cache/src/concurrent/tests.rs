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
    use shuttle::sync::Arc;
    use shuttle::thread;

    use super::super::ConcurrentSieveCache;
    use crate::sieve::Limits;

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
