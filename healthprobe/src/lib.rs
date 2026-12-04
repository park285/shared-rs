mod cli;
mod probe;
#[cfg(test)]
mod tests;

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use http::HeaderValue;
use tokio::time::Instant;

use crate::cli::Failure;
use crate::probe::Settings;

const CLI_TIMEOUT: Duration = Duration::from_secs(4);

type Lookup<'a> = dyn Fn(&str) -> Option<String> + Sync + 'a;

pub fn run_main(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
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
    let env = |name: &str| std::env::var(name).ok();
    let settings = Arc::new(Settings::from_env(&env));
    let deadline = Instant::now() + CLI_TIMEOUT;
    let fetch = move |target: String, key: Option<HeaderValue>| {
        let settings = Arc::clone(&settings);
        async move {
            probe::fetch(&target, key.as_ref(), &settings, deadline)
                .await
                .map_err(|error| format!("fetch URL: {error}"))
        }
    };
    let outcome = runtime.block_on(cli::execute(args, &env, fetch));
    runtime.shutdown_background();
    cli::report(outcome, stdout, stderr)
}
