#[cfg(not(shuttle))]
mod unit_tests {
    use super::super::{COMMIT_STRIPES, Commit, Generations, stripe};

    #[test]
    fn scope_and_global_advances_mark_older_generations_stale() {
        let generations = Generations::<String>::new();
        let scope = "UC1".to_owned();
        let other = "UC2".to_owned();
        let g0 = generations.current(&scope);
        let g1 = generations.advance_scope(scope.clone());
        let before_all = (
            g0,
            generations.is_stale(&scope, g0),
            generations.is_stale(&scope, g1),
            generations.current(&other),
        );
        let all = generations.advance_all();
        assert_eq!(
            (
                before_all,
                generations.is_stale(&scope, g1),
                generations.is_stale(&other, 0),
                generations.current(&other),
            ),
            ((0, true, false, 0), true, true, all)
        );
    }

    #[test]
    fn try_reserve_rejects_older_generation_and_content_version() {
        let generations = Generations::<String>::new();
        let scope = "UC1".to_owned();
        let g0 = generations.current(&scope);
        let first = generations.try_reserve(&Commit {
            scope: &scope,
            shared_key: "key:1",
            generation: g0,
            content_version: 200,
        });
        let older_version = generations.try_reserve(&Commit {
            scope: &scope,
            shared_key: "key:1",
            generation: g0,
            content_version: 100,
        });
        let g1 = generations.advance_scope(scope.clone());
        let stale_gen = generations.try_reserve(&Commit {
            scope: &scope,
            shared_key: "key:1",
            generation: g0,
            content_version: 300,
        });
        let fresh_gen = generations.try_reserve(&Commit {
            scope: &scope,
            shared_key: "key:1",
            generation: g1,
            content_version: 50,
        });
        assert_eq!(
            [first, older_version, stale_gen, fresh_gen],
            [true, false, false, true]
        );
    }

    #[test]
    fn written_capacity_uses_sieve_without_full_clear_cliff() {
        let generations = Generations::<String>::with_written_capacity(4);
        let scope = "UC1".to_owned();
        let _ = generations.try_reserve(&Commit {
            scope: &scope,
            shared_key: "hot",
            generation: 0,
            content_version: 100,
        });
        let _ = generations.try_reserve(&Commit {
            scope: &scope,
            shared_key: "hot",
            generation: 0,
            content_version: 100,
        });
        for index in 0..8 {
            let cold = format!("cold:{index}");
            let admitted = generations.try_reserve(&Commit {
                scope: &scope,
                shared_key: &cold,
                generation: 0,
                content_version: 1,
            });
            let rejected = !generations.try_reserve(&Commit {
                scope: &scope,
                shared_key: "hot",
                generation: 0,
                content_version: 50,
            });
            assert_eq!((admitted, rejected), (true, true));
        }
        assert_eq!(generations.written_len(), 4);
    }

    #[test]
    fn commit_stripes_match_fnv1a_vectors() {
        assert_eq!(
            (
                COMMIT_STRIPES,
                stripe(""),
                stripe("bot:calendar:album:v9:2026-03:birthday:prism-daylight"),
                stripe("bot:schedule:card:v6:42:3x4:classic:"),
            ),
            (64, 37, 5, 18)
        );
    }
    #[test]
    fn zero_written_capacity_clamps_to_at_least_one_and_preserves_hot_key() {
        let clamped = Generations::<String>::with_written_capacity(0);
        let scope = "UC1".to_owned();
        assert!(clamped.try_reserve(&Commit {
            scope: &scope,
            shared_key: "only",
            generation: 0,
            content_version: 10,
        }));
        assert!(!clamped.try_reserve(&Commit {
            scope: &scope,
            shared_key: "only",
            generation: 0,
            content_version: 5,
        }));

        let gens = Generations::<String>::with_written_capacity(4);
        assert!(gens.try_reserve(&Commit {
            scope: &scope,
            shared_key: "hot",
            generation: 0,
            content_version: 10,
        }));
        assert!(gens.try_reserve(&Commit {
            scope: &scope,
            shared_key: "hot",
            generation: 0,
            content_version: 20,
        }));
        for idx in 0..4_usize {
            let cold = format!("cold:{idx}");
            assert!(gens.try_reserve(&Commit {
                scope: &scope,
                shared_key: &cold,
                generation: 0,
                content_version: 1,
            }));
        }
        assert!(!gens.try_reserve(&Commit {
            scope: &scope,
            shared_key: "hot",
            generation: 0,
            content_version: 15,
        }));
    }
}

