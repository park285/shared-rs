use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use bytes::Bytes;
use http::StatusCode;

use super::{post, reply, start_with};
use crate::server::{RemoteAddr, RequestBody};
use crate::testing::{client, pair, read_all};

async fn peer(request: http::Request<RequestBody>) -> http::Response<Bytes> {
    let shown = request
        .extensions()
        .get::<RemoteAddr>()
        .map_or_else(|| "none".to_owned(), |remote| remote.0.to_string());
    reply(StatusCode::OK, shown)
}

#[tokio::test]
async fn handlers_see_the_remote_address_with_ipv4_unmapped() {
    let identity = pair();
    let mut shown = Vec::new();
    for bound in [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::UNSPECIFIED.into()] {
        let running = start_with(&identity, peer, Duration::from_secs(1), |options| {
            options.address = SocketAddr::new(bound, 0);
        });
        let target = SocketAddr::from((Ipv4Addr::LOCALHOST, running.address.port()));
        let client = client(&identity.authority, target);
        let response = client
            .send(&post(target, "/peer"), &[])
            .await
            .expect("response");
        let text = String::from_utf8(read_all(response.body).await).expect("utf-8");
        let remote: SocketAddr = text.parse().expect(&text);
        shown.push((
            remote.ip(),
            remote.port() != 0 && remote.port() != target.port(),
        ));
        let _ = running.stop.send(());
        running.serving.await.expect("serve");
    }
    assert_eq!(shown, [(Ipv4Addr::LOCALHOST.into(), true); 2]);
}
