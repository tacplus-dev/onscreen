//! The OnScreen service. The ServiceManager serves what tacplus generates from proto/services/onscreen.proto: the
//! Watch and Get (#1) behind the generated door, and its config watch. The model they serve is the one kernel state
//! holds: each poll writes it there (src/poll.rs), and each change of it kernel delivers is published to the board's
//! feed, from which every Watch gets its snapshot and then the changes. The Watch is tacplus's WATCH collection: the
//! handler hands the generated wrapper a WatchSource (the snapshot, its revision and the feed of changes after it), and
//! the wrapper frames the envelope and keeps the replay ring the changes resume from.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, RwLock};

use collection::{WatchSource, WatchStream};
use onscreen_core::freshness;
use onscreen_core::model::{Freshness, Model, Source};
use onscreen_core::watch::Hub;
use onscreen_model::s2sm::internal::grpc::servers::services::onscreen::on_screen::OnScreenHandler;
use onscreen_model::types::services::onscreen::{
    Changes, Config, GetRequest, GetResponse, Link, Model as ModelMessage, WatchRequest,
};
use servicemanager::auth::Caller;
use tokio::sync::broadcast::error::RecvError;
use tonic::Status;

use crate::convert;
use crate::poll::Polling;

/// How many revisions the feed of changes may fall behind the board before it is ended (the generated replay ring
/// reads it as they come, so it never should).
const FEED_CAPACITY: usize = 1024;

/// The model as the Watch and Get serve it, and who may read it.
pub struct Board {
    hub: Hub,
    allowed: RwLock<Vec<String>>,
    stale_after_seconds: AtomicI64,
}

impl Board {
    /// A board before any model: every source never read, so stale, and nothing on it. A watcher that comes before the
    /// first poll sees three stale sources, never an empty model that looks whole.
    pub fn new(now: i64) -> Board {
        let hub = Hub::new(FEED_CAPACITY);
        let freshness = Source::ALL.iter().map(|&s| (s, Freshness::never(s))).collect();
        hub.publish(Model { generated_at: now, freshness, ..Default::default() });
        Board { hub, allowed: RwLock::new(Vec::new()), stale_after_seconds: AtomicI64::new(180) }
    }

    pub fn set_allowed(&self, principals: Vec<String>) {
        *self.allowed.write().unwrap() = principals;
    }

    pub fn set_stale_after(&self, seconds: i64) {
        self.stale_after_seconds.store(seconds, Ordering::Relaxed);
    }

    /// The heartbeat between polls: the current model again, as a revision of its own, with every source whose last
    /// good read has aged past stale_after marked stale. A poll that hangs shows as stale sources, and a Watch is never
    /// idle long enough for the generated wrapper's idle timeout (30 seconds for a signed-in user) to end it.
    pub fn tick(&self, now: i64) -> u64 {
        let stale_after = self.stale_after_seconds.load(Ordering::Relaxed);
        self.hub.amend(|m| m.freshness.values_mut().for_each(|f| freshness::age(f, now, stale_after)))
    }

    /// Publishes a model to every watcher; returns its revision.
    pub fn publish(&self, model: Model) -> u64 {
        self.hub.publish(model)
    }

    /// Publishes the model kernel state holds. One the core cannot read (a value of a newer writer) is refused and
    /// the board keeps the last, with its sources' freshness moving stale as it ages.
    pub fn publish_state(&self, message: &ModelMessage) {
        match convert::model_back(message) {
            Ok(model) => {
                self.publish(model);
            }
            Err(e) => tracing::warn!(error = %e, "the model in kernel state is not one this service reads"),
        }
    }

    /// The caller may read when its verified email is an allowed principal (onscreen_core::authz). The platform's
    /// user token carries the IdP's `email` only when the IdP verified it (oauth); a token with none is nobody's.
    fn authorize(&self, caller: Option<&Caller>) -> Result<(), Status> {
        let caller = caller.ok_or_else(|| Status::unauthenticated("OnScreen needs an authenticated caller"))?;
        let email = caller.token().custom_field("email").and_then(|v| v.as_str());
        if onscreen_core::authz::allowed(email, &self.allowed.read().unwrap()) {
            Ok(())
        } else {
            Err(Status::permission_denied("this caller is not one of OnScreen's allowed principals"))
        }
    }

