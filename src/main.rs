mod convert;
mod poll;
mod service;
#[cfg(test)]
mod service_tests;

use std::error::Error;
use std::path::Path;
use std::sync::Arc;

use onscreen_model::s2sm::ServiceManager;
use onscreen_model::types::services::onscreen::{Config, Model as ModelMessage};
use onscreen_poll::credentials::{cluster_client, Endpoints, ExternalIdentity, GcpCredentials, ServiceAccount, SERVICE_ACCOUNT_DIR};
use onscreen_poll::http::{Credential, Http};
use onscreen_poll::{Clients, Poller};

use crate::poll::{Polling, Store};
use crate::service::{Board, OnScreenLifecycle};

/// Well inside the generated Watch's idle timeout for a signed-in user (30 seconds).
const HEARTBEAT_SECONDS: u64 = 10;

#[tokio::main]
async fn main() {
    // The chassis logger, not a tracing_subscriber of our own: tracing allows one global subscriber per
    // process, and the chassis's is the redacting one.
    if let Err(e) = logger::install_bootstrap() {
        eprintln!("FATAL: could not install the redacting logger: {e}");
        std::process::exit(1);
    }

    if let Err(e) = run().await {
        tracing::error!(error = %e, "onscreen failed");
        let mut source = e.source();
        while let Some(cause) = source {
            tracing::error!(cause = %cause, "caused by");
            source = cause.source();
        }
        std::process::exit(1);
    }
}

/// The service's state root in kernel: each poll's model goes there, and comes back to the board as kernel delivers it.
struct Kernel(Arc<ServiceManager>);

#[async_trait::async_trait]
impl Store for Kernel {
    async fn set(&self, model: ModelMessage) -> Result<(), String> {
        self.0.state_clients().services().on_screen_state().model().set(model).await.map(|_| ()).map_err(|e| e.to_string())
    }
}

/// The service's own identity, for the workload identity federation the credentials start from.
struct Identity(Arc<ServiceManager>);

#[async_trait::async_trait]
impl ExternalIdentity for Identity {
    async fn token_for_external(&self, audience: &str) -> Result<String, onscreen_poll::http::Error> {
        // trace: unrelated: the token it is exchanged for is cached and shared by every poll.
        self.0
            .token_for_external(audience)
            .await
            .map_err(|e| onscreen_poll::http::Error(format!("the service's external token: {e}")))
    }
}

/// The pollers' clients: GitHub's and GitLab's through the platform's credentials; the cluster's through the pod's
/// service account, when the service runs in a cluster (out of one, the cluster shows stale, "no credential").
fn clients(credentials: &Arc<GcpCredentials>) -> Clients {
    let ca = Path::new(SERVICE_ACCOUNT_DIR).join("ca.crt");
    let (cluster, cluster_cred) = match cluster_client(&ca.to_string_lossy()) {
        Ok(client) => {
            let token_path = Path::new(SERVICE_ACCOUNT_DIR).join("token").to_string_lossy().into_owned();
            (Http::new(client), Some(Arc::new(ServiceAccount { token_path }) as Arc<dyn Credential>))
        }
        Err(e) => {
            tracing::warn!(error = %e, "no cluster credential: the cluster is not read");
            (Http::new(reqwest::Client::new()), None)
        }
    };
    Clients {
        github: Http::new(reqwest::Client::new()),
        github_cred: Some(credentials.github()),
        gitlab: Http::new(reqwest::Client::new()),
        gitlab_cred: Some(credentials.gitlab()),
        cluster,
        cluster_cred,
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    // ServiceManager::new() reads BOOTSTRAP_CONFIG, connects to kernel over mTLS and returns once the service has its
    // identity and config; sm.run() serves the generated surface, behind the generated door, until shutdown.
    let sm = Arc::new(ServiceManager::new().await?);
    let board = Arc::new(Board::new(poll::now()));

    // The Watch is served from kernel state: every model kernel delivers is published to the board, the one it holds
    // already (a restart's) first.
    let state = sm.state_clients().services().on_screen_state().model();
    let feed = board.clone();
    state.on_change(Arc::new(move |model: &ModelMessage| feed.publish_state(model)));
    if let Some(model) = state.get() {
        board.publish_state(&model);
    }

    let credentials = Arc::new(GcpCredentials::new(Arc::new(Identity(sm.clone())), Endpoints::default()));
    let poller = Poller::new(poll::settings(&Config::default()), clients(&credentials));
    let polling = Arc::new(Polling::new(poller, credentials));
    tokio::spawn(polling.clone().run(Arc::new(Kernel(sm.clone())), board.clone()));
    // The Watch's heartbeat (Board::tick).
    let heartbeat = board.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(HEARTBEAT_SECONDS));
        loop {
            every.tick().await;
            heartbeat.tick(poll::now());
        }
    });

    sm.run(Arc::new(OnScreenLifecycle::new(board, polling))).await
}
