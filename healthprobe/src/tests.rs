pub mod server;

use std::assert_matches;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use envutil::Env;
use quinn::crypto::rustls::QuicServerConfig;
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

use super::{ExitCode, run_main, run_with};

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn run_main_checks_live_targets_and_reports_usage() {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    assert_eq!(
        run_main(&strings(&["healthcheck"]), &mut stdout, &mut stderr),
        ExitCode::Usage
    );
    assert!(String::from_utf8_lossy(&stderr).starts_with("usage: healthcheck "));
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("listen");
    let url = format!("http://{}/health", listener.local_addr().expect("address"));
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).expect("read");
                assert!(read > 0, "request ended early");
                request.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .expect("write");
        }
    });
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = run_main(
        &strings(&["healthcheck", &url, &url]),
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(
        (code, stdout.as_slice(), String::from_utf8_lossy(&stderr)),
        (ExitCode::Success, &b""[..], "".into())
    );
    server.join().expect("server");
}

fn read_request(stream: &mut std::net::TcpStream) {
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).expect("read");
        assert!(read > 0, "request ended early");
        request.extend_from_slice(&buffer[..read]);
    }
}

fn failing_later(ready: mpsc::Receiver<()>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("listen");
    let url = format!("http://{}/health", listener.local_addr().expect("address"));
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        read_request(&mut stream);
        ready
            .recv_timeout(Duration::from_secs(3))
            .expect("HTTPS request reached the QUIC server");
        stream
            .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .expect("write");
    });
    (url, server)
}

type ClosedBy = thread::JoinHandle<Option<quinn::ConnectionError>>;

fn silent_quic_server(
    name: &str,
    directory: &std::path::Path,
    requested: mpsc::Sender<()>,
) -> (SocketAddr, std::path::PathBuf, ClosedBy) {
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca_key = KeyPair::generate().expect("CA key");
    let ca = ca_params.self_signed(&ca_key).expect("CA certificate");
    let issuer = Issuer::new(ca_params, ca_key);

    let mut params = CertificateParams::new(vec![name.to_owned()]).expect("params");
    params.is_ca = IsCa::ExplicitNoCa;
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let key = KeyPair::generate().expect("key");
    let certificate = params.signed_by(&key, &issuer).expect("certificate");
    let cert_file = directory.join("ca.pem");
    std::fs::write(&cert_file, ca.pem()).expect("write CA");
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .expect("TLS 1.3")
    .with_no_client_auth()
    .with_single_cert(
        vec![certificate.der().clone()],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
    )
    .expect("server certificate");
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let config = quinn::ServerConfig::with_crypto(Arc::new(
        QuicServerConfig::try_from(tls).expect("QUIC server config"),
    ));
    let (bound, address) = mpsc::channel();
    let server = thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(async move {
                let endpoint =
                    quinn::Endpoint::server(config, SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
                        .expect("endpoint");
                bound
                    .send(endpoint.local_addr().expect("address"))
                    .expect("bound");
                let connection = endpoint.accept().await?.await.ok()?;
                tokio::time::timeout(Duration::from_secs(6), async {
                    let request = connection.accept_bi().await;
                    requested.send(()).ok();
                    let closed = connection.closed().await;
                    drop(request);
                    closed
                })
                .await
                .ok()
            })
    });
    (address.recv().expect("address"), cert_file, server)
}

#[test]
fn a_check_stopped_by_another_failure_still_closes_its_connection() {
    let name = "healthprobe-close.local";
    let directory = tempfile::tempdir().expect("tempdir");
    let (requested, ready) = mpsc::channel();
    let (address, cert_file, quic) = silent_quic_server(name, directory.path(), requested);
    let (failing, http) = failing_later(ready);
    let https = format!("https://127.0.0.1:{}/ready", address.port());
    let env = Env::from_pairs([
        (
            "HEALTHCHECK_CA_CERT_FILE",
            cert_file.to_string_lossy().into_owned(),
        ),
        ("HEALTHCHECK_SERVER_NAME", name.to_owned()),
    ]);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = run_with(
        &strings(&["healthcheck", &failing, &https]),
        &env,
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(
        code,
        ExitCode::Failed,
        "{}",
        String::from_utf8_lossy(&stderr)
    );
    http.join().expect("http server");
    let closed = quic.join().expect("quic server");
    assert_matches!(
        closed,
        Some(quinn::ConnectionError::ApplicationClosed(_)),
        "{closed:?}"
    );
}

#[test]
fn a_check_cut_off_by_the_deadline_still_closes_its_connection() {
    let name = "healthprobe-deadline.local";
    let directory = tempfile::tempdir().expect("tempdir");
    let (address, cert_file, quic) = silent_quic_server(name, directory.path(), mpsc::channel().0);
    let https = format!("https://127.0.0.1:{}/ready", address.port());
    let env = Env::from_pairs([
        (
            "HEALTHCHECK_CA_CERT_FILE",
            cert_file.to_string_lossy().into_owned(),
        ),
        ("HEALTHCHECK_SERVER_NAME", name.to_owned()),
    ]);
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = run_with(
        &strings(&["healthcheck", "--body", &https]),
        &env,
        &mut stdout,
        &mut stderr,
    );
    let stderr = String::from_utf8_lossy(&stderr);
    assert_eq!(code, ExitCode::Failed, "{stderr}");
    assert!(stderr.contains("deadline exceeded"), "{stderr}");
    let closed = quic.join().expect("quic server");
    assert_matches!(
        closed,
        Some(quinn::ConnectionError::ApplicationClosed(_)),
        "{closed:?}"
    );
}
