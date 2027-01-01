mod cli;
#[cfg(target_os = "linux")]
mod container;
mod execution;
mod probe;
#[cfg(test)]
mod tests;

use std::io::Write;

use envutil::Env;
use tokio::time::Instant;

pub use cli::{CliCommand, CliError, ExitCode};
#[cfg(target_os = "linux")]
pub use container::ContainerProbe;
use execution::{CLI_TIMEOUT, execute};
pub use probe::{
    Cause, ClientError, ClientKey, ClientPool, Error, Settings, TargetUrl, UrlError, fetch,
    redact_raw_target,
};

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
