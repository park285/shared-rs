use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use bytes::Bytes;
use envutil::Env;
use http::{HeaderValue, StatusCode};
use http_body_util::Full;
use iris_h3::{Drained, RequestBody, Server, ServerOptions};
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::{
    BODY_LIMIT, ClientError, Error, Settings, TargetUrl, UrlError, fetch, redact_raw_target,
};

fn plain() -> Settings {
    Settings::from_env(&Env::default()).expect("settings")
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(4)
}

fn response(status: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nLocation: /elsewhere\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

async fn serve_once(reply: Vec<u8>) -> (String, JoinHandle<String>) {
    serve_once_on(Ipv4Addr::LOCALHOST.into(), reply).await
}

async fn serve_once_on(ip: IpAddr, reply: Vec<u8>) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind((ip, 0)).await.expect("listen");
    let address = listener.local_addr().expect("address");
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).await.expect("read");
            assert!(read > 0, "request ended early");
            request.extend_from_slice(&buffer[..read]);
        }
        stream.write_all(&reply).await.expect("write");
        String::from_utf8(request)
            .expect("request")
            .to_ascii_lowercase()
    });
    (format!("http://{address}"), task)
}

#[tokio::test]
async fn http_targets_return_success_bodies_and_send_the_api_key() {
    let (base, server) = serve_once(response("200 OK", br#"{"mode":"active-active"}"#)).await;
    let key = HeaderValue::from_static("probe-secret");
    let body = fetch(
        &format!("{base}/ready?full=1"),
        Some(&key),
        &plain(),
        soon(),
    )
    .await
    .expect("body");
    assert_eq!(body, Bytes::from_static(br#"{"mode":"active-active"}"#));
    let request = server.await.expect("server");
    let host = base.trim_start_matches("http://");
    assert!(
        request.starts_with("get /ready?full=1 http/1.1\r\n"),
        "{request}"
    );
    assert!(request.contains("x-api-key: probe-secret\r\n"), "{request}");
    assert!(request.contains(&format!("host: {host}\r\n")), "{request}");
}

async fn last_reachable(resolved: &[SocketAddr]) -> IpAddr {
    for address in resolved.iter().rev() {
        let Ok(listener) = TcpListener::bind((address.ip(), 0)).await else {
            continue;
        };
        let Ok(local) = listener.local_addr() else {
            continue;
        };
        if TcpStream::connect(local).await.is_ok() {
            return address.ip();
        }
    }
    panic!("no resolved localhost address accepts connections: {resolved:?}");
}

#[tokio::test]
async fn http_targets_try_every_resolved_address() {
    let resolved: Vec<SocketAddr> = tokio::net::lookup_host(("localhost", 0))
        .await
        .expect("resolve localhost")
        .collect();
    let last = last_reachable(&resolved).await;
    let (base, server) = serve_once_on(last, response("200 OK", b"ok")).await;
    let port = base.rsplit(':').next().expect("port");
    let body = fetch(
        &format!("http://localhost:{port}/ready"),
        None,
        &plain(),
        soon(),
    )
    .await
    .expect("body");
    assert_eq!(body, Bytes::from_static(b"ok"));
    server.await.expect("server");
}

#[tokio::test]
async fn non_success_statuses_fail_and_redirects_are_not_followed() {
    for (status, code) in [("500 Internal Server Error", 500), ("302 Found", 302)] {
        let (base, _server) = serve_once(response(status, b"boom")).await;
        let target = format!("{base}/ready");
        let error = crate::render(
            &fetch(&target, None, &plain(), soon())
                .await
                .expect_err("non-2xx"),
        );
        assert_eq!(error, format!("{target} status: {code}"));
    }
}

#[tokio::test]
async fn bodies_are_capped_at_64_kib() {
    let limit = usize::try_from(BODY_LIMIT).expect("limit");
    let (base, _server) = serve_once(response("200 OK", &vec![b'a'; limit])).await;
    let body = fetch(&base, None, &plain(), soon())
        .await
        .expect("at limit");
    assert_eq!(body.len(), limit);
    let (base, _server) = serve_once(response("200 OK", &vec![b'a'; limit + 1])).await;
    let error = crate::render(
        &fetch(&base, None, &plain(), soon())
            .await
            .expect_err("over limit"),
    );
    assert_eq!(
        error,
        format!("read body {base}: healthprobe: response body exceeds limit")
    );
}

#[tokio::test]
async fn errors_name_the_target_without_its_userinfo() {
    let (base, _server) = serve_once(response("500 Internal Server Error", b"boom")).await;
    let shown = format!("{base}/ready");
    let target = shown.replacen("http://", "http://user:secret@", 1);
    let error = crate::render(
        &fetch(&target, None, &plain(), soon())
            .await
            .expect_err("non-2xx"),
    );
    assert_eq!(error, format!("{shown} status: 500"));
}

#[test]
fn shown_targets_drop_only_the_authority_userinfo() {
    let shown = [
        "http://user:secret@probe.test/ready",
        "https://user@probe.test:8443/ready?x=1",
        "http://us:er@ne@probe.test/",
        "http://probe.test/mail@box",
        "http://probe.test?to=a@b",
        "http://user:secret@pro be.test/ready",
        "localhost:30001/ready",
        "user:secret@probe.test/ready",
        "/ready@probe.test",
        "user:secret@probe.test/cb?next=http://x",
        "//user:secret@probe.test/r",
        "http://user:pa?ss@probe.test/ready",
        "http://user:pa#ss@probe.test/ready",
        " http://user:secret@probe.test/ready",
        "http://user:secret@probe.test/ready\n",
        "http://probe.test/ready#foo@bar",
        "http://pro be.test/mail@box",
        "http://probe.test:8080#foo@bar",
        "http://user:secret@pro be.test/mail@box?to=a@b#c@d",
        "http://user:pa#ss@probe.test#frag@2",
    ]
    .map(|raw| redact_raw_target(raw).into_owned());
    assert_eq!(
        shown,
        [
            "http://probe.test/ready",
            "https://probe.test:8443/ready?x=1",
            "http://probe.test/",
            "http://probe.test/mail@box",
            "http://probe.test?to=a@b",
            "http://pro be.test/ready",
            "localhost:30001/ready",
            "probe.test/ready",
            "/ready@probe.test",
            "probe.test/cb?next=http://x",
            "//probe.test/r",
            "http://probe.test/ready",
            "http://probe.test/ready",
            "http://probe.test/ready",
            "http://probe.test/ready",
            "http://probe.test/ready#foo@bar",
            "http://pro be.test/mail@box",
            "http://probe.test:8080#foo@bar",
            "http://pro be.test/mail@box?to=a@b#c@d",
            "http://probe.test#frag@2",
        ]
    );
}

#[tokio::test]
async fn a_large_error_body_still_reports_the_status() {
    let limit = usize::try_from(BODY_LIMIT).expect("limit");
    let reply = response("500 Internal Server Error", &vec![b'a'; limit + 1]);
    let (base, _server) = serve_once(reply).await;
    let error = crate::render(
        &fetch(&base, None, &plain(), soon())
            .await
            .expect_err("non-2xx"),
    );
    assert_eq!(error, format!("{base} status: 500"));
}

#[test]
fn targets_drop_userinfo_and_accept_any_scheme_case() {
    let parsed = [
        "https://user:secret@probe.test:8443/ready?x=1",
        "HTTP://probe.test/ready",
    ]
    .map(|raw| {
        TargetUrl::parse(raw)
            .map(|target| {
                (
                    target.is_https(),
                    target.host().to_owned(),
                    target.port_u16(),
                    target.path_and_query().to_owned(),
                    target.redacted().to_owned(),
                )
            })
            .ok()
    });
    assert_eq!(
        parsed,
        [
            Some((
                true,
                "probe.test".to_owned(),
                8443,
                "/ready?x=1".to_owned(),
                "https://probe.test:8443/ready?x=1".to_owned(),
            )),
            Some((
                false,
                "probe.test".to_owned(),
                80,
                "/ready".to_owned(),
                "HTTP://probe.test/ready".to_owned(),
            )),
        ]
    );
    assert!(matches!(
        TargetUrl::parse("https://probe.test/ready#sec"),
        Err(UrlError::Fragment)
    ));
}

#[tokio::test]
async fn a_refused_connection_keeps_its_io_error_as_the_source() {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("listen");
    let address = listener.local_addr().expect("address");
    drop(listener);
    let error = fetch(&format!("http://{address}/ready"), None, &plain(), soon())
        .await
        .expect_err("refused");
    let cause =
        std::error::Error::source(&error).and_then(|source| source.downcast_ref::<super::Cause>());
    assert!(
        matches!(cause, Some(super::Cause::Connect(io)) if io.kind() == std::io::ErrorKind::ConnectionRefused),
        "{error:?}"
    );
}

#[tokio::test]
async fn invalid_urls_are_rejected_before_any_request() {
    for raw in [
        "localhost:30001/ready",
        "ftp://localhost/ready",
        "http:///ready",
        "https://probe.test/ready#frag",
        "/ready",
    ] {
        let error = crate::render(&fetch(raw, None, &plain(), soon()).await.expect_err(raw));
        assert!(error.starts_with("validate url: "), "{raw}: {error}");
    }
}

#[tokio::test]
async fn the_deadline_bounds_a_silent_server() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("listen");
    let target = format!("http://{}/ready", listener.local_addr().expect("address"));
    let deadline = Instant::now() + Duration::from_millis(200);
    let error = crate::render(
        &fetch(&target, None, &plain(), deadline)
            .await
            .expect_err("silent server"),
    );
    assert_eq!(error, format!("request {target}: deadline exceeded"));
    drop(listener);
}

#[tokio::test]
async fn https_needs_a_ca_file_and_no_client_identity() {
    let target = "https://127.0.0.1:1/ready";
    let missing = crate::render(
        &fetch(target, None, &plain(), soon())
            .await
            .expect_err("no CA"),
    );
    assert_eq!(
        missing,
        "client: healthprobe: HEALTHCHECK_CA_CERT_FILE is required for https"
    );
    let absent = Settings::from_env(&Env::from_pairs([(
        "HEALTHCHECK_CA_CERT_FILE",
        "/nonexistent/ca.pem",
    )]))
    .expect("settings");
    let error = crate::render(
        &fetch(target, None, &absent, soon())
            .await
            .expect_err("absent CA"),
    );
    assert!(
        error.starts_with("client: read H3 CA cert file: "),
        "{error}"
    );
    let identity = Settings::from_env(&Env::from_pairs([(
        "HEALTHCHECK_CLIENT_KEY_FILE",
        "client.key",
    )]))
    .expect("settings");
    let error = crate::render(
        &fetch(target, None, &identity, soon())
            .await
            .expect_err("mTLS"),
    );
    assert!(error.ends_with("are not supported"), "{error}");
}

struct H3 {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<Drained>,
    certificate: std::path::PathBuf,
    _directory: tempfile::TempDir,
}

async fn ready(request: http::Request<RequestBody>) -> http::Response<Full<Bytes>> {
    let authorized = request.uri().path() == "/ready"
        && request
            .headers()
            .get("x-api-key")
            .is_some_and(|key| key == "probe-secret");
    let mut response = http::Response::new(Full::new(Bytes::from_static(b"ready")));
    if !authorized {
        *response.status_mut() = StatusCode::UNAUTHORIZED;
    }
    response
}

fn serve_h3(name: &str) -> H3 {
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
    let serving = tokio::spawn(server.serve(ready, async move {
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

#[tokio::test]
async fn https_trusts_the_certificate_named_by_the_ca_file_under_a_server_name() {
    let name = "healthprobe-h3.local";
    let server = serve_h3(name);
    let ca_file = server.certificate.to_string_lossy().into_owned();
    let settings = Settings::from_env(&Env::from_pairs([
        ("HEALTHCHECK_CA_CERT_FILE", ca_file.as_str()),
        ("HEALTHCHECK_SERVER_NAME", name),
    ]))
    .expect("settings");
    let target = format!("https://{}/ready", server.address);
    let key = HeaderValue::from_static("probe-secret");
    let body = fetch(&target, Some(&key), &settings, soon())
        .await
        .expect("h3 health");
    assert_eq!(body, Bytes::from_static(b"ready"));
    let error = crate::render(
        &fetch(&target, None, &settings, soon())
            .await
            .expect_err("no API key"),
    );
    assert_eq!(error, format!("{target} status: 401"));
    assert_eq!(settings.pool().len(), 1);
    settings.close().await;
    assert!(settings.pool().is_empty());
    let _ = server.stop.send(());
    assert_eq!(server.serving.await.expect("serve"), Drained::Complete);
}

#[tokio::test]
async fn failed_tls_setup_leaves_the_same_settings_ready_for_a_later_fetch() {
    let name = "healthprobe-recovery.local";
    let server = serve_h3(name);
    let path = server.certificate.with_file_name("pending-ca.pem");
    let settings = Settings::from_env(&Env::from_pairs([
        ("HEALTHCHECK_CA_CERT_FILE", path.as_os_str()),
        ("HEALTHCHECK_SERVER_NAME", std::ffi::OsStr::new(name)),
    ]))
    .expect("settings");
    let target = format!("https://{}/ready", server.address);
    let key = HeaderValue::from_static("probe-secret");
    assert!(matches!(
        fetch(&target, Some(&key), &settings, soon()).await,
        Err(Error::Client(ClientError::Tls(_)))
    ));
    assert!(settings.pool().is_empty());

    std::fs::copy(&server.certificate, path).expect("provide test CA");
    let body = fetch(&target, Some(&key), &settings, soon())
        .await
        .expect("fetch with the same settings");
    assert_eq!(body, Bytes::from_static(b"ready"));
    assert_eq!(settings.pool().len(), 1);
    settings.close().await;
    let _ = server.stop.send(());
    assert_eq!(server.serving.await.expect("serve"), Drained::Complete);
}

#[tokio::test]
async fn client_pool_reuses_clients_by_host_port_and_server_name() {
    let name = "healthprobe-pool.local";
    let server = serve_h3(name);
    let ca_file = server.certificate.to_string_lossy().into_owned();
    let settings = Settings::from_env(&Env::from_pairs([
        ("HEALTHCHECK_CA_CERT_FILE", ca_file.as_str()),
        ("HEALTHCHECK_SERVER_NAME", name),
    ]))
    .expect("settings");
    let target = format!("https://{}/ready", server.address);
    let key = HeaderValue::from_static("probe-secret");
    assert_eq!(
        fetch(&target, Some(&key), &settings, soon())
            .await
            .expect("first"),
        Bytes::from_static(b"ready")
    );
    assert_eq!(
        fetch(&target, Some(&key), &settings, soon())
            .await
            .expect("second"),
        Bytes::from_static(b"ready")
    );
    assert_eq!(settings.pool().len(), 1);
    let other = format!("https://localhost:{}/ready", server.address.port());
    assert_eq!(
        fetch(&other, Some(&key), &settings, soon())
            .await
            .expect("distinct host"),
        Bytes::from_static(b"ready")
    );
    assert_eq!(settings.pool().len(), 2);
    settings.close().await;
    assert!(settings.pool().is_empty());
    let _ = server.stop.send(());
    assert_eq!(server.serving.await.expect("serve"), Drained::Complete);
}

#[test]
fn settings_follow_envutil_rules() {
    use std::os::unix::ffi::OsStringExt;
    let invalid = std::ffi::OsString::from_vec(vec![0xff]);
    let refused = Settings::from_env(&Env::from_pairs([(
        "HEALTHCHECK_CLIENT_CERT_FILE",
        invalid,
    )]));
    assert!(refused.is_err());
    let blank =
        Settings::from_env(&Env::from_pairs([("HEALTHCHECK_CA_CERT_FILE", "  ")])).expect("blank");
    assert!(blank.ca_file.is_none());
}
