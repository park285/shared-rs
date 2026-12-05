use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use tokio::sync::Notify;

use super::{Client, ClientOptions, DialGuard, GuardFuture};
use crate::testing::{
    H3Server, Pair, accept, client, only, pair, read_all, server_endpoint, server_endpoint_using,
};
use crate::{Kind, QuicSettings, client_config, parse_roots};

async fn respond(connection: &mut H3Server) -> Option<()> {
    let resolver = connection.accept().await.ok()??;
    let (_, mut stream) = resolver.resolve_request().await.ok()?;
    stream.send_response(http::Response::new(())).await.ok()?;
    stream.finish().await.ok()
}

async fn answer_once(endpoint: quinn::Endpoint) -> Option<quinn::ConnectionError> {
    let (quic, mut connection) = accept(&endpoint).await?;
    respond(&mut connection).await?;
    while let Ok(Some(_)) = connection.accept().await {}
    quic.close_reason()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

fn request_then_close(authority: &str, address: SocketAddr) {
    runtime().block_on(async {
        let client = client(authority, address);
        let mut request = http::Request::new(());
        *request.uri_mut() = format!("https://localhost:{}/", address.port())
            .parse()
            .expect("uri");
        let response = client.send(&request, &[]).await.expect("response");
        assert_eq!(read_all(response.body).await, b"");
        client.close().await;
    });
}

#[test]
fn a_closed_client_tells_the_server_before_its_runtime_ends() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let (bound, address) = mpsc::channel();
    let server = std::thread::spawn(move || {
        runtime().block_on(async move {
            let endpoint = server_endpoint(&certificate, &key);
            bound
                .send(endpoint.local_addr().expect("address"))
                .expect("bound");
            tokio::time::timeout(Duration::from_secs(2), answer_once(endpoint)).await
        })
    });
    request_then_close(&authority, address.recv().expect("address"));
    let reason = server.join().expect("server thread");
    assert!(
        matches!(
            reason,
            Ok(Some(quinn::ConnectionError::ApplicationClosed(_)))
        ),
        "{reason:?}"
    );
}

#[test]
fn the_client_completes_handshakes_with_post_quantum_only_and_classical_only_servers() {
    for group in [
        rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768,
        rustls::crypto::aws_lc_rs::kx_group::X25519,
    ] {
        let Pair {
            authority,
            certificate,
            key,
        } = pair();
        let (bound, address) = mpsc::channel();
        let server = std::thread::spawn(move || {
            runtime().block_on(async move {
                let endpoint = server_endpoint_using(&certificate, &key, only(group));
                bound
                    .send(endpoint.local_addr().expect("address"))
                    .expect("bound");
                tokio::time::timeout(Duration::from_secs(2), answer_once(endpoint)).await
            })
        });
        request_then_close(&authority, address.recv().expect("address"));
        let answered = server.join().expect("server thread");
        assert!(answered.is_ok(), "{:?}: {answered:?}", group.name());
    }
}

#[derive(Default)]
struct Counted {
    calls: AtomicUsize,
    entered: Notify,
    stall: bool,
}

impl DialGuard for Counted {
    fn check(&self, _: IpAddr) -> GuardFuture<'_> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.entered.notify_one();
        let stall = self.stall;
        Box::pin(async move {
            if stall {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            Ok(())
        })
    }
}

fn guarded(authority: &str, address: SocketAddr, guard: Arc<Counted>) -> Client {
    let roots = parse_roots(authority.as_bytes()).expect("roots");
    let config = client_config(&roots, QuicSettings::STACK).expect("client config");
    Client::new(
        config,
        ClientOptions {
            host: address.ip().to_string(),
            port: address.port(),
            server_name: Some("localhost".to_owned()),
            guard: Some(guard),
            handshake_timeout: Some(Duration::from_secs(2)),
        },
    )
}

fn request(address: SocketAddr) -> http::Request<()> {
    let mut request = http::Request::new(());
    *request.uri_mut() = format!("https://localhost:{}/", address.port())
        .parse()
        .expect("uri");
    request
}

async fn outcome(client: &Client, address: SocketAddr) -> Result<(), Kind> {
    client
        .send(&request(address), &[])
        .await
        .map(drop)
        .map_err(|error| error.kind())
}

#[tokio::test]
async fn close_interrupts_a_dial_and_refuses_later_sends() {
    let Pair { authority, .. } = pair();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 9));
    let guard = Arc::new(Counted {
        stall: true,
        ..Counted::default()
    });
    let client = Arc::new(guarded(&authority, address, Arc::clone(&guard)));
    let sending = tokio::spawn({
        let client = Arc::clone(&client);
        async move { outcome(&client, address).await }
    });
    guard.entered.notified().await;
    tokio::time::timeout(Duration::from_secs(1), client.close())
        .await
        .expect("close does not wait for the dial");
    let first = tokio::time::timeout(Duration::from_secs(1), sending)
        .await
        .expect("the dialing send ends")
        .expect("send task");
    let later = outcome(&client, address).await;
    assert_eq!(
        (first, later, guard.calls.load(Ordering::Relaxed)),
        (Err(Kind::Closed), Err(Kind::Closed), 1)
    );
}

#[tokio::test]
async fn concurrent_sends_share_one_dial() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let (_quic, mut connection) = accept(&endpoint).await?;
        respond(&mut connection).await?;
        respond(&mut connection).await?;
        while let Ok(Some(_)) = connection.accept().await {}
        Some(())
    });
    let guard = Arc::new(Counted::default());
    let client = guarded(&authority, address, Arc::clone(&guard));
    let sent = tokio::join!(outcome(&client, address), outcome(&client, address));
    client.close().await;
    let finished = server.await.expect("server task");
    assert_eq!(
        (sent, finished, guard.calls.load(Ordering::Relaxed)),
        ((Ok(()), Ok(())), Some(()), 1)
    );
}

