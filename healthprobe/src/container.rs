#[cfg(test)]
mod tests;

use std::fs;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::time::Duration;

use envutil::Env;
use iris_h3::ClientEndpoint;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, sleep, timeout};

use crate::probe::{SETTINGS_ENV, TargetUrl};
use crate::{
    cli::{CliCommand, CliError},
    execution::{CLI_TIMEOUT, execute},
};

const SOCKET: &str = "\0iris-healthprobe-v1";
const MAX_CHECKS: usize = 4;
const MAX_MESSAGE: usize = 1024;
const SUCCESS: &[u8] = b"ok";
const ACCEPT_RETRY: Duration = Duration::from_secs(1);
const CHECK_BUDGET: Duration = Duration::from_millis(3750);
const _: () = assert!(CHECK_BUDGET.as_millis() < CLI_TIMEOUT.as_millis());

#[must_use]
#[derive(Debug)]
pub struct ContainerProbe {
    task: JoinHandle<()>,
}

impl ContainerProbe {
    pub fn start(env: &Env, operands: &[&str]) -> io::Result<Option<Self>> {
        if std::process::id() != 1 {
            return Ok(None);
        }
        let plan = Plan::new(env, operands)?;
        Self::bind(SOCKET, plan).map(Some)
    }

    fn bind(socket: &str, plan: Plan) -> io::Result<Self> {
        let listener = UnixListener::bind(socket)?;
        let endpoint = ClientEndpoint::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let uid = fs::metadata("/proc/self")?.uid();
        let task = tokio::spawn(serve(listener, Arc::new(plan), uid, endpoint));
        Ok(Self { task })
    }
}

impl Drop for ContainerProbe {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Plan {
    args: Vec<String>,
    request: Vec<u8>,
    env: Env,
}

fn loopback_target(raw: &str) -> bool {
    let Ok(target) = TargetUrl::parse(raw) else {
        return false;
    };
    target.is_https()
        && target.host() == "127.0.0.1"
        && target.uri().port_u16().is_some_and(|port| port != 0)
        && !raw.contains(['@', '?'])
}

impl Plan {
    fn new(env: &Env, operands: &[&str]) -> io::Result<Self> {
        let invalid =
            || io::Error::new(io::ErrorKind::InvalidInput, "invalid container healthcheck");
        let args: Vec<_> = std::iter::once("healthcheck")
            .chain(operands.iter().copied())
            .map(str::to_owned)
            .collect();
        let CliCommand::Check {
            targets,
            api_key_env,
        } = CliCommand::parse(&args).map_err(|_| invalid())?
        else {
            return Err(invalid());
        };
        let request = operands.join("\0").into_bytes();
        if request.len() > MAX_MESSAGE
            || operands.iter().any(|arg| arg.contains('\0'))
            || !targets.iter().all(|raw| loopback_target(raw))
        {
            return Err(invalid());
        }
        let names = SETTINGS_ENV.into_iter().chain(api_key_env.as_deref());
        let env = Env::from_pairs(names.filter_map(|name| env.var_os(name).map(|v| (name, v))));
        Ok(Self { args, request, env })
    }

    async fn check(
        &self,
        mut stream: UnixStream,
        endpoint: &ClientEndpoint,
        deadline: Instant,
    ) -> io::Result<()> {
        if read_message(&mut stream).await? != self.request {
            return stream
                .write_all(b"container healthcheck target mismatch")
                .await;
        }
        match execute(&self.args, &self.env, Some(endpoint), deadline).await {
            Ok(None) => stream.write_all(SUCCESS).await,
            Ok(Some(_)) => stream.write_all(b"unexpected body mode").await,
            Err(error) => {
                stream
                    .write_all(format!("check failed: {error}").as_bytes())
                    .await
            }
        }
    }
}

async fn accept(listener: &UnixListener) -> UnixStream {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => return stream,
            Err(error) => {
                eprintln!("container healthcheck accept failed: {error}");
                sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

async fn serve(listener: UnixListener, plan: Arc<Plan>, uid: u32, endpoint: ClientEndpoint) {
    let mut checks = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            result = checks.join_next(), if !checks.is_empty() => {
                if let Some(Err(error)) = result {
                    eprintln!("container healthcheck task failed: {error}");
                }
            }
            stream = accept(&listener) => {
                if checks.len() >= MAX_CHECKS || !stream.peer_cred().is_ok_and(|peer| {
                    peer.uid() == uid && peer.pid().is_some_and(|pid| pid > 0)
                }) {
                    continue;
                }
                let deadline = Instant::now() + CHECK_BUDGET;
                let plan = Arc::clone(&plan);
                let endpoint = endpoint.clone();
                checks.spawn(async move {
                    let _ = timeout(CLI_TIMEOUT, plan.check(stream, &endpoint, deadline)).await;
                });
            }
        }
    }
}

async fn read_message(stream: &mut UnixStream) -> io::Result<Vec<u8>> {
    let mut message = Vec::new();
    stream
        .take((MAX_MESSAGE + 1) as u64)
        .read_to_end(&mut message)
        .await?;
    if message.is_empty() || message.len() > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid healthcheck message",
        ));
    }
    Ok(message)
}

pub async fn request(operands: &[String]) -> Result<(), CliError> {
    if operands.is_empty() {
        return Err(CliError::Usage);
    }
    let message = operands.join("\0");
    if message.len() > MAX_MESSAGE {
        return Err(CliError::Usage);
    }
    timeout(CLI_TIMEOUT, exchange(SOCKET, 1, message.as_bytes()))
        .await
        .map_err(|_| CliError::Failed("container healthcheck timed out".into()))?
        .map_err(|error| CliError::Failed(format!("container healthcheck: {error}")))
}

async fn exchange(socket: &str, pid: i32, message: &[u8]) -> io::Result<()> {
    let mut stream = UnixStream::connect(socket).await?;
    if stream.peer_cred()?.pid() != Some(pid) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected healthcheck server",
        ));
    }
    stream.write_all(message).await?;
    stream.shutdown().await?;
    let reply = read_message(&mut stream).await?;
    if reply == SUCCESS {
        Ok(())
    } else {
        Err(io::Error::other(String::from_utf8_lossy_owned(reply)))
    }
}
