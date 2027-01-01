use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use envutil::Env;
use http::HeaderValue;
use iris_h3::ClientEndpoint;
use tokio::time::Instant;

use super::cli;
use super::cli::{CliError, render};
use super::probe::{Settings, fetch};

pub const CLI_TIMEOUT: Duration = Duration::from_secs(4);

pub async fn execute(
    args: &[String],
    env: &Env,
    endpoint: Option<&ClientEndpoint>,
    deadline: Instant,
) -> Result<Option<Bytes>, CliError> {
    let settings = Arc::new(
        Settings::from_env(env)
            .map_err(|error| CliError::Failed(render(&error)))?
            .with_endpoint(endpoint),
    );
    let fetch = |target: String, key: Option<HeaderValue>| {
        let settings = Arc::clone(&settings);
        async move {
            fetch(&target, key.as_ref(), &settings, deadline)
                .await
                .map_err(|error| format!("fetch URL: {}", render(&error)))
        }
    };
    let outcome = cli::execute(args, env, fetch).await;
    settings.close().await;
    outcome
}
