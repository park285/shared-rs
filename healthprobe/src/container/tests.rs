use std::assert_matches;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use http::StatusCode;
use http_body_util::Full;
use iris_h3::{Drained, RequestBody};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::tests::server::{H3, serve_h3};

fn socket() -> String {
    static ID: AtomicUsize = AtomicUsize::new(0);
    format!(
        "\0healthprobe-test-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    )
}

fn pid() -> i32 {
    i32::try_from(std::process::id()).expect("PID")
}

#[test]
fn only_fixed_loopback_https_checks_are_accepted() {
    let target = "https://127.0.0.1:30001/ready";
    for operands in [
        vec![],
        vec!["http://127.0.0.1:30001/ready"],
        vec!["https://example.test:30001/ready"],
        vec!["https://127.0.0.1:30001@remote.test/ready"],
        vec!["https://127.0.0.1:30001/ready?key=secret"],
        vec!["https://127.0.0.1:0/ready"],
        vec!["https://127.0.0.1/ready"],
        vec!["--body", target],
        vec!["--body-api-key-env", "KEY", target],
        vec!["--api-key-env", "", target],
        vec!["--api-key-env", "KEY\0OTHER", target],
        vec![target; 100],
    ] {
        assert!(Plan::new(&Env::default(), &operands).is_err());
    }
    let env = Env::from_pairs([("KEY", "synthetic"), ("UNRELATED", "omitted")]);
    let plan = Plan::new(&env, &["--api-key-env", "KEY", target]).expect("plan");
    assert_eq!(plan.env.get("KEY"), Some("synthetic"));
    assert_eq!(plan.env.get("UNRELATED"), None);
    assert_eq!(
        plan.request,
        format!("--api-key-env\0KEY\0{target}").as_bytes()
    );
}

#[tokio::test]
async fn a_missing_listener_or_an_unexpected_process_cannot_report_success() {
    let name = socket();
    assert!(exchange(&name, pid(), b"test").await.is_err());
    let listener = UnixListener::bind(&name).expect("listen");
    let error = exchange(&name, 0, b"test").await.expect_err("wrong PID");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    let (mut stream, _) = listener.accept().await.expect("accepted");
    let mut sent = Vec::new();
    stream.read_to_end(&mut sent).await.expect("read");
    assert_eq!(sent, b"");
    assert_matches!(request(&[]).await, Err(CliError::Usage));
}

#[tokio::test]
async fn only_a_complete_success_message_is_healthy() {
    for reply in [
        Vec::new(),
        b"o".to_vec(),
        b"ok\n".to_vec(),
        vec![b'x'; MAX_MESSAGE + 1],
    ] {
        let name = socket();
        let listener = UnixListener::bind(&name).expect("listen");
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accepted");
            assert_eq!(read_message(&mut stream).await.expect("request"), b"check");
            stream.write_all(&reply).await.expect("reply");
        });
        assert!(exchange(&name, pid(), b"check").await.is_err());
        task.await.expect("server");
    }
}

