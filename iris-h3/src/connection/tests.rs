use std::assert_matches;
use std::future::poll_fn;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use h3::error::{Code, StreamError};
use http_body::{Body, Frame};
use http_body_util::{BodyExt, Empty, Full};
use quinn::{ReadError, ReadToEndError};
use tokio::sync::oneshot;

use super::{Connection, RecvStage};
use crate::Kind;
use crate::testing::{H3Server, accept, client, headers_frame, pair, server_endpoint};

async fn dial(authority: &str, address: SocketAddr) -> Arc<Connection> {
    let anchors = crate::parse_trust_anchors(authority.as_bytes()).expect("anchors");
    let config = crate::client_config(&anchors, crate::QuicSettings::STACK).expect("config");
    let connection = crate::connect(&config, &[address], "localhost", None).await;
    Arc::new(connection.expect("connection"))
}

fn uri(address: SocketAddr) -> String {
    format!("https://localhost:{}/", address.port())
}

async fn response_with_delayed_fin(name: u8) {
    let identity = pair();
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("address");
    let client = client(&identity.authority, address);
    let request = http::Request::get(uri(address))
        .body(Empty::<Bytes>::new())
        .expect("request");
    let serve = async {
        let (peer, connection) = accept(&endpoint).await.expect("connection");
        let (mut send, mut recv) = peer.accept_bi().await.expect("request stream");
        recv.read_to_end(4096).await.expect("request FIN");
        let mut wire = headers_frame(&[0, 0, 0xd9]);
        wire.extend_from_slice(&headers_frame(&[0, 0, 0x21, name, 2, b'o', b'k']));
        send.write_all(&wire).await.expect("response and trailers");
        (connection, send)
    };
    let (response, (_connection, mut send)) = tokio::join!(client.send(request), serve);
    let response = response.expect("response head");
    assert_eq!(response.head.status, http::StatusCode::OK);
    let mut body = response.body;
    poll_fn(|cx| {
        assert!(Pin::new(&mut body).poll_frame(cx).is_pending());
        if matches!(body.stage, RecvStage::Trailers) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    send.finish().expect("response FIN");
    let frame = body.frame().await.expect("trailer result");
    if name == b'X' {
        let error = frame.unwrap_err();
        assert_eq!(error.kind(), Kind::Failed);
        assert_matches!(
            std::error::Error::source(&error).and_then(|source| source.downcast_ref::<StreamError>()),
            Some(StreamError::StreamError { code, .. }) if *code == Code::H3_MESSAGE_ERROR
        );
    } else {
        let trailers = frame.expect("frame").into_trailers().expect("trailers");
        assert_eq!(trailers["x"], "ok");
    }
    assert!(body.frame().await.is_none());
    assert!(body.next().await.expect("terminal poll").is_none());
}

async fn read_request(connection: &mut H3Server) -> Result<(), StreamError> {
    let resolver = connection.accept().await.expect("accept").expect("request");
    let (_, mut stream) = resolver.resolve_request().await?;
    while stream.recv_data().await?.is_some() {}
    Ok(())
}

async fn read_after_cancel(
    endpoint: quinn::Endpoint,
    cancelled: oneshot::Receiver<()>,
) -> Result<(), StreamError> {
    let (_quic, mut connection) = accept(&endpoint).await.expect("connection");
    let resolver = connection.accept().await.expect("accept").expect("request");
    let (_head, mut stream) = resolver.resolve_request().await.expect("request head");
    cancelled.await.expect("cancelled");
    while stream.recv_data().await?.is_some() {}
    Ok(())
}

#[tokio::test]
async fn an_upload_cancelled_partway_is_reset_instead_of_finished() {
    let identity = pair();
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("address");
    let (cancel, cancelled) = oneshot::channel();
    let reading = tokio::spawn(read_after_cancel(endpoint, cancelled));
    let client = client(&identity.authority, address);
    let request = http::Request::post(uri(address))
        .body(Full::new(Bytes::from(vec![0; 4 << 20])))
        .expect("request");

    let stalled = tokio::time::timeout(Duration::from_millis(300), client.send(request)).await;

    assert!(stalled.is_err(), "the body must not fit the stream window");
    cancel.send(()).expect("server waits");
    let read = tokio::time::timeout(Duration::from_secs(5), reading)
        .await
        .expect("server finishes")
        .expect("server task");
    assert_matches!(
        read,
        Err(StreamError::RemoteTerminate { code, .. }) if code == Code::H3_REQUEST_CANCELLED
    );
}

#[tokio::test]
async fn a_request_cancelled_while_its_head_is_sent_is_reset_instead_of_finished() {
    let identity = pair();
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("address");
    let (started, head_started) = oneshot::channel();
    let (cancel, cancelled) = oneshot::channel();
    let reading = tokio::spawn(async move {
        let incoming = endpoint.accept().await.expect("incoming");
        let quic = incoming.await.expect("connection");
        let (_send, mut recv) = quic.accept_bi().await.expect("request stream");
        started.send(()).expect("client waits");
        cancelled.await.expect("cancelled");
        recv.read_to_end(16 << 20).await
    });
    let connection = dial(&identity.authority, address).await;
    let head = http::Request::get(uri(address))
        .header("x-large", "a".repeat(4 << 20))
        .body(())
        .expect("request");

    tokio::select! {
        opened = Arc::clone(&connection).open(head) => {
            panic!("the head must not fit the stream window: {opened:?}")
        }
        started = head_started => started.expect("server reads"),
    }

    cancel.send(()).expect("server waits");
    let read = tokio::time::timeout(Duration::from_secs(5), reading)
        .await
        .expect("server finishes")
        .expect("server task");
    assert_matches!(
        read.map(|head| head.len()),
        Err(ReadToEndError::Read(ReadError::Reset(code)))
            if code.into_inner() == Code::H3_REQUEST_CANCELLED.value()
    );
}

struct BrokenBody;

impl Body for BrokenBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        Poll::Ready(Some(Err(std::io::Error::other("broken body"))))
    }
}

