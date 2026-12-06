mod cli;
mod probe;
#[cfg(test)]
mod tests;

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use envutil::Env;
use http::HeaderValue;
use tokio::time::Instant;

pub use cli::{CliCommand, CliError, ExitCode};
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
    let settings = match Settings::from_env(env) {
        Ok(settings) => Arc::new(settings),
        Err(error) => return cli::report(Err(CliError::Failed(render(&error))), out, err),
    };
    let deadline = Instant::now() + CLI_TIMEOUT;
    let opened = Arc::clone(&settings);
    let fetch = move |target: String, key: Option<HeaderValue>| {
        let settings = Arc::clone(&settings);
        async move {
            fetch(&target, key.as_ref(), &settings, deadline)
                .await
                .map_err(|error| format!("fetch URL: {}", render(&error)))
        }
    };
    let outcome = runtime.block_on(async {
        let outcome = cli::execute(args, env, fetch).await;
        opened.close().await;
        outcome
    });
    runtime.shutdown_background();
    cli::report(outcome, out, err)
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