#[tokio::test]
async fn busy_or_cancelled_checks_fail_and_the_listener_can_be_replaced() {
    let name = socket();
    let target = "https://127.0.0.1:30001/ready";
    let new_plan = || Plan::new(&Env::default(), &[target]).expect("plan");
    let guard = ContainerProbe::bind(&name, new_plan()).expect("bind");
    assert!(ContainerProbe::bind(&name, new_plan()).is_err());
    let mut clients = Vec::new();
    for _ in 0..MAX_CHECKS {
        clients.push(UnixStream::connect(&name).await.expect("connect"));
    }
    let result = timeout(Duration::from_secs(1), exchange(&name, pid(), b"excess"))
        .await
        .expect("do not queue");
    let error = result.expect_err("busy");
    assert!(!error.to_string().contains("mismatch"));
    drop(guard);
    for mut client in clients {
        assert!(
            timeout(Duration::from_secs(1), read_message(&mut client))
                .await
                .expect("bounded shutdown")
                .is_err()
        );
    }
    timeout(Duration::from_secs(1), async {
        while UnixStream::connect(&name).await.is_ok() {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("listener released");
    let _replacement = ContainerProbe::bind(&name, new_plan()).expect("rebind");
    let error = exchange(&name, pid(), target.as_bytes())
        .await
        .expect_err("CA required");
    assert!(error.to_string().contains("HEALTHCHECK_CA_CERT_FILE"));
}

#[tokio::test]
async fn incomplete_requests_release_capacity_after_the_deadline() {
    let name = socket();
    let plan = Plan::new(&Env::default(), &["https://127.0.0.1:30001/ready"]).expect("plan");
    let _guard = ContainerProbe::bind(&name, plan).expect("bind");
    let mut stalled = UnixStream::connect(&name).await.expect("connect");
    stalled.write_all(b"partial").await.expect("write");
    let mut buf = [0; 1];
    let count = timeout(CLI_TIMEOUT + Duration::from_secs(2), stalled.read(&mut buf))
        .await
        .expect("client deadline")
        .expect("closed");
    assert_eq!(count, 0);
    let error = exchange(&name, pid(), b"wrong")
        .await
        .expect_err("mismatch");
    assert!(error.to_string().contains("target mismatch"));
}

const SERVER_NAME: &str = "container-probe.local";

fn endpoint(healthy: Arc<AtomicBool>, calls: Arc<AtomicUsize>) -> H3 {
    serve_h3(SERVER_NAME, move |request: http::Request<RequestBody>| {
        calls.fetch_add(1, Ordering::SeqCst);
        let authorized = request
            .headers()
            .get("x-api-key")
            .is_some_and(|v| v == "synthetic");
        let status = if !authorized {
            StatusCode::UNAUTHORIZED
        } else if healthy.load(Ordering::SeqCst) {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };
        async move {
            http::Response::builder()
                .status(status)
                .body(Full::new(Bytes::from_static(b"private body")))
                .expect("response")
        }
    })
}

async fn stop(server: H3) {
    let _ = server.stop.send(());
    assert_eq!(server.serving.await.expect("server"), Drained::Complete);
}

async fn assert_mismatch(name: &str, args: &[&str]) {
    for mismatch in [
        args[2].to_owned(),
        args[..3].join("\0"),
        args.join("\0").replace("KEY", "OTHER"),
    ] {
        let error = exchange(name, pid(), mismatch.as_bytes())
            .await
            .expect_err("mismatch");
        assert!(error.to_string().contains("mismatch"));
    }
}

#[tokio::test]
async fn each_trigger_checks_both_ports_and_reloads_trust_without_returning_bodies() {
    let healthy = Arc::new(AtomicBool::new(true));
    let calls = Arc::new(AtomicUsize::new(0));
    let first = endpoint(Arc::new(AtomicBool::new(true)), Arc::clone(&calls));
    let second = endpoint(Arc::clone(&healthy), Arc::clone(&calls));
    let directory = tempfile::tempdir().expect("directory");
    let path = directory.path().join("ca.pem");
    let first_ca = fs::read(&first.certificate).expect("first");
    let trusted = [
        first_ca.clone(),
        fs::read(&second.certificate).expect("second"),
    ]
    .concat();
    fs::write(&path, &trusted).expect("trust both");
    let env = Env::from_pairs([
        ("HEALTHCHECK_CA_CERT_FILE", path.to_str().expect("path")),
        ("HEALTHCHECK_SERVER_NAME", SERVER_NAME),
        ("KEY", "synthetic"),
    ]);
    let ready = format!("https://{}/ready", first.address);
    let health = format!("https://{}/health", second.address);
    let args = ["--api-key-env", "KEY", &ready, &health];
    let name = socket();
    let _guard = ContainerProbe::bind(&name, Plan::new(&env, &args).expect("plan")).expect("bind");
    let message = args.join("\0");
    let run = || exchange(&name, pid(), message.as_bytes());
    assert_mismatch(&name, &args).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let results = tokio::join!(run(), run(), run(), run());
    for result in <[_; 4]>::from(results) {
        result.expect("healthy");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 8);
    healthy.store(false, Ordering::SeqCst);
    let error = run().await.expect_err("second port").to_string();
    assert!(error.contains("503") && error.contains(&health), "{error}");
    assert!(!error.contains("synthetic") && !error.contains("private body"));
    healthy.store(true, Ordering::SeqCst);
    run().await.expect("recovered");
    fs::write(&path, first_ca).expect("remove second CA");
    assert!(run().await.is_err());
    fs::remove_file(&path).expect("remove bundle");
    assert!(run().await.is_err());
    fs::write(&path, trusted).expect("restore");
    run().await.expect("reloaded");
    stop(first).await;
    stop(second).await;
}

#[tokio::test]
async fn a_target_that_never_answers_is_named_within_the_client_deadline() {
    let server = serve_h3(SERVER_NAME, |_| std::future::pending());
    let target = format!("https://{}/health", server.address);
    let env = Env::from_pairs([
        (
            "HEALTHCHECK_CA_CERT_FILE",
            server.certificate.to_str().expect("path"),
        ),
        ("HEALTHCHECK_SERVER_NAME", SERVER_NAME),
    ]);
    let name = socket();
    let plan = Plan::new(&env, &[&target]).expect("plan");
    let _guard = ContainerProbe::bind(&name, plan).expect("bind");
    let error = timeout(CLI_TIMEOUT, exchange(&name, pid(), target.as_bytes()))
        .await
        .expect("reply before the client deadline")
        .expect_err("hung target")
        .to_string();
    assert!(
        error.contains(&target) && error.contains("deadline exceeded"),
        "{error}"
    );
}

const ACCEPT_ERROR_CHILD: &str = "HEALTHPROBE_ACCEPT_ERROR_CHILD";

#[tokio::test]
async fn an_accept_error_does_not_end_the_listener() {
    if std::env::var_os(ACCEPT_ERROR_CHILD).is_none() {
        let script = concat!(
            "ulimit -n 64 && exec \"$0\" --exact ",
            "container::tests::an_accept_error_does_not_end_the_listener"
        );
        let status = std::process::Command::new("sh")
            .args(["-c", script])
            .arg(std::env::current_exe().expect("test binary"))
            .env(ACCEPT_ERROR_CHILD, "1")
            .status()
            .expect("child");
        assert!(status.success());
        return;
    }
    let name = socket();
    let plan = Plan::new(&Env::default(), &["https://127.0.0.1:30001/ready"]).expect("plan");
    let _guard = ContainerProbe::bind(&name, plan).expect("bind");
    let mut files = Vec::new();
    while let Ok(file) = fs::File::open("/dev/null") {
        files.push(file);
    }
    files.pop();
    let client = UnixStream::connect(&name).await.expect("last descriptor");
    sleep(Duration::from_millis(100)).await;
    drop((files, client));
    let error = exchange(&name, pid(), b"wrong")
        .await
        .expect_err("mismatch");
    assert!(error.to_string().contains("target mismatch"), "{error}");
}
