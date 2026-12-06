use bytes::Bytes;
use http::{HeaderValue, StatusCode};
use http_body_util::Full;

use super::{post, reply, start};
use crate::Kind;
use crate::server::RequestBody;
use crate::testing::{client, pair};

async fn oversized_head(_request: http::Request<RequestBody>) -> http::Response<Full<Bytes>> {
    let mut response = reply(StatusCode::OK, "ok");
    response.headers_mut().insert(
        "x-oversized",
        HeaderValue::from_str(&"x".repeat(128 << 10)).expect("header value"),
    );
    response
}

#[tokio::test]
async fn a_response_head_past_the_client_field_section_limit_fails() {
    let identity = pair();
    let running = start(&identity, oversized_head);
    let client = client(&identity.authority, running.address);
    let error = client
        .send(post(running.address, "/large"))
        .await
        .expect_err("oversized response head was accepted");
    assert_eq!(error.kind(), Kind::Failed, "{error:?}");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}
