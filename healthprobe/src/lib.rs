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

use crate::cli::Failure;
use crate::probe::Settings;

const CLI_TIMEOUT: Duration = Duration::from_secs(4);

pub fn run_main(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    run_with(args, &Env::from_process(), stdout, stderr)
}

fn run_with(args: &[String], env: &Env, stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let failure = Failure::failed(format!("start runtime: {error}"));
            return cli::report(Err(failure), stdout, stderr);
        }
    };
    let settings = match Settings::from_env(env) {
        Ok(settings) => Arc::new(settings),
        Err(error) => return cli::report(Err(Failure::failed(render(&error))), stdout, stderr),
    };
    let deadline = Instant::now() + CLI_TIMEOUT;
    let opened = Arc::clone(&settings);
    let fetch = move |target: String, key: Option<HeaderValue>| {
        let settings = Arc::clone(&settings);
        async move {
            probe::fetch(&target, key.as_ref(), &settings, deadline)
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
    cli::report(outcome, stdout, stderr)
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
