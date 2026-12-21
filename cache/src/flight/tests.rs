#[cfg(all(feature = "tokio", not(shuttle)))]
mod context;

#[cfg(not(shuttle))]
mod sync_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, mpsc};
    use std::thread;
    use std::time::Duration;

    use super::super::{FlightError, FlightOutcome, SyncFlight};

    type RunResult = Result<FlightOutcome<usize>, FlightError>;
    type SyncHandle = thread::JoinHandle<RunResult>;
    type GenSyncFlight = Arc<SyncFlight<(u64, usize), usize>>;

    fn wait_for_followers(waiting: &mpsc::Receiver<()>, count: usize) {
        for _ in 0..count {
            waiting
                .recv_timeout(Duration::from_secs(5))
                .expect("follower joined");
        }
    }

    fn run_gated_leader(
        flight: Arc<SyncFlight<String, usize>>,
        runs: Arc<AtomicUsize>,
        entered: Arc<Barrier>,
        release: Arc<Barrier>,
    ) -> SyncHandle {
        thread::spawn(move || {
            flight.run("k".to_owned(), || {
                runs.fetch_add(1, Ordering::SeqCst);
                entered.wait();
                release.wait();
                42
            })
        })
    }

    fn run_follower(flight: Arc<SyncFlight<String, usize>>, runs: Arc<AtomicUsize>) -> SyncHandle {
        thread::spawn(move || {
            flight.run("k".to_owned(), || {
                runs.fetch_add(1, Ordering::SeqCst);
                99
            })
        })
    }

    fn run_panicking_leader(
        flight: Arc<SyncFlight<String, usize>>,
        entered: Arc<Barrier>,
        release: Arc<Barrier>,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let _ = flight.run("boom".to_owned(), || {
                entered.wait();
                release.wait();
                panic!("injected leader panic");
            });
        })
    }

    fn run_generation_leader(
        flight: GenSyncFlight,
        value: usize,
        entered: Arc<Barrier>,
        release: Arc<Barrier>,
    ) -> SyncHandle {
        thread::spawn(move || {
            flight.run((1, 0), || {
                entered.wait();
                release.wait();
                value
            })
        })
    }

    fn join_generation_follower(flight: &GenSyncFlight, runs: &Arc<AtomicUsize>) -> SyncHandle {
        let waiting = flight.observe_waiters(&(1, 0));
        let follower = thread::spawn({
            let (flight, runs) = (Arc::clone(flight), Arc::clone(runs));
            move || flight.run((1, 0), || runs.fetch_add(1, Ordering::SeqCst))
        });
        wait_for_followers(&waiting, 1);
        follower
    }

    fn joined(handle: SyncHandle) -> (usize, bool) {
        let out = handle.join().expect("joined").expect("ok");
        (out.value, out.coalesced)
    }

    fn gate() -> (Arc<Barrier>, Arc<Barrier>) {
        (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)))
    }

    #[test]
    fn sync_flight_coalesces_concurrent_callers() {
        let flight = Arc::new(SyncFlight::<String, usize>::new());
        let runs = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));

        let leader = run_gated_leader(
            Arc::clone(&flight),
            Arc::clone(&runs),
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        entered.wait();

        let waiting = flight.observe_waiters(&"k".to_owned());
        let mut followers = Vec::with_capacity(4);
        for _ in 0..4 {
            followers.push(run_follower(Arc::clone(&flight), Arc::clone(&runs)));
        }
        wait_for_followers(&waiting, followers.len());
        release.wait();

        let leader_out = leader.join().expect("leader").expect("ok");
        let follower_outs: Vec<_> = followers
            .into_iter()
            .map(|handle| {
                let out = handle.join().expect("follower").expect("ok");
                (out.value, out.coalesced)
            })
            .collect();
        assert_eq!(
            (
                leader_out.value,
                leader_out.coalesced,
                follower_outs,
                runs.load(Ordering::SeqCst),
                flight.is_empty(),
            ),
            (42, false, vec![(42, true); 4], 1, true)
        );
    }

    #[test]
    fn sync_flight_recovers_from_leader_panic_without_deadlock() {
        let flight = Arc::new(SyncFlight::<String, usize>::new());
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));

        let leader = run_panicking_leader(
            Arc::clone(&flight),
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        entered.wait();

        let waiting = flight.observe_waiters(&"boom".to_owned());
        let follower = thread::spawn({
            let flight = Arc::clone(&flight);
            move || flight.run("boom".to_owned(), || 7)
        });
        wait_for_followers(&waiting, 1);
        release.wait();

        let panicked = leader.join().is_err();
        let follower_res = follower.join().expect("follower");
        let empty = flight.is_empty();
        let recovered = flight.run("boom".to_owned(), || 99).expect("recovered");
        assert_eq!(
            (
                panicked,
                follower_res,
                empty,
                recovered.value,
                recovered.coalesced
            ),
            (true, Err(FlightError::Panicked), true, 99, false)
        );
    }

    struct PanicOnClone;

    impl Clone for PanicOnClone {
        fn clone(&self) -> Self {
            panic!("clone boom");
        }
    }

    type ClonePanicHandle = thread::JoinHandle<Result<FlightOutcome<PanicOnClone>, FlightError>>;

    fn run_clone_panic_leader(
        flight: Arc<SyncFlight<String, PanicOnClone>>,
        entered: Arc<Barrier>,
        release: Arc<Barrier>,
    ) -> ClonePanicHandle {
        thread::spawn(move || {
            flight.run("k".to_owned(), || {
                entered.wait();
                release.wait();
                PanicOnClone
            })
        })
    }

    #[test]
    fn sync_flight_clone_panic_wakes_followers_instead_of_deadlocking() {
        let flight = Arc::new(SyncFlight::<String, PanicOnClone>::new());
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let leader = run_clone_panic_leader(
            Arc::clone(&flight),
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        entered.wait();
        let waiting = flight.observe_waiters(&"k".to_owned());
        let follower = thread::spawn({
            let flight = Arc::clone(&flight);
            move || flight.run("k".to_owned(), || PanicOnClone)
        });
        wait_for_followers(&waiting, 1);
        release.wait();
        let leader_panicked = leader.join().is_err();
        let follower_err = follower.join().expect("follower").err();
        assert_eq!(
            (leader_panicked, follower_err, flight.is_empty()),
            (true, Some(FlightError::Panicked), true)
        );
    }

    #[test]
    fn sync_flight_retain_detaches_old_generation() {
        let flight = Arc::new(SyncFlight::<(u64, usize), usize>::new());
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let leader = run_generation_leader(
            Arc::clone(&flight),
            10,
            Arc::clone(&entered),
            Arc::clone(&release),
        );
        entered.wait();
        let len_before = flight.len();
        flight.retain(|(generation, _)| *generation != 1);
        let empty_after_retain = flight.is_empty();
        let fresh = flight.run((1, 0), || 20).expect("fresh");
        release.wait();
        let old = leader.join().expect("old").expect("ok");
        assert_eq!(
            (
                len_before,
                empty_after_retain,
                fresh.value,
                fresh.coalesced,
                old.value,
                flight.is_empty(),
            ),
            (1, true, 20, false, 10, true)
        );
    }

    #[test]
    fn sync_flight_detached_call_keeps_the_next_call_for_its_key() {
        let flight: GenSyncFlight = Arc::new(SyncFlight::new());
        let runs = Arc::new(AtomicUsize::new(0));
        let (a_entered, a_release) = gate();
        let a = run_generation_leader(
            Arc::clone(&flight),
            10,
            Arc::clone(&a_entered),
            Arc::clone(&a_release),
        );
        a_entered.wait();
        let a_follower = join_generation_follower(&flight, &runs);
        flight.retain(|(generation, _)| *generation != 1);
        let detached = flight.is_empty();
        let (b_entered, b_release) = gate();
        let b = run_generation_leader(
            Arc::clone(&flight),
            20,
            Arc::clone(&b_entered),
            Arc::clone(&b_release),
        );
        b_entered.wait();
        a_release.wait();
        let first = (joined(a), joined(a_follower), flight.len());
        let c = join_generation_follower(&flight, &runs);
        b_release.wait();
        assert_eq!(
            (
                detached,
                first,
                joined(b),
                joined(c),
                runs.load(Ordering::SeqCst),
                flight.is_empty()
            ),
            (
                true,
                ((10, false), (10, true), 1),
                (20, false),
                (20, true),
                0,
                true
            )
        );
    }
}

