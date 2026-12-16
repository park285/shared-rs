use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::Full;
use iris_h3::{Drained, RequestBody, Server, ServerOptions};
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;

pub struct H3 {
    pub address: SocketAddr,
    pub stop: oneshot::Sender<()>,
    pub serving: JoinHandle<Drained>,
    pub certificate: std::path::PathBuf,
    _directory: tempfile::TempDir,
}

pub fn serve_h3<F, R>(name: &str, handler: F) -> H3
where
    F: Fn(http::Request<RequestBody>) -> R + Send + Sync + 'static,
    R: Future<Output = http::Response<Full<Bytes>>> + Send + 'static,
{
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca_key = KeyPair::generate().expect("CA key");
    let ca = ca_params.self_signed(&ca_key).expect("CA certificate");
    let issuer = Issuer::new(ca_params, ca_key);

    let mut params = CertificateParams::new(vec![name.to_owned()]).expect("params");
    params.is_ca = IsCa::ExplicitNoCa;
    params.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ];
    let key = KeyPair::generate().expect("key");
    let certificate = params.signed_by(&key, &issuer).expect("certificate");
    let directory = tempfile::tempdir().expect("tempdir");
    let ca_file = directory.path().join("ca.pem");
    let cert_file = directory.path().join("cert.pem");
    let key_file = directory.path().join("key.pem");
    std::fs::write(&ca_file, ca.pem()).expect("write CA");
    std::fs::write(&cert_file, certificate.pem()).expect("write certificate");
    std::fs::write(&key_file, key.serialize_pem()).expect("write key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600))
            .expect("chmod key");
    }
    let server = Server::bind(&ServerOptions {
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        cert_file,
        key_file,
        reload_interval: iris_h3::DEFAULT_RELOAD_INTERVAL,
        header_read_timeout: Duration::from_secs(10),
        body_read_timeout: None,
        max_connections: None,
    })
    .expect("bind");
    let address = server.local_addr().expect("address");
    let (stop, stopped) = oneshot::channel();
    let serving = tokio::spawn(server.serve(handler, async move {
        let _ = stopped.await;
        Instant::now() + Duration::from_secs(1)
    }));
    H3 {
        address,
        stop,
        serving,
        certificate: ca_file,
        _directory: directory,
    }
}
