use std::future::{Future, Ready, pending, ready};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use envutil::Env;
use http::HeaderValue;
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::{Barrier, Notify, oneshot};

use super::{CliCommand, ExitCode, USAGE, execute, report};

const KEY_ENV: &str = "HEALTHCHECK_TEST_API_KEY";

type Reply = Ready<Result<Bytes, String>>;

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

async fn run_cli<F, Fut>(args: &[&str], env: &[(&str, &str)], fetch: F) -> (u8, String, String)
where
    F: Fn(String, Option<HeaderValue>) -> Fut + Sync,
    Fut: Future<Output = Result<Bytes, String>> + Send + 'static,
{
    let lookup = Env::from_pairs(env.iter().copied());
    let outcome = execute(&strings(args), &lookup, fetch).await;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = report(outcome, &mut stdout, &mut stderr);
    (
        code.as_u8(),
        String::from_utf8(stdout).expect("stdout"),
        String::from_utf8(stderr).expect("stderr"),
    )
}

fn never(_: String, _: Option<HeaderValue>) -> Reply {
    unreachable!("this command must not fetch")
}

fn answer(body: &'static str) -> impl Fn(String, Option<HeaderValue>) -> Reply + Sync {
    move |_, _| ready(Ok(Bytes::from_static(body.as_bytes())))
}

fn keyed(body: &'static str) -> impl Fn(String, Option<HeaderValue>) -> Reply + Sync {
    move |_, key| {
        let sensitive = key.as_ref().is_some_and(HeaderValue::is_sensitive);
        let matches = key.is_some_and(|key| key == "secret-token");
        ready(if matches && sensitive {
            Ok(Bytes::from_static(body.as_bytes()))
        } else {
            Err("401".to_owned())
        })
    }
}

#[tokio::test]
async fn malformed_arguments_print_the_go_usage_line() {
    for args in [
        &["healthcheck"][..],
        &["healthcheck", "--body", "a", "b"],
        &["healthcheck", "--body"],
        &["healthcheck", "--api-key-env", KEY_ENV],
        &["healthcheck", "--body-api-key-env", KEY_ENV],
    ] {
        let outcome = run_cli(args, &[], never).await;
        assert_eq!(
            outcome,
            (2, String::new(), format!("{USAGE}\n")),
            "{args:?}"
        );
    }
    assert_eq!(
        USAGE,
        "usage: healthcheck <url> [url...]|--api-key-env <env> <url> [url...]|--body <url>|--body-api-key-env <env> <url>"
    );
}

#[tokio::test]
async fn check_outcomes_map_to_exit_codes() {
    let target = "http://service/health";
    assert_eq!(
        run_cli(&["healthcheck", target], &[], answer("")).await,
        (0, String::new(), String::new())
    );
    let failing = |_, _| ready(Err("service unavailable".to_owned()));
    assert_eq!(
        run_cli(&["healthcheck", target], &[], failing).await,
        (
            1,
            String::new(),
            "check http://service/health: service unavailable\n".to_owned()
        )
    );
}

#[tokio::test]
async fn every_target_is_checked_at_the_same_time() {
    let barrier = Arc::new(Barrier::new(3));
    let fetch = |_, _| {
        let barrier = Arc::clone(&barrier);
        async move {
            barrier.wait().await;
            Ok(Bytes::new())
        }
    };
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run_cli(&["healthcheck", "one", "two", "three"], &[], fetch),
    )
    .await
    .expect("all three checks run together");
    assert_eq!(outcome.0, 0);
}

async fn probe(peer: Option<oneshot::Sender<()>>, started: Arc<Notify>) -> Result<Bytes, String> {
    let Some(sender) = peer else {
        started.notified().await;
        return Err("probe failed".to_owned());
    };
    let _held = sender;
    started.notify_one();
    pending().await
}

#[tokio::test]
async fn a_failed_check_cancels_the_others_before_returning() {
    let started = Arc::new(Notify::new());
    let (held, mut released) = oneshot::channel::<()>();
    let held = Mutex::new(Some(held));
    let fetch = |target: String, _| {
        let peer = (target == "peer")
            .then(|| held.lock().expect("held").take())
            .flatten();
        probe(peer, Arc::clone(&started))
    };
    let (code, _, stderr) = run_cli(&["healthcheck", "fail", "peer"], &[], fetch).await;
    assert_eq!((code, stderr.as_str()), (1, "check fail: probe failed\n"));
    assert_eq!(released.try_recv(), Err(TryRecvError::Closed));
}