#[cfg(shuttle)]
mod shuttle_tests {
    use shuttle::sync::Arc;
    use shuttle::sync::atomic::{AtomicUsize, Ordering};
    use shuttle::thread;

    use super::super::{FlightError, FlightOutcome, SyncFlight};

    fn spawn_worker(
        flight: Arc<SyncFlight<u8, usize>>,
        calls: Arc<AtomicUsize>,
    ) -> thread::JoinHandle<FlightOutcome<usize>> {
        thread::spawn(move || {
            flight
                .run(1, || calls.fetch_add(1, Ordering::SeqCst) + 1)
                .expect("ok")
        })
    }

    #[test]
    fn shuttle_sync_flight_coalesces_and_cleans_up() {
        shuttle::check_random(
            || {
                let flight = Arc::new(SyncFlight::<u8, usize>::new());
                let calls = Arc::new(AtomicUsize::new(0));
                let handles: Vec<_> = (0..3)
                    .map(|_| spawn_worker(Arc::clone(&flight), Arc::clone(&calls)))
                    .collect();
                let outcomes: Vec<_> = handles
                    .into_iter()
                    .map(|handle| handle.join().expect("join"))
                    .collect();
                let leaders = outcomes.iter().filter(|out| !out.coalesced).count();
                assert!((1..=3).contains(&leaders));
                assert_eq!(calls.load(Ordering::SeqCst), leaders);
                assert!(flight.is_empty());
            },
            200,
        );
    }