#[tokio::test]
async fn a_failed_request_body_is_stream_scoped_and_leaves_the_connection_usable() {
    let identity = pair();
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("address");
    let serving = tokio::spawn(async move {
        let (_quic, mut connection) = accept(&endpoint).await.expect("connection");
        let read = read_request(&mut connection).await;
        let next = connection.accept().await.expect("accept").expect("request");
        let (_, mut stream) = next.resolve_request().await.expect("head");
        let response = http::Response::new(());
        stream.send_response(response).await.expect("response");
        stream.finish().await.expect("fin");
        let _ = connection.accept().await;
        read
    });
    let connection = dial(&identity.authority, address).await;
    let broken = http::Request::post(uri(address)).body(BrokenBody);
    let error = Arc::clone(&connection)
        .send(broken.expect("request"))
        .await
        .expect_err("body failure");
    assert_eq!(
        (error.kind(), error.is_stream_scoped()),
        (Kind::Failed, true)
    );

    let next = http::Request::get(uri(address)).body(Empty::<Bytes>::new());
    let response = connection.send(next.expect("request")).await;
    assert_eq!(
        response.expect("response").head.status,
        http::StatusCode::OK
    );
    let read = tokio::time::timeout(Duration::from_secs(5), serving)
        .await
        .expect("server finishes")
        .expect("server task");
    assert_matches!(
        read,
        Err(StreamError::RemoteTerminate { code, .. }) if code == Code::H3_REQUEST_CANCELLED
    );
}

#[tokio::test]
async fn a_head_over_the_peer_limit_resets_the_stream_it_opened() {
    let identity = pair();
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("address");
    let (seen, mut streams) = tokio::sync::mpsc::unbounded_channel();
    let serving = tokio::spawn(async move {
        let incoming = endpoint.accept().await.expect("incoming");
        let quic = incoming.await.expect("connection");
        let mut control = quic.open_uni().await.expect("control stream");
        let field_section_limit_of_16_bytes = [0x00, 0x04, 0x02, 0x06, 0x10];
        control
            .write_all(&field_section_limit_of_16_bytes)
            .await
            .expect("settings");
        while let Ok((_send, mut recv)) = quic.accept_bi().await {
            let _ = seen.send(recv.read_to_end(1 << 10).await);
        }
    });
    let connection = dial(&identity.authority, address).await;
    let mut opened = 0;
    let refused = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            opened += 1;
            let head = http::Request::get(uri(address)).body(()).expect("request");
            if let Err(error) = Arc::clone(&connection).open(head).await {
                break error;
            }
        }
    })
    .await
    .expect("the limit arrives");
    assert_matches!(
        std::error::Error::source(&refused).and_then(|source| source.downcast_ref::<StreamError>()),
        Some(StreamError::HeaderTooBig { max_size: 16, .. })
    );
    assert!(refused.is_stream_scoped());

    for _ in 0..opened {
        assert_matches!(
            streams.recv().await.expect("stream"),
            Err(ReadToEndError::Read(ReadError::Reset(code)))
                if code.into_inner() == Code::H3_REQUEST_CANCELLED.value()
        );
    }
    serving.abort();
}

#[tokio::test]
async fn a_resumed_session_offers_no_early_data() {
    let identity = pair();
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("address");
    let anchors = crate::parse_trust_anchors(identity.authority.as_bytes()).expect("anchors");
    let config = crate::client_config(&anchors, crate::QuicSettings::STACK).expect("config");
    let serving = tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let Ok(quic) = incoming.await else { continue };
            let _control = quic.accept_uni().await;
            quic.close(0_u32.into(), b"done");
        }
    });
    let first = crate::connect(&config, &[address], "localhost", None)
        .await
        .expect("first connection");
    first.quic.closed().await;

    let local = super::client_endpoint(&config, address).expect("client endpoint");
    let connecting = super::start(&local, &config, address, "localhost").expect("second dial");

    assert!(connecting.into_0rtt().is_err());
    serving.abort();
}

#[tokio::test]
async fn response_trailers_wait_for_fin_and_finish_once_on_success_or_error() {
    for name in *b"xX" {
        tokio::time::timeout(Duration::from_secs(3), response_with_delayed_fin(name))
            .await
            .expect("response completed");
    }
}
