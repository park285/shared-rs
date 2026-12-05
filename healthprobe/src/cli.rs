#[cfg(test)]
mod tests;

use std::future::Future;
use std::io::Write;

use std::fmt::Display;

use bytes::Bytes;
use envutil::Env;
use http::HeaderValue;
use tokio::task::JoinSet;

use crate::probe::display_target;

const USAGE: &str = "usage: healthcheck <url> [url...]|--api-key-env <env> <url> [url...]|--body <url>|--body-api-key-env <env> <url>";

pub struct Failure {
    code: u8,
    message: String,
}

impl Failure {
    fn usage() -> Self {
        Self {
            code: 2,
            message: USAGE.to_owned(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            code: 1,
            message: message.into(),
        }
    }
}

enum Mode<'a> {
    Check(&'a [String]),
    Body(&'a str),
}

struct Command<'a> {
    key_env: Option<&'a str>,
    mode: Mode<'a>,
}

impl<'a> Command<'a> {
    const fn new(key_env: Option<&'a str>, mode: Mode<'a>) -> Self {
        Self { key_env, mode }
    }
}

fn command(args: &[String]) -> Option<Command<'_>> {
    let operands = args.get(1..)?;
    let (first, rest) = operands.split_first()?;
    let command = match (first.as_str(), rest) {
        ("--api-key-env", [env, targets @ ..]) if !targets.is_empty() => {
            Command::new(Some(env), Mode::Check(targets))
        }
        ("--body", [target]) => Command::new(None, Mode::Body(target)),
        ("--body-api-key-env", [env, target]) => Command::new(Some(env), Mode::Body(target)),
        ("--api-key-env" | "--body" | "--body-api-key-env", _) => return None,
        _ => Command::new(None, Mode::Check(operands)),
    };
    Some(command)
}

fn api_key(name: &str, env: &Env) -> Result<HeaderValue, Failure> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Failure {
            code: 2,
            message: "api key env name must not be empty".to_owned(),
        });
    }
    let value = env
        .get(name)
        .map_err(|error| Failure::failed(crate::render(&error)))?
        .ok_or_else(|| Failure::failed(format!("{name} is empty or not set")))?;
    let mut header = HeaderValue::from_str(&value)
        .map_err(|_| Failure::failed(format!("{name} is not a valid header value")))?;
    header.set_sensitive(true);
    Ok(header)
}

pub async fn execute<F, Fut, E>(
    args: &[String],
    env: &Env,
    fetch: F,
) -> Result<Option<Bytes>, Failure>
where
    F: Fn(String, Option<HeaderValue>) -> Fut + Sync,
    Fut: Future<Output = Result<Bytes, E>> + Send + 'static,
    E: Display + Send + 'static,
{
    let Command { key_env, mode } = command(args).ok_or_else(Failure::usage)?;
    let key = key_env.map(|name| api_key(name, env)).transpose()?;
    match mode {
        Mode::Check(targets) => check_all(targets, key.as_ref(), &fetch)
            .await
            .map(|()| None),
        Mode::Body(target) => fetch(target.to_owned(), key)
            .await
            .map(Some)
            .map_err(|error| Failure::failed(error.to_string())),
    }
}

async fn check_all<F, Fut, E>(
    targets: &[String],
    key: Option<&HeaderValue>,
    fetch: &F,
) -> Result<(), Failure>
where
    F: Fn(String, Option<HeaderValue>) -> Fut + Sync,
    Fut: Future<Output = Result<Bytes, E>> + Send + 'static,
    E: Display + Send + 'static,
{
    let mut checks = JoinSet::new();
    for target in targets {
        let probe = fetch(target.clone(), key.cloned());
        let target = target.clone();
        checks.spawn(async move {
            probe
                .await
                .map(drop)
                .map_err(|error| format!("check {}: {error}", display_target(&target)))
        });
    }
    while let Some(joined) = checks.join_next().await {
        let outcome = joined.unwrap_or_else(|error| match error.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(_) => Err("health check was cancelled".to_owned()),
        });
        if let Err(message) = outcome {
            checks.shutdown().await;
            return Err(Failure::failed(message));
        }
    }
    Ok(())
}

pub fn report(
    outcome: Result<Option<Bytes>, Failure>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    let failure = match outcome {
        Ok(None) => return 0,
        Ok(Some(body)) => match stdout.write_all(&body).and_then(|()| stdout.flush()) {
            Ok(()) => return 0,
            Err(error) => Failure::failed(error.to_string()),
        },
        Err(failure) => failure,
    };
    if writeln!(stderr, "{}", failure.message).is_err() {
        return 1;
    }
    failure.code
}