    #[test]
    fn shuttle_sync_flight_panic_never_deadlocks_followers() {
        shuttle::check_random(
            || {
                let flight = Arc::new(SyncFlight::<u8, usize>::new());
                let first = thread::spawn({
                    let flight = Arc::clone(&flight);
                    move || {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let _ = flight.run(1, || panic!("boom"));
                        }));
                    }
                });
                let second = thread::spawn({
                    let flight = Arc::clone(&flight);
                    move || flight.run(1, || 7)
                });
                first.join().expect("first");
                let second_result = second.join().expect("second");
                assert!(
                    matches!(&second_result, Ok(out) if out.value == 7)
                        || second_result == Err(FlightError::Panicked)
                );
                assert!(flight.is_empty());
            },
            150,
        );
    }
}

#[cfg(all(feature = "tokio", not(shuttle)))]
mod async_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use tokio::sync::{Notify, oneshot};
    use tokio::time::Instant;

    use super::super::{CancelPolicy, FlightError, FlightOptions, FlightOutcome, SingleFlight};

    use crate::tests::spawn_pending;

    async fn run_gated_async(
        flight: Arc<SingleFlight<String, usize>>,
        runs: Arc<AtomicUsize>,
        started: Arc<Notify>,
        release: Arc<Notify>,
    ) -> Result<FlightOutcome<usize>, FlightError> {
        flight
            .run("k".to_owned(), FlightOptions::detach(), || async move {
                runs.fetch_add(1, Ordering::SeqCst);
                started.notify_one();
                release.notified().await;
                77
            })
            .await
    }

    async fn run_follower_async(
        flight: Arc<SingleFlight<String, usize>>,
        runs: Arc<AtomicUsize>,
    ) -> Result<FlightOutcome<usize>, FlightError> {
        flight
            .run("k".to_owned(), FlightOptions::detach(), || async move {
                runs.fetch_add(1, Ordering::SeqCst);
                88
            })
            .await
    }

    async fn run_abortable_async(
        flight: Arc<SingleFlight<String, usize>>,
        started: Arc<Notify>,
        release: Arc<Notify>,
        active: oneshot::Sender<()>,
    ) -> Result<FlightOutcome<usize>, FlightError> {
        flight
            .run(
                "cal".to_owned(),
                FlightOptions::abort_when_abandoned(),
                || async move {
                    let _active = active;
                    started.notify_one();
                    release.notified().await;
                    11
                },
            )
            .await
    }

    async fn run_timeout_leader(
        flight: Arc<SingleFlight<String, usize>>,
        started: Arc<Notify>,
        release: Arc<Notify>,
        completed: Arc<AtomicBool>,
    ) -> Result<FlightOutcome<usize>, FlightError> {
        flight
            .run(
                "thumb".to_owned(),
                FlightOptions::detach().with_timeout(Duration::from_millis(25)),
                || async move {
                    started.notify_one();
                    release.notified().await;
                    completed.store(true, Ordering::SeqCst);
                    55
                },
            )
            .await
    }

    async fn run_stress_worker(flight: Arc<SingleFlight<usize, usize>>, worker: usize) -> usize {
        let key = worker % 4;
        let cancel = if worker.is_multiple_of(2) {
            CancelPolicy::AbortWhenAbandoned
        } else {
            CancelPolicy::DetachOnCancel
        };
        let options = FlightOptions {
            cancel,
            wait_limit: None,
        };
        flight
            .run(key, options, move || async move {
                tokio::task::yield_now().await;
                key
            })
            .await
            .expect("ok")
            .value
    }

    #[tokio::test]
    async fn single_flight_coalesces_concurrent_requests() {
        let flight = Arc::new(SingleFlight::<String, usize>::new());
        let runs = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());

        let leader = tokio::spawn(run_gated_async(
            Arc::clone(&flight),
            Arc::clone(&runs),
            Arc::clone(&started),
            Arc::clone(&release),
        ));
        started.notified().await;

        let mut followers = Vec::with_capacity(4);
        for _ in 0..4 {
            let follower = run_follower_async(Arc::clone(&flight), Arc::clone(&runs));
            followers.push(spawn_pending(follower).await);
        }
        release.notify_one();

        let leader_out = leader.await.expect("leader").expect("ok");
        let mut follower_outs = Vec::with_capacity(4);
        for task in followers {
            let out = task.await.expect("follower").expect("ok");
            follower_outs.push((out.value, out.coalesced));
        }
        assert_eq!(
            (
                leader_out.value,
                leader_out.coalesced,
                follower_outs,
                runs.load(Ordering::SeqCst),
                flight.is_empty(),
            ),
            (77, false, vec![(77, true); 4], 1, true)
        );
    }

    #[tokio::test]
    async fn abort_when_abandoned_aborts_only_after_last_waiter_drops() {
        let flight = Arc::new(SingleFlight::<String, usize>::new());
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (active, mut dropped) = oneshot::channel();

        let first = tokio::spawn(run_abortable_async(
            Arc::clone(&flight),
            Arc::clone(&started),
            Arc::clone(&release),
            active,
        ));
        started.notified().await;

        let second = spawn_pending(join_abortable(Arc::clone(&flight))).await;
        first.abort();
        assert!(first.await.expect_err("cancelled").is_cancelled());
        assert_eq!(flight.len(), 1);
        assert_eq!(dropped.try_recv(), Err(oneshot::error::TryRecvError::Empty));

        second.abort();
        assert!(second.await.expect_err("cancelled").is_cancelled());
        wait_for_drop(dropped).await;
        assert!(flight.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn detach_on_cancel_keeps_task_alive_after_waiter_timeout() {
        let flight = Arc::new(SingleFlight::<String, usize>::new());
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let completed = Arc::new(AtomicBool::new(false));

        let timed_out = tokio::spawn(run_timeout_leader(
            Arc::clone(&flight),
            Arc::clone(&started),
            Arc::clone(&release),
            Arc::clone(&completed),
        ));
        started.notified().await;

        let follower = spawn_pending(join_detached_with_deadline(Arc::clone(&flight))).await;

        let timeout_res = timed_out.await.expect("join");
        let inflight_after_timeout = !flight.is_empty();
        release.notify_one();
        let follower_out = follower.await.expect("follower").expect("ok");
        assert_eq!(
            (
                timeout_res,
                inflight_after_timeout,
                follower_out.value,
                follower_out.coalesced,
                completed.load(Ordering::SeqCst),
                flight.is_empty(),
            ),
            (Err(FlightError::TimedOut), true, 55, true, true, true)
        );
    }

    #[tokio::test]
    async fn single_flight_recovers_after_task_panic_and_setup_panic() {
        let flight = Arc::new(SingleFlight::<String, usize>::new());
        let panicked = flight
            .run("p".to_owned(), FlightOptions::detach(), || async {
                panic!("async task panic");
            })
            .await;
        let empty_after_task = flight.is_empty();

        let setup_flight = Arc::clone(&flight);
        let setup_task = tokio::spawn(async move {
            setup_flight
                .run("p2".to_owned(), FlightOptions::detach(), panic_during_setup)
                .await
        });
        let setup_panicked = setup_task.await.is_err();
        let ok = flight
            .run("p".to_owned(), FlightOptions::detach(), || async { 123 })
            .await
            .expect("recovered");
        assert_eq!(
            (
                panicked,
                empty_after_task,
                setup_panicked,
                flight.is_empty(),
                ok.value,
                ok.coalesced,
            ),
            (Err(FlightError::Panicked), true, true, true, 123, false)
        );
    }

    async fn join_abortable(
        flight: Arc<SingleFlight<String, usize>>,
    ) -> Result<FlightOutcome<usize>, FlightError> {
        flight
            .run(
                "cal".to_owned(),
                FlightOptions::abort_when_abandoned(),
                || async { 99 },
            )
            .await
    }

    async fn join_detached_with_deadline(
        flight: Arc<SingleFlight<String, usize>>,
    ) -> Result<FlightOutcome<usize>, FlightError> {
        flight
            .run(
                "thumb".to_owned(),
                FlightOptions::detach().with_deadline(Instant::now() + Duration::from_secs(2)),
                || async { 99 },
            )
            .await
    }

    fn panic_during_setup() -> std::future::Ready<usize> {
        panic!("sync setup panic");
    }

    type GenAsyncFlight = Arc<SingleFlight<(u64, usize), usize>>;

    async fn run_generation_async(
        flight: GenAsyncFlight,
        value: usize,
        started: Arc<Notify>,
        release: Arc<Notify>,
    ) -> Result<FlightOutcome<usize>, FlightError> {
        flight
            .run((1, 0), FlightOptions::detach(), || async move {
                started.notify_one();
                release.notified().await;
                value
            })
            .await
    }

    async fn run_generation_follower_async(
        flight: GenAsyncFlight,
        runs: Arc<AtomicUsize>,
    ) -> Result<FlightOutcome<usize>, FlightError> {
        flight
            .run((1, 0), FlightOptions::detach(), || async move {
                runs.fetch_add(1, Ordering::SeqCst)
            })
            .await
    }

    type GenerationTask = tokio::task::JoinHandle<Result<FlightOutcome<usize>, FlightError>>;

    async fn start_generation(
        flight: &GenAsyncFlight,
        value: usize,
    ) -> (GenerationTask, Arc<Notify>) {
        let (started, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let task = tokio::spawn(run_generation_async(
            Arc::clone(flight),
            value,
            Arc::clone(&started),
            Arc::clone(&release),
        ));
        started.notified().await;
        (task, release)
    }

    async fn join_generation(flight: &GenAsyncFlight, runs: &Arc<AtomicUsize>) -> GenerationTask {
        spawn_pending(run_generation_follower_async(
            Arc::clone(flight),
            Arc::clone(runs),
        ))
        .await
    }

    async fn generation_outcome(task: GenerationTask) -> (usize, bool) {
        let out = task.await.expect("joined").expect("ok");
        (out.value, out.coalesced)
    }

    #[tokio::test]
    async fn single_flight_retain_detaches_old_generation() {
        let flight = Arc::new(SingleFlight::<(u64, usize), usize>::new());
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());

        let old = tokio::spawn(run_generation_async(
            Arc::clone(&flight),
            10,
            Arc::clone(&started),
            Arc::clone(&release),
        ));
        started.notified().await;
        flight.retain(|(generation, _)| *generation != 1);
        let empty_after_retain = flight.is_empty();

        let fresh = flight
            .run((1, 0), FlightOptions::detach(), || async { 20 })
            .await
            .expect("fresh");
        release.notify_one();
        let old_val = old.await.expect("old").expect("ok").value;
        assert_eq!(
            (
                empty_after_retain,
                fresh.value,
                fresh.coalesced,
                old_val,
                flight.is_empty()
            ),
            (true, 20, false, 10, true)
        );
    }

    #[tokio::test]
    async fn single_flight_detached_call_keeps_the_next_call_for_its_key() {
        let flight: GenAsyncFlight = Arc::new(SingleFlight::new());
        let runs = Arc::new(AtomicUsize::new(0));
        let (a, a_release) = start_generation(&flight, 10).await;
        let a_follower = join_generation(&flight, &runs).await;
        flight.retain(|(generation, _)| *generation != 1);
        let detached = flight.is_empty();
        let (b, b_release) = start_generation(&flight, 20).await;
        a_release.notify_one();
        let a_results = (
            generation_outcome(a).await,
            generation_outcome(a_follower).await,
        );
        let b_kept = flight.len();
        let c = join_generation(&flight, &runs).await;
        b_release.notify_one();
        let b_results = (generation_outcome(b).await, generation_outcome(c).await);
        assert_eq!(
            (
                detached,
                a_results,
                b_kept,
                b_results,
                runs.load(Ordering::SeqCst),
                flight.is_empty()
            ),
            (
                true,
                ((10, false), (10, true)),
                1,
                ((20, false), (20, true)),
                0,
                true
            )
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn single_flight_concurrent_stress_leaves_no_leaked_entries() {
        let flight = Arc::new(SingleFlight::<usize, usize>::new());
        let tasks: Vec<_> = (0..32_usize)
            .map(|worker| tokio::spawn(run_stress_worker(Arc::clone(&flight), worker)))
            .collect();
        for (worker, task) in tasks.into_iter().enumerate() {
            assert_eq!(task.await.expect("join"), worker % 4);
        }
        assert!(flight.is_empty());
    }

    async fn wait_for_drop(dropped: oneshot::Receiver<()>) {
        tokio::time::timeout(Duration::from_secs(5), dropped)
            .await
            .expect("abandoned task was dropped")
            .expect_err("task dropped its sender");
    }

    async fn run_pending_abortable(
        flight: GenAsyncFlight,
        started: Arc<Notify>,
        active: oneshot::Sender<()>,
    ) -> Result<FlightOutcome<usize>, FlightError> {
        flight
            .run(
                (1, 0),
                FlightOptions::abort_when_abandoned(),
                || async move {
                    let _active = active;
                    started.notify_one();
                    std::future::pending::<usize>().await
                },
            )
            .await
    }

    #[tokio::test]
    async fn retain_preserves_abort_when_abandoned_for_existing_waiters() {
        let flight = Arc::new(SingleFlight::<(u64, usize), usize>::new());
        let started = Arc::new(Notify::new());
        let (active, dropped) = oneshot::channel();

        let waiter = tokio::spawn(run_pending_abortable(
            Arc::clone(&flight),
            Arc::clone(&started),
            active,
        ));
        started.notified().await;
        flight.retain(|(generation, _)| *generation != 1);
        assert!(flight.is_empty());

        waiter.abort();
        assert!(waiter.await.expect_err("cancelled").is_cancelled());
        wait_for_drop(dropped).await;
    }
}
