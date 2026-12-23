mod cli;
#[cfg(target_os = "linux")]
mod container;
mod probe;
#[cfg(test)]
mod tests;

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use envutil::Env;
use http::HeaderValue;
use iris_h3::ClientEndpoint;
use tokio::time::Instant;

pub use cli::{CliCommand, CliError, ExitCode};
#[cfg(target_os = "linux")]
pub use container::ContainerProbe;
pub use probe::{
    Cause, ClientError, ClientKey, ClientPool, Error, Settings, TargetUrl, UrlError, fetch,
    redact_raw_target,
};

const CLI_TIMEOUT: Duration = Duration::from_secs(4);

pub fn run_main(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> ExitCode {
    run_with(args, &Env::from_process(), out, err)
}

fn run_with(args: &[String], env: &Env, out: &mut dyn Write, err: &mut dyn Write) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let failure = CliError::Failed(format!("start runtime: {error}"));
            return cli::report(Err(failure), out, err);
        }
    };
    let outcome = runtime.block_on(async {
        #[cfg(target_os = "linux")]
        if let [_, flag, operands @ ..] = args
            && flag == "--container"
        {
            return container::request(operands).await.map(|()| None);
        }
        execute(args, env, None, Instant::now() + CLI_TIMEOUT).await
    });
    runtime.shutdown_background();
    cli::report(outcome, out, err)
}

async fn execute(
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
    let opened = Arc::clone(&settings);
    let fetch = move |target: String, key: Option<HeaderValue>| {
        let settings = Arc::clone(&settings);
        async move {
            fetch(&target, key.as_ref(), &settings, deadline)
                .await
                .map_err(|error| format!("fetch URL: {}", render(&error)))
        }
    };
    let outcome = cli::execute(args, env, fetch).await;
    opened.close().await;
    outcome
}

fn render(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}