#[tokio::test]
async fn a_stopped_endpoint_is_replaced_on_the_next_dial() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let server = tokio::spawn(async move {
        let (_quic, mut connection) = accept(&endpoint).await?;
        respond(&mut connection).await?;
        while let Ok(Some(_)) = connection.accept().await {}
        Some(())
    });
    let client = client(&authority, address);
    client
        .endpoint(address)
        .expect("endpoint")
        .close(0_u32.into(), b"");
    let first = outcome(&client, address).await;
    let second = outcome(&client, address).await;
    assert_eq!((first, second), (Err(Kind::Failed), Ok(())));
    client.close().await;
    let finished = tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .expect("server ends")
        .expect("server task");
    assert_eq!(finished, Some(()));
}

#[tokio::test]
async fn close_releases_the_cached_endpoints() {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 9));
    let client = client(&pair().authority, address);
    client.endpoint(address).expect("endpoint");
    client.close().await;
    let reopened = client
        .endpoint(address)
        .map(drop)
        .map_err(|error| error.kind());
    assert_eq!(
        (client.endpoints().iter().all(Option::is_none), reopened),
        (true, Err(Kind::Closed))
    );
}

async fn answer_until_idle(quic: quinn::Connection, mut connection: H3Server) -> Option<()> {
    let answered = respond(&mut connection).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while let Ok(Some(_)) = connection.accept().await {}
    })
    .await;
    drop(quic);
    answered
}

#[test]
fn a_client_reconnects_after_the_runtime_that_drove_its_connection_ends() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let (bound, address) = mpsc::channel();
    let server = std::thread::spawn(move || {
        runtime().block_on(async move {
            let endpoint = server_endpoint(&certificate, &key);
            bound
                .send(endpoint.local_addr().expect("address"))
                .expect("bound");
            let mut answering = Vec::new();
            for _ in 0..2 {
                let (quic, connection) =
                    tokio::time::timeout(Duration::from_secs(2), accept(&endpoint))
                        .await
                        .ok()??;
                answering.push(tokio::spawn(answer_until_idle(quic, connection)));
            }
            for answer in answering {
                answer.await.ok()??;
            }
            Some(())
        })
    });
    let address = address.recv().expect("address");
    let (client, before) = runtime().block_on(async {
        let client = client(&authority, address);
        let before = outcome(&client, address).await;
        (client, before)
    });
    let after = runtime().block_on(async {
        let stopped = tokio::time::timeout(Duration::from_secs(2), outcome(&client, address)).await;
        let fresh = tokio::time::timeout(Duration::from_secs(2), outcome(&client, address)).await;
        client.close().await;
        (stopped, fresh)
    });
    let finished = server.join().expect("server thread");
    assert_eq!(
        (before, after, finished),
        (Ok(()), (Ok(Err(Kind::Failed)), Ok(Ok(()))), Some(()))
    );
}

async fn answered(client: &Client, address: SocketAddr) -> crate::Response {
    for _ in 0..50 {
        if let Ok(response) = client.send(&request(address), &[]).await {
            return response;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no response after reconnecting");
}

#[tokio::test]
async fn a_reconnect_reuses_the_client_socket() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let (read, mut done) = tokio::sync::mpsc::channel::<()>(1);
    let server = tokio::spawn(async move {
        let mut remotes = Vec::new();
        for _ in 0..2 {
            let (quic, mut connection) = accept(&endpoint).await.expect("accept");
            remotes.push(quic.remote_address());
            respond(&mut connection).await.expect("respond");
            done.recv().await;
            quic.close(0_u32.into(), b"");
        }
        remotes
    });
    let client = client(&authority, address);
    for _ in 0..2 {
        let response = answered(&client, address).await;
        assert_eq!(read_all(response.body).await, b"");
        read.send(()).await.expect("server waiting");
    }
    let remotes = server.await.expect("server task");
    client.close().await;
    assert_eq!(remotes[0], remotes[1]);
}

#[tokio::test]
async fn close_ends_a_forgotten_connection_that_a_body_still_holds() {
    let Pair {
        authority,
        certificate,
        key,
    } = pair();
    let endpoint = server_endpoint(&certificate, &key);
    let address = endpoint.local_addr().expect("address");
    let (goaway_sent, goaway) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (quic, mut first) = accept(&endpoint).await.expect("accept first");
        let resolver = first.accept().await.expect("accept").expect("request");
        let (_, mut stream) = resolver.resolve_request().await.expect("resolve");
        stream
            .send_response(http::Response::new(()))
            .await
            .expect("response");
        stream
            .send_data(bytes::Bytes::from_static(b"partial"))
            .await
            .expect("data");
        first.shutdown(0).await.expect("goaway");
        goaway_sent.send(()).expect("client waiting");
        let (_, mut second) = accept(&endpoint).await.expect("accept second");
        respond(&mut second).await.expect("respond");
        let closed = tokio::time::timeout(Duration::from_secs(2), quic.closed()).await;
        drop(stream);
        closed.is_ok()
    });
    let client = client(&authority, address);
    let held = client
        .send(&request(address), &[])
        .await
        .expect("first response");
    goaway.await.expect("goaway sent");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let fresh = client
        .send(&request(address), &[])
        .await
        .expect("fresh response");
    assert_eq!(read_all(fresh.body).await, b"");
    client.close().await;
    let closed = server.await.expect("server task");
    drop(held);
    assert!(closed, "the forgotten connection stayed open after close");
}
