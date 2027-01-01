#[cfg(test)]
mod tests;

use std::fmt::Display;
use std::future::Future;
use std::io::Write;
use std::process::Termination;

use bytes::Bytes;
use envutil::Env;
use http::HeaderValue;
use tokio::task::JoinSet;

use crate::probe::redact_raw_target;

const USAGE: &str = "usage: healthcheck [--container] [--api-key-env <env>] <url> [url...]|--body <url>|--body-api-key-env <env> <url>";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCode {
    Success = 0,
    Failed = 1,
    Usage = 2,
}

impl ExitCode {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

impl From<ExitCode> for u8 {
    fn from(code: ExitCode) -> Self {
        code.as_u8()
    }
}

impl From<ExitCode> for std::process::ExitCode {
    fn from(code: ExitCode) -> Self {
        Self::from(code.as_u8())
    }
}

impl Termination for ExitCode {
    fn report(self) -> std::process::ExitCode {
        self.into()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{USAGE}")]
    Usage,
    #[error("api key env name must not be empty")]
    EmptyApiKeyEnv,
    #[error("{0}")]
    Failed(String),
}

impl CliError {
    pub const fn exit_code(&self) -> ExitCode {
        match self {
            Self::Usage | Self::EmptyApiKeyEnv => ExitCode::Usage,
            Self::Failed(_) => ExitCode::Failed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliCommand {
    Check {
        targets: Vec<String>,
        api_key_env: Option<String>,
    },
    Body {
        target: String,
        api_key_env: Option<String>,
    },
}

fn clean_env_name(name: &str) -> Result<String, CliError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CliError::EmptyApiKeyEnv);
    }
    Ok(trimmed.to_owned())
}

impl CliCommand {
    pub fn parse(args: &[String]) -> Result<Self, CliError> {
        let operands = args.get(1..).ok_or(CliError::Usage)?;
        let (first, rest) = operands.split_first().ok_or(CliError::Usage)?;
        match (first.as_str(), rest) {
            ("--api-key-env", [env, targets @ ..]) if !targets.is_empty() => Ok(Self::Check {
                targets: targets.to_vec(),
                api_key_env: Some(clean_env_name(env)?),
            }),
            ("--body", [target]) => Ok(Self::Body {
                target: target.clone(),
                api_key_env: None,
            }),
            ("--body-api-key-env", [env, target]) => Ok(Self::Body {
                target: target.clone(),
                api_key_env: Some(clean_env_name(env)?),
            }),
            ("--api-key-env" | "--body" | "--body-api-key-env", _) => Err(CliError::Usage),
            _ => Ok(Self::Check {
                targets: operands.to_vec(),
                api_key_env: None,
            }),
        }
    }

    fn api_key_env(&self) -> Option<&str> {
        match self {
            Self::Check { api_key_env, .. } | Self::Body { api_key_env, .. } => {
                api_key_env.as_deref()
            }
        }
    }
}

fn api_key(name: &str, env: &Env) -> Result<HeaderValue, CliError> {
    let value = env.require(name).map_err(|error| match error {
        envutil::Error::Missing { .. } => CliError::Failed(format!("{name} is empty or not set")),
        other => CliError::Failed(render(&other)),
    })?;
    let mut header = HeaderValue::from_str(value)
        .map_err(|_| CliError::Failed(format!("{name} is not a valid header value")))?;
    header.set_sensitive(true);
    Ok(header)
}

pub async fn execute<F, Fut, E>(
    args: &[String],
    env: &Env,
    fetch: F,
) -> Result<Option<Bytes>, CliError>
where
    F: Fn(String, Option<HeaderValue>) -> Fut + Sync,
    Fut: Future<Output = Result<Bytes, E>> + Send + 'static,
    E: Display + Send + 'static,
{
    let command = CliCommand::parse(args)?;
    let key = command
        .api_key_env()
        .map(|name| api_key(name, env))
        .transpose()?;
    match command {
        CliCommand::Check { targets, .. } => check_all(targets, key.as_ref(), &fetch)
            .await
            .map(|()| None),
        CliCommand::Body { target, .. } => fetch(target, key)
            .await
            .map(Some)
            .map_err(|error| CliError::Failed(error.to_string())),
    }
}

async fn check_all<F, Fut, E>(
    targets: Vec<String>,
    key: Option<&HeaderValue>,
    fetch: &F,
) -> Result<(), CliError>
where
    F: Fn(String, Option<HeaderValue>) -> Fut + Sync,
    Fut: Future<Output = Result<Bytes, E>> + Send + 'static,
    E: Display + Send + 'static,
{
    let mut checks = JoinSet::new();
    for target in targets {
        let probe = fetch(target.clone(), key.cloned());
        checks.spawn(async move {
            probe
                .await
                .map(drop)
                .map_err(|error| format!("check {}: {error}", redact_raw_target(&target)))
        });
    }
    while let Some(joined) = checks.join_next().await {
        let outcome = joined.unwrap_or_else(|error| match error.try_into_panic() {
            Ok(payload) => std::panic::resume_unwind(payload),
            Err(_) => Err("health check was cancelled".to_owned()),
        });
        if let Err(message) = outcome {
            checks.shutdown().await;
            return Err(CliError::Failed(message));
        }
    }
    Ok(())
}

pub fn report(
    outcome: Result<Option<Bytes>, CliError>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> ExitCode {
    let failure = match outcome {
        Ok(None) => return ExitCode::Success,
        Ok(Some(body)) => match out.write_all(&body).and_then(|()| out.flush()) {
            Ok(()) => return ExitCode::Success,
            Err(error) => CliError::Failed(error.to_string()),
        },
        Err(failure) => failure,
    };
    if writeln!(err, "{failure}").is_err() {
        return ExitCode::Failed;
    }
    failure.exit_code()
}

pub fn render(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}
