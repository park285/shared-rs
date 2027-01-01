use std::collections::HashMap;
use std::mem;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use envutil::{Env, Error as EnvError};
use iris_h3::{Client, ClientConfig, ClientEndpoint, ClientOptions};
use tokio::sync::OnceCell;
use tokio::task::JoinSet;

pub(super) const CA_CERT_FILE_ENV: &str = "HEALTHCHECK_CA_CERT_FILE";

pub(super) const SERVER_NAME_ENV: &str = "HEALTHCHECK_SERVER_NAME";

pub(super) const CLIENT_CERT_FILE_ENV: &str = "HEALTHCHECK_CLIENT_CERT_FILE";

pub(super) const CLIENT_KEY_FILE_ENV: &str = "HEALTHCHECK_CLIENT_KEY_FILE";

#[cfg(target_os = "linux")]
pub const SETTINGS_ENV: [&str; 4] = [
    CA_CERT_FILE_ENV,
    SERVER_NAME_ENV,
    CLIENT_CERT_FILE_ENV,
    CLIENT_KEY_FILE_ENV,
];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClientKey {
    pub host: String,
    pub port: u16,
    pub server_name: Option<String>,
}

impl ClientKey {
    pub fn new(host: &str, port: u16, server_name: Option<&str>) -> Self {
        Self {
            host: host.to_owned(),
            port,
            server_name: server_name.map(str::to_owned),
        }
    }
}

pub(super) type ClientMap = HashMap<ClientKey, Arc<Client>>;

#[derive(Debug, Default)]
pub struct ClientPool {
    clients: Mutex<ClientMap>,
    endpoint: Option<ClientEndpoint>,
}

impl ClientPool {
    pub fn get_or_create(&self, key: ClientKey, config: &ClientConfig) -> Arc<Client> {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(clients.entry(key).or_insert_with_key(|key| {
            let mut options = ClientOptions::new(key.host.clone(), key.port);
            options.server_name.clone_from(&key.server_name);
            Arc::new(match &self.endpoint {
                Some(endpoint) => endpoint.client(config.clone(), options),
                None => Client::new(config.clone(), options),
            })
        }))
    }

    pub fn len(&self) -> usize {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub async fn close(&self) {
        let drained = mem::take(&mut *self.clients.lock().unwrap_or_else(PoisonError::into_inner));
        let mut closing = JoinSet::new();
        for client in drained.into_values() {
            closing.spawn(async move { client.close().await });
        }
        while closing.join_next().await.is_some() {}
    }
}

#[derive(Debug)]
pub struct Settings {
    pub(super) ca_file: Option<PathBuf>,
    pub(super) server_name: Option<String>,
    pub(super) client_identity: bool,
    pub(super) h3: OnceCell<ClientConfig>,
    pub(super) pool: ClientPool,
}

impl Settings {
    pub fn from_env(env: &Env) -> Result<Self, EnvError> {
        Ok(Self {
            ca_file: env.path(CA_CERT_FILE_ENV),
            server_name: env.parse::<String>(SERVER_NAME_ENV)?,
            client_identity: env.parse::<String>(CLIENT_CERT_FILE_ENV)?.is_some()
                || env.parse::<String>(CLIENT_KEY_FILE_ENV)?.is_some(),
            h3: OnceCell::new(),
            pool: ClientPool::default(),
        })
    }

    pub(crate) fn with_endpoint(mut self, endpoint: Option<&ClientEndpoint>) -> Self {
        self.pool.endpoint = endpoint.cloned();
        self
    }

    pub const fn pool(&self) -> &ClientPool {
        &self.pool
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}
