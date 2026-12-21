use std::future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::flight::{FlightError, FlightOptions, SingleFlight};

#[tokio::test]
async fn last_drop_invalidates_queued_work_before_tokio_polls_the_abort() {
    let calls = SingleFlight::<_, _, AtomicUsize>::new();
    let abortable = FlightOptions::abort_when_abandoned();
    let (queued, job) = oneshot::channel();
    let (first, leader) = calls.start_with(7, abortable, |ctx| async move {
        ctx.data().store(1, Ordering::Release);
        queued.send(ctx).expect("worker ready");
        future::pending::<usize>().await
    });
    let work = job.await.expect("queued work");
    let (same, follower) = calls.start_with(7, abortable, |_| async { 0 });
    drop(leader);
    assert!(!work.is_abandoned());
    assert!(Arc::ptr_eq(&first, &same));
    drop(follower);
    assert!(work.is_abandoned());
    let (new, next) = calls.start_with(7, abortable, |ctx| async move {
        ctx.data().load(Ordering::Acquire)
    });
    assert!(!Arc::ptr_eq(&first, &new));
    assert_eq!(work.data().load(Ordering::Acquire), 1);
    assert!(!new.is_abandoned());
    assert_eq!(next.await.expect("new execution").value, 0);
}

#[tokio::test(start_paused = true)]
async fn waiter_timeout_does_not_cancel_a_later_waiters_promoted_work() {
    let calls = SingleFlight::<_, _, AtomicUsize>::new();
    let abortable = FlightOptions::abort_when_abandoned();
    let early = abortable.with_timeout(Duration::from_millis(10));
    let (release, ready) = oneshot::channel();
    let (first, leader) = calls.start_with(1, early, |ctx| async move {
        ready.await.expect("release");
        ctx.data().load(Ordering::Acquire)
    });
    let (same, follower) = calls.start_with(1, abortable, |_| async { 0 });
    same.data().store(2, Ordering::Release);
    assert_eq!(leader.await, Err(FlightError::TimedOut));
    assert!(!first.is_abandoned());
    release.send(()).expect("still wanted");
    let result = follower.await.expect("promoted work");
    assert!(result.coalesced);
    assert_eq!(result.value, 2);
}

#[tokio::test]
async fn detached_waiter_keeps_old_work_alive_without_sharing_new_context() {
    let calls = SingleFlight::<_, _, AtomicUsize>::new();
    let abortable = FlightOptions::abort_when_abandoned();
    let (release, ready) = oneshot::channel();
    let (done, completed) = oneshot::channel();
    let (old, leader) = calls.start_with(1, abortable, |ctx| async move {
        ready.await.expect("release");
        done.send(ctx.data().load(Ordering::Acquire))
            .expect("old worker");
    });
    let (same, detached) = calls.start_with(1, FlightOptions::detach(), |_| async {});
    same.data().store(1, Ordering::Release);
    drop(detached);
    drop(leader);
    calls.retain(|_| false);
    let (new, replacement) = calls.start_with(1, abortable, |_| future::pending());
    assert!(!old.is_abandoned());
    release.send(()).expect("detached worker");
    assert_eq!(completed.await.expect("result"), 1);
    let (joined, other) = calls.start_with(1, abortable, |_| async {});
    assert!(Arc::ptr_eq(&new, &joined));
    drop(replacement);
    drop(other);
    assert!(new.is_abandoned());
}