#[tokio::test]
async fn the_api_key_comes_from_the_named_variable() {
    let env = [(KEY_ENV, "secret-token")];
    let args = ["healthcheck", "--api-key-env", KEY_ENV, "http://x/ready"];
    assert_eq!(run_cli(&args, &env, keyed("")).await.0, 0);
    let padded = [
        "healthcheck",
        "--api-key-env",
        " HEALTHCHECK_TEST_API_KEY ",
        "http://x",
    ];
    assert_eq!(run_cli(&padded, &env, keyed("")).await.0, 0);
    let body = [
        "healthcheck",
        "--body-api-key-env",
        KEY_ENV,
        "http://x/ready",
    ];
    assert_eq!(
        run_cli(&body, &env, keyed("protected body")).await,
        (0, "protected body".to_owned(), String::new())
    );
}

#[tokio::test]
async fn blank_api_key_values_and_names_are_rejected() {
    let args = [
        "healthcheck",
        "--api-key-env",
        KEY_ENV,
        "http://127.0.0.1/ready",
    ];
    let missing = (
        1,
        String::new(),
        "HEALTHCHECK_TEST_API_KEY is empty or not set\n".to_owned(),
    );
    assert_eq!(run_cli(&args, &[(KEY_ENV, " ")], never).await, missing);
    assert_eq!(run_cli(&args, &[], never).await, missing);
    let blank = [
        "healthcheck",
        "--api-key-env",
        " ",
        "http://127.0.0.1/ready",
    ];
    assert_eq!(
        run_cli(&blank, &[], never).await,
        (
            2,
            String::new(),
            "api key env name must not be empty\n".to_owned()
        )
    );
}

#[tokio::test]
async fn body_mode_writes_the_response_and_reports_write_failures() {
    let args = ["healthcheck", "--body", "http://x/ready"];
    assert_eq!(
        run_cli(&args, &[], answer("ready body")).await,
        (0, "ready body".to_owned(), String::new())
    );
    let failing = |_, _| ready(Err("http://x/ready status: 500".to_owned()));
    assert_eq!(
        run_cli(&args, &[], failing).await,
        (1, String::new(), "http://x/ready status: 500\n".to_owned())
    );
    let outcome = execute(&strings(&args), &Env::default(), answer("body")).await;
    let mut stderr = Vec::new();
    let code = report(outcome, &mut Failing, &mut stderr);
    assert_eq!(
        (code, stderr.as_slice()),
        (ExitCode::Failed, &b"write failed\n"[..])
    );
}

struct Failing;

impl std::io::Write for Failing {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("write failed"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn failed_checks_name_the_target_without_its_userinfo() {
    for (target, line) in [
        (
            "http://user:secret@probe.test/ready",
            "check http://probe.test/ready: boom\n",
        ),
        (
            "http://user:secret@pro be.test/ready",
            "check http://pro be.test/ready: boom\n",
        ),
    ] {
        let (code, stdout, stderr) = run_cli(&["healthcheck", target], &[], |_, _| {
            ready(Err::<Bytes, _>("boom".to_owned()))
        })
        .await;
        assert_eq!((code, stdout.as_str(), stderr.as_str()), (1, "", line));
    }
}

#[test]
fn cli_command_parse_distinguishes_syntax_errors_and_modes() {
    let check = CliCommand::parse(&strings(&["healthcheck", "http://a/1", "http://b/2"]))
        .expect("check command");
    assert_eq!(
        check,
        CliCommand::Check {
            targets: strings(&["http://a/1", "http://b/2"]),
            api_key_env: None,
        }
    );
    let body = CliCommand::parse(&strings(&[
        "healthcheck",
        "--body-api-key-env",
        " API_KEY ",
        "https://svc/health",
    ]))
    .expect("body command");
    assert_eq!(
        body,
        CliCommand::Body {
            target: "https://svc/health".to_owned(),
            api_key_env: Some("API_KEY".to_owned()),
        }
    );
    let err = CliCommand::parse(&strings(&[
        "healthcheck",
        "--api-key-env",
        "  ",
        "http://a",
    ]))
    .expect_err("empty env");
    assert_eq!(err.exit_code(), ExitCode::Usage);
}
