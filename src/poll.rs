//! The poll loop: once a poll interval (Config's, a minute by default), the three sources are read (onscreen-poll), the
//! model of their last good reads is built (onscreen-core) and written to kernel state, which delivers it back to the
//! board (src/service.rs). Nothing is polled before Config names what to poll.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use onscreen_model::types::services::onscreen::{Config, Model as ModelMessage};
use onscreen_poll::credentials::{GcpCredentials, Sources};
use onscreen_poll::{Poller, Settings, CLUSTER_API, GITHUB_API, GITLAB_API};
use tokio::sync::{Mutex, Notify};

use crate::convert;
use crate::service::Board;

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Where the model goes: the service's state root in kernel (OnScreenState.model), or a test's.
#[async_trait::async_trait]
pub trait Store: Send + Sync {
    async fn set(&self, model: ModelMessage) -> Result<(), String>;
}

/// What Config sets for the pollers.
pub fn settings(cfg: &Config) -> Settings {
    Settings {
        model: onscreen_core::Config {
            jody: cfg.jody_login.clone(),
            looper_project: cfg.looper_project.clone(),
            stale_after_seconds: cfg.stale_after_seconds as i64,
        },
        github_api: GITHUB_API.to_string(),
        github_org: cfg.github_org.clone(),
        gitlab_api: GITLAB_API.to_string(),
        gitlab_projects: cfg.gitlab_projects.clone(),
        cluster_api: CLUSTER_API.to_string(),
        cluster_namespaces: cfg.cluster_namespaces.clone(),
    }
}

/// The credentials' sources Config names (names only: Config holds no secret).
pub fn sources(cfg: &Config) -> Sources {
    Sources {
        wif_provider: cfg.wif_provider.clone(),
        wif_audience: cfg.wif_audience.clone(),
        service_account: cfg.service_account.clone(),
        github_app_key: cfg.github_app_key.clone(),
        github_app_id: cfg.github_app_id,
        github_installation_id: cfg.github_installation_id,
        gitlab_token_secret: cfg.gitlab_token_secret.clone(),
    }
}

pub struct Polling {
    poller: Mutex<Poller>,
    credentials: Arc<GcpCredentials>,
    interval_seconds: AtomicU64,
    configured: AtomicBool,
    config_seen: Notify,
}

impl Polling {
    pub fn new(poller: Poller, credentials: Arc<GcpCredentials>) -> Self {
        Polling {
            poller: Mutex::new(poller),
            credentials,
            interval_seconds: AtomicU64::new(60),
            configured: AtomicBool::new(false),
            config_seen: Notify::new(),
        }
    }

    /// Applies Config. Credentials that name some sources but not all, or a name not of its kind, are refused, and the
    /// last good Config stays.
    pub async fn configure(&self, cfg: &Config) -> Result<(), String> {
        let sources = sources(cfg).check()?;
        self.credentials.configure(sources);
        self.poller.lock().await.configure(settings(cfg));
        self.interval_seconds.store(cfg.poll_interval_seconds.max(1) as u64, Ordering::Relaxed);
        self.configured.store(true, Ordering::Release);
        self.config_seen.notify_waiters();
        Ok(())
    }

    /// One poll: the model of the sources' last good reads, written to the store. When the store refuses it (kernel
    /// unreachable), the board is given it directly, so this instance's watchers still see each poll and its sources'
    /// freshness; the next write that succeeds is delivered as any other.
    pub async fn once(&self, store: &dyn Store, board: &Board, now: i64) {
        let model = self.poller.lock().await.poll(now).await;
        // trace: unrelated: the poll runs on a timer, caused by no request.
        if let Err(e) = store.set(convert::model(&model)).await {
            tracing::warn!(error = %e, "could not write the model to kernel state; serving it from this instance");
            board.publish(model);
        }
    }

    /// Polls until the process ends: the first once Config has come, then once a poll interval.
    pub async fn run(self: Arc<Self>, store: Arc<dyn Store>, board: Arc<Board>) {
        loop {
            let seen = self.config_seen.notified();
            if self.configured.load(Ordering::Acquire) {
                break;
            }
            seen.await;
        }
        loop {
            self.once(store.as_ref(), &board, now()).await;
            tokio::time::sleep(Duration::from_secs(self.interval_seconds.load(Ordering::Relaxed))).await;
        }
    }
}