    /// The Watch's source: the snapshot (the whole model, one item), its revision, and the feed of every change after
    /// it, which the generated wrapper drains into its replay ring. A resume (from_revision > 0) is served only from
    /// the revision this board is at: the ring the wrapper resumes from may be one this source starts, holding nothing
    /// before it, so a resume from an earlier revision (or one of another instance, or before a restart) is
    /// OUT_OF_RANGE, and the client watches again from 0 for a new snapshot.
    fn watch(&self, from_revision: i64) -> Result<WatchSource<ModelMessage, Changes>, Status> {
        let sub = self.hub.subscribe();
        let revision = sub.revision as i64;
        if from_revision != 0 && from_revision != revision {
            return Err(Status::out_of_range(format!(
                "this instance cannot give every change after revision {from_revision} (it is at {revision}): watch again from 0"
            )));
        }
        let snapshot = convert::model(&sub.snapshot);
        let updates = sub.updates;
        Ok(WatchSource {
            // One model, one ring: every watcher reads the same changes.
            scope: String::new(),
            snapshot: Box::pin(futures::stream::once(async move { Ok(snapshot) })),
            revision,
            changes: Box::new(move || changes(updates)),
        })
    }

    /// Get: one item and its chain of waits, depth first, each wait with the item it waits on when the model holds it.
    fn get(&self, id: &str) -> Result<GetResponse, Status> {
        let (_, model) = self.hub.current();
        let item = model.items.get(id).ok_or_else(|| Status::not_found(format!("no item {id}")))?;
        let chain = model
            .chain(id)
            .iter()
            .map(|link| Link {
                depth: link.depth,
                edge: Some(convert::edge(&link.edge)),
                to: model.items.get(&link.edge.to).map(convert::item),
                ..Default::default()
            })
            .collect();
        Ok(GetResponse {
            item: Some(convert::item(item)),
            chain,
            generated_at: model.generated_at,
            freshness: model.freshness.values().map(convert::freshness).collect(),
            ..Default::default()
        })
    }
}

/// The feed of changes, one delta per revision. One that fell behind (never, at the capacity above) ends with ABORTED,
/// and every watch on it with it; each watches again.
fn changes(updates: tokio::sync::broadcast::Receiver<Arc<onscreen_core::watch::Update>>) -> WatchStream<Changes> {
    Box::pin(futures::stream::unfold(Some(updates), |updates| async move {
        let mut updates = updates?;
        match updates.recv().await {
            Ok(update) => Some((Ok(convert::changes(&update)), Some(updates))),
            Err(RecvError::Lagged(n)) => {
                Some((Err(Status::aborted(format!("the Watch's feed fell {n} revisions behind: watch again"))), None))
            }
            Err(RecvError::Closed) => None,
        }
    }))
}

/// The surface: Watch and Get. Neither makes a call of its own (they read the board, which kernel state feeds), so
/// there is no trace_id to carry on (looper#51).
pub struct OnScreenService {
    board: Arc<Board>,
}

impl OnScreenService {
    pub fn new(board: Arc<Board>) -> Self {
        OnScreenService { board }
    }
}

#[async_trait::async_trait]
impl OnScreenHandler for OnScreenService {
    async fn watch(&self, caller: Option<&Caller>, req: WatchRequest) -> Result<WatchSource<ModelMessage, Changes>, Status> {
        self.board.authorize(caller)?;
        self.board.watch(req.from_revision)
    }

    async fn get(&self, caller: Option<&Caller>, req: GetRequest) -> Result<GetResponse, Status> {
        self.board.authorize(caller)?;
        self.board.get(&req.id)
    }
}

/// The lifecycle handler the ServiceManager runs: the surface, and Config, which names who reads, what is polled
/// and the credentials' sources.
pub struct OnScreenLifecycle {
    board: Arc<Board>,
    surface: Arc<OnScreenService>,
    polling: Arc<Polling>,
}

impl OnScreenLifecycle {
    pub fn new(board: Arc<Board>, polling: Arc<Polling>) -> Self {
        OnScreenLifecycle { surface: Arc::new(OnScreenService::new(board.clone())), board, polling }
    }
}

#[async_trait::async_trait]
impl onscreen_model::s2sm::handler::Handler for OnScreenLifecycle {
    fn on_screen_grpc_impl(&self) -> Arc<dyn OnScreenHandler> {
        self.surface.clone()
    }

    async fn on_screen_config(&self, cfg: &Config) -> Result<(), Box<dyn std::error::Error>> {
        self.polling.configure(cfg).await?;
        self.board.set_allowed(cfg.allowed_principals.clone());
        self.board.set_stale_after(cfg.stale_after_seconds as i64);
        tracing::info!(
            allowed_principals = cfg.allowed_principals.len(),
            poll_interval_seconds = cfg.poll_interval_seconds,
            "onscreen config applied"
        );
        Ok(())
    }

    async fn shutdown(&self) {
        tracing::info!("onscreen shutting down");
    }
}
