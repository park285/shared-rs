use std::future::poll_fn;
use std::pin::pin;

use tokio::sync::oneshot;
use tokio::task::JoinHandle;

pub async fn spawn_pending<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let (started, ready) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut future = pin!(future);
        let mut started = Some(started);
        poll_fn(|context| {
            let result = future.as_mut().poll(context);
            if let Some(signal) = started.take() {
                assert!(result.is_pending());
                signal.send(()).expect("waiting test");
            }
            result
        })
        .await
    });
    ready.await.expect("first poll reached pending");
    task
}
