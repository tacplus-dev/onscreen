// onscreen-poll: reads GitHub, GitLab and the cluster, read-only, and builds the
// model from the last good read of each (#1). See Cargo.toml.

pub mod credentials;
pub mod http;
pub mod sources;

use std::sync::Arc;

use onscreen_core::freshness::Tracker;
use onscreen_core::model::{Model, Source};
use onscreen_core::sources::Inputs;
use onscreen_core::Config;

use crate::http::{Credential, Error, Http};

pub const GITHUB_API: &str = "https://api.github.com";
pub const GITLAB_API: &str = "https://gitlab.com/api/v4";
pub const CLUSTER_API: &str = "https://kubernetes.default.svc";

// GitHub's polls stop while fewer requests than this are left of the hour (a poll
// of every repository costs up to six per repository, less every page that is
// unchanged), and the source shows stale until the limit resets.
pub const GITHUB_FLOOR: i64 = 500;

pub struct Settings {
    pub model: Config,
    pub github_api: String,
    pub github_org: String,
    pub gitlab_api: String,
    pub gitlab_projects: Vec<String>,
    pub cluster_api: String,
    pub cluster_namespaces: Vec<String>,
}

// Each source's client and credential; a source with no credential (Config names
// none yet) is not read, and shows stale with that reason.
pub struct Clients {
    pub github: Http,
    pub github_cred: Option<Arc<dyn Credential>>,
    pub gitlab: Http,
    pub gitlab_cred: Option<Arc<dyn Credential>>,
    pub cluster: Http,
    pub cluster_cred: Option<Arc<dyn Credential>>,
}

pub struct Poller {
    settings: Settings,
    clients: Clients,
    tracker: Tracker,
    last: Inputs,
}

impl Poller {
    pub fn new(settings: Settings, clients: Clients) -> Poller {
        Poller { settings, clients, tracker: Tracker::default(), last: Inputs::default() }
    }

    // New settings (a Config change): the next poll reads by them, and each source's
    // last good read and freshness stay until it does.
    pub fn configure(&mut self, settings: Settings) {
        self.settings = settings;
    }

    // One poll of the three sources at once; the model of the last good read of
    // each, and every source's freshness.
    pub async fn poll(&mut self, now: i64) -> Model {
        let s = &self.settings;
        let c = &self.clients;
        let github = async {
            let cred = c.github_cred.as_deref().ok_or_else(|| Error("GitHub: no credential configured".into()))?;
            if let Some(rate) = c.github.rate_limit() {
                if rate.remaining < GITHUB_FLOOR && now < rate.reset {
                    return Err(Error(format!(
                        "GitHub: rate limit, {} requests left until {}",
                        rate.remaining, rate.reset
                    )));
                }
            }
            sources::github(&c.github, &s.github_api, &s.github_org, cred).await
        };
        let gitlab = async {
            let cred = c.gitlab_cred.as_deref().ok_or_else(|| Error("GitLab: no credential configured".into()))?;
            sources::gitlab(&c.gitlab, &s.gitlab_api, &s.gitlab_projects, cred).await
        };
        let cluster = async {
            let cred = c.cluster_cred.as_deref().ok_or_else(|| Error("cluster: no credential configured".into()))?;
            sources::cluster(&c.cluster, &s.cluster_api, &s.cluster_namespaces, cred).await
        };
        let (github, gitlab, cluster) = tokio::join!(github, gitlab, cluster);
        record(&mut self.tracker, &mut self.last.github, Source::Github, github, now);
        record(&mut self.tracker, &mut self.last.gitlab, Source::Gitlab, gitlab, now);
        record(&mut self.tracker, &mut self.last.cluster, Source::Cluster, cluster, now);
        let fresh = self.tracker.snapshot(now, s.model.stale_after_seconds);
        onscreen_core::build(&self.last, fresh, &s.model, now)
    }
}

fn record<T>(tracker: &mut Tracker, last: &mut Option<T>, source: Source, read: Result<T, Error>, now: i64) {
    match read {
        Ok(v) => {
            *last = Some(v);
            tracker.success(source, now);
        }
        Err(e) => tracker.failure(source, now, &e.0),
    }
}
