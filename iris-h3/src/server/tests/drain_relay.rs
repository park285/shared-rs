use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use http::StatusCode;
use tokio::net::UdpSocket;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::{Drained, post, reply, start_draining};
use crate::Error;
use crate::testing::{client, pair};

struct Relay {
    address: SocketAddr,
    slow: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn relay(server: SocketAddr, delay: Duration) -> Relay {
    let front = Arc::new(
        UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .expect("front"),
    );
    let back = Arc::new(
        UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .expect("back"),
    );
    back.connect(server).await.expect("connect relay");
    let address = front.local_addr().expect("relay address");
    let slow = Arc::new(AtomicBool::new(false));
    let delayed = Arc::clone(&slow);
    let task = tokio::spawn(relay_loop(front, back, delayed, delay));
    Relay {
        address,
        slow,
        task,
    }
}

async fn relay_loop(
    front: Arc<UdpSocket>,
    back: Arc<UdpSocket>,
    delayed: Arc<AtomicBool>,
    delay: Duration,
) {
    let (mut inbound, mut outbound) = ([0_u8; 2048], [0_u8; 2048]);
    let mut peer = None;
    loop {
        tokio::select! {
            received = front.recv_from(&mut inbound) => {
                let Ok((length, from)) = received else { return };
                peer = Some(from);
                forward_packet(&back, inbound[..length].to_vec(), &delayed, delay);
            }
            received = back.recv(&mut outbound) => {
                let Ok(length) = received else { return };
                if let Some(peer) = peer {
                    let _ = front.send_to(&outbound[..length], peer).await;
                }
            }
        }
    }
}

fn forward_packet(back: &Arc<UdpSocket>, packet: Vec<u8>, delayed: &AtomicBool, delay: Duration) {
    let back = Arc::clone(back);
    let wait = if delayed.load(Ordering::SeqCst) {
        delay
    } else {
        Duration::ZERO
    };
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        let _ = back.send(&packet).await;
    });
}

#[tokio::test]
async fn a_drain_deadline_counts_responses_still_waiting_for_acknowledgement() {
    let identity = pair();
    let entered = Arc::new(Notify::new());
    let released = Arc::new(Notify::new());
    let on_enter = Arc::clone(&entered);
    let on_release = Arc::clone(&released);
    let running = start_draining(
        &identity,
        move |_request| {
            let entered = Arc::clone(&on_enter);
            let released = Arc::clone(&on_release);
            async move {
                entered.notify_one();
                released.notified().await;
                reply(StatusCode::OK, vec![b'x'; 64 * 1024])
            }
        },
        Duration::from_millis(300),
    );
    let relay = relay(running.address, Duration::from_secs(5)).await;
    let address = relay.address;
    let client = client(&identity.authority, address);
    let fetching = tokio::spawn(async move { client.send(post(address, "/large")).await.is_ok() });
    entered.notified().await;
    relay.slow.store(true, Ordering::SeqCst);
    released.notify_one();
    let _ = running.stop.send(());
    let drained = running.serving.await.expect("serve");
    fetching.abort();
    assert_eq!(
        drained,
        Drained::Forced {
            requests: 0,
            deliveries: 1
        }
    );
}

#[tokio::test]
async fn a_finished_response_is_acknowledged_before_shutdown_closes_the_connection() {
    const SIZE: usize = 512 * 1024;
    let identity = pair();
    let entered = Arc::new(Notify::new());
    let on_enter = Arc::clone(&entered);
    let running = start_draining(
        &identity,
        move |_request| {
            let entered = Arc::clone(&on_enter);
            async move {
                entered.notify_one();
                reply(StatusCode::OK, vec![b'x'; SIZE])
            }
        },
        Duration::from_secs(10),
    );
    let relay = relay(running.address, Duration::from_millis(300)).await;
    let address = relay.address;
    let client = client(&identity.authority, address);
    let fetching = tokio::spawn(async move {
        let response = client.send(post(address, "/large")).await?;
        let mut body = response.body;
        let mut length = 0;
        while let Some(chunk) = body.next().await? {
            length += chunk.len();
        }
        Ok::<_, Error>(length)
    });
    entered.notified().await;
    relay.slow.store(true, Ordering::SeqCst);
    let _ = running.stop.send(());
    assert_eq!(fetching.await.expect("fetch").expect("complete body"), SIZE);
    assert_eq!(running.serving.await.expect("serve"), Drained::Complete);
}
