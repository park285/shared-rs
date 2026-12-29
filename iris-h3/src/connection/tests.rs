use std::assert_matches;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use bytes::Bytes;
use h3::error::{Code, StreamError};
use http_body::Body;
use http_body_util::{BodyExt, Empty, Full};

use super::RecvStage;
use crate::Kind;
use crate::testing::{accept, client, headers_frame, pair, server_endpoint};

async fn response_with_delayed_fin(name: u8) {
    let identity = pair();
    let endpoint = server_endpoint(&identity.certificate, &identity.key);
    let address = endpoint.local_addr().expect("address");
    let client = client(&identity.authority, address);
    let request = http::Request::get(format!("https://localhost:{}/", address.port()))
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

async fn read_after_cancel(
    endpoint: quinn::Endpoint,
    cancelled: tokio::sync::oneshot::Receiver<()>,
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
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    let reading = tokio::spawn(read_after_cancel(endpoint, cancelled));
    let client = client(&identity.authority, address);
    let request = http::Request::post(format!("https://localhost:{}/", address.port()))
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