#[cfg(all(feature = "tokio", not(shuttle)))]
mod async_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use tokio::sync::Notify;

    use super::super::{Commit, Generations};

    struct CommitProbe {
        started: Arc<Notify>,
        release: Arc<Notify>,
        in_flight: Arc<AtomicUsize>,
        max_concurrent: Arc<AtomicUsize>,
    }

    async fn run_first_commit(generations: Arc<Generations<String>>, probe: CommitProbe) -> bool {
        let scope = "UC1".to_owned();
        let req = Commit {
            scope: &scope,
            shared_key: "key:shared",
            generation: 0,
            content_version: 10,
        };
        generations
            .commit(req, || async move {
                let active = probe.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                probe.max_concurrent.fetch_max(active, Ordering::SeqCst);
                probe.started.notify_one();
                probe.release.notified().await;
                probe.in_flight.fetch_sub(1, Ordering::SeqCst);
            })
            .await
    }

    async fn run_stale_commit(
        generations: Arc<Generations<String>>,
        stale_ran: Arc<AtomicBool>,
    ) -> bool {
        let scope = "UC1".to_owned();
        let req = Commit {
            scope: &scope,
            shared_key: "key:shared",
            generation: 0,
            content_version: 5,
        };
        generations
            .commit(req, || async move {
                stale_ran.store(true, Ordering::SeqCst);
            })
            .await
    }

    #[tokio::test]
    async fn commit_serializes_same_key_and_skips_stale_writer() {
        let generations = Arc::new(Generations::<String>::new());
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));
        let stale_ran = Arc::new(AtomicBool::new(false));

        let first = tokio::spawn(run_first_commit(
            Arc::clone(&generations),
            CommitProbe {
                started: Arc::clone(&started),
                release: Arc::clone(&release),
                in_flight: Arc::clone(&in_flight),
                max_concurrent: Arc::clone(&max_concurrent),
            },
        ));
        started.notified().await;

        let second = tokio::spawn(run_stale_commit(
            Arc::clone(&generations),
            Arc::clone(&stale_ran),
        ));
        tokio::time::sleep(Duration::from_millis(15)).await;
        release.notify_waiters();

        assert_eq!(
            (
                first.await.expect("first"),
                second.await.expect("second"),
                stale_ran.load(Ordering::SeqCst),
                max_concurrent.load(Ordering::SeqCst),
            ),
            (true, false, false, 1)
        );
    }

    async fn run_pending_commit(
        generations: Arc<Generations<String>>,
        started: Arc<Notify>,
    ) -> bool {
        let scope = "UC1".to_owned();
        let req = Commit {
            scope: &scope,
            shared_key: "key:cancel",
            generation: 0,
            content_version: 100,
        };
        generations
            .commit(req, || async move {
                started.notify_one();
                std::future::pending::<()>().await;
            })
            .await
    }

    #[tokio::test]
    async fn cancelled_commit_does_not_pollute_written_watermark() {
        let generations = Arc::new(Generations::<String>::new());
        let started = Arc::new(Notify::new());
        let cancelled = tokio::spawn(run_pending_commit(
            Arc::clone(&generations),
            Arc::clone(&started),
        ));
        started.notified().await;
        cancelled.abort();
        let _ = cancelled.await;

        let scope = "UC1".to_owned();
        let lower_version = Commit {
            scope: &scope,
            shared_key: "key:cancel",
            generation: 0,
            content_version: 50,
        };
        assert!(generations.commit(lower_version, || async {}).await);
    }
}

#[cfg(shuttle)]
mod shuttle_tests {
    use shuttle::sync::Arc;
    use shuttle::thread;

    use super::super::{Commit, Generations};

    #[test]
    fn shuttle_generations_concurrent_advance_and_reserve() {
        shuttle::check_random(
            || {
                let generations = Arc::new(Generations::<u8>::with_written_capacity(4));
                let advancer = thread::spawn({
                    let generations = Arc::clone(&generations);
                    move || generations.advance_scope(1)
                });
                let reserver = thread::spawn({
                    let generations = Arc::clone(&generations);
                    move || {
                        generations.try_reserve(&Commit {
                            scope: &1,
                            shared_key: "k",
                            generation: 0,
                            content_version: 1,
                        })
                    }
                });
                let next = advancer.join().expect("advancer");
                let _ = reserver.join().expect("reserver");
                assert_eq!(next, 1);
                assert!(generations.is_stale(&1, 0));
                assert!(generations.try_reserve(&Commit {
                    scope: &1,
                    shared_key: "k",
                    generation: next,
                    content_version: 0,
                }));
            },
            200,
        );
    }
}
