use std::time::Duration;

use http::StatusCode;
use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::PemObject;

use super::{echo, post, start_with};
use crate::testing::{Pair, client, pair};

fn leaf(identity: &Pair) -> CertificateDer<'static> {
    CertificateDer::from_pem_slice(identity.certificate.as_bytes()).expect("certificate")
}

#[tokio::test]
async fn certificates_change_only_on_request_without_periodic_reload() {
    let (first, second) = (pair(), pair());
    let running = start_with(&first, echo, Duration::from_secs(1), |options| {
        options.periodic_reload = false;
        options.reload_interval = Duration::ZERO;
    });
    let address = running.address;
    let ping = |authority: String| async move {
        let response = client(&authority, address).send(post(address, "/")).await;
        response.map(|response| response.head.status).ok()
    };
    assert_eq!(running.handle.leaf_certificate(), leaf(&first));

    running.files.write(&second.certificate, &first.key);
    assert!(running.handle.reload_certificates().is_err());
    assert_eq!(running.handle.leaf_certificate(), leaf(&first));

    running.files.write(&second.certificate, &second.key);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(running.handle.leaf_certificate(), leaf(&first));
    assert_eq!(ping(first.authority.clone()).await, Some(StatusCode::OK));

    running.handle.reload_certificates().expect("valid pair");
    assert_eq!(running.handle.leaf_certificate(), leaf(&second));
    assert_eq!(ping(second.authority.clone()).await, Some(StatusCode::OK));
    assert_eq!(ping(first.authority.clone()).await, None);
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}

#[tokio::test]
async fn activity_counts_connections_until_they_close() {
    let identity = pair();
    let running = start_with(&identity, echo, Duration::from_secs(1), |_| {});
    assert_eq!(running.handle.activity().connections, 0);
    let client = client(&identity.authority, running.address);
    client
        .send(post(running.address, "/"))
        .await
        .expect("response");
    assert_eq!(running.handle.activity().connections, 1);
    client.close().await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while running.handle.activity().connections > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a closed connection leaves the count");
    let _ = running.stop.send(());
    running.serving.await.expect("serve");
}
