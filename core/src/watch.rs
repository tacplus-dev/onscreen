// The Watch feed over the model: each poll publishes a new model, and each
// subscriber gets the snapshot it joined at, then every later poll's changes. The
// snapshot is taken and the feed joined under one lock, so no change falls between.

use std::sync::{Arc, Mutex};

use serde::Serialize;
use tokio::sync::broadcast;

use crate::model::{Edge, Freshness, Item, Model};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Change {
    Upsert(Item),
    Remove(String),
    Link(Edge),
    Unlink(Edge),
    Freshness(Freshness),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Update {
    pub revision: u64,
    pub generated_at: i64,
    pub changes: Vec<Change>,
}

// What changed from `old` to `new`, in a fixed order: removed items, new or changed
// items, unlinked edges, linked edges, then freshness, each by key.
pub fn diff(old: &Model, new: &Model) -> Vec<Change> {
    let mut out = Vec::new();
    for id in old.items.keys().filter(|id| !new.items.contains_key(*id)) {
        out.push(Change::Remove(id.clone()));
    }
    for (id, item) in &new.items {
        if old.items.get(id) != Some(item) {
            out.push(Change::Upsert(item.clone()));
        }
    }
    out.extend(old.edges.difference(&new.edges).cloned().map(Change::Unlink));
    out.extend(new.edges.difference(&old.edges).cloned().map(Change::Link));
    for (source, f) in &new.freshness {
        if old.freshness.get(source) != Some(f) {
            out.push(Change::Freshness(f.clone()));
        }
    }
    out
}

// Applies an update to a model, as a client of the Watch does to its snapshot.
pub fn apply(model: &mut Model, update: &Update) {
    model.generated_at = update.generated_at;
    for change in &update.changes {
        match change {
            Change::Upsert(item) => {
                model.items.insert(item.id.clone(), item.clone());
            }
            Change::Remove(id) => {
                model.items.remove(id);
            }
            Change::Link(edge) => {
                model.edges.insert(edge.clone());
            }
            Change::Unlink(edge) => {
                model.edges.remove(edge);
            }
            Change::Freshness(f) => {
                model.freshness.insert(f.source, f.clone());
            }
        }
    }
}

pub struct Subscription {
    pub revision: u64,
    pub snapshot: Model,
    // Lagged (a subscriber that fell `capacity` updates behind) ends the stream: the
    // client watches again and starts from a new snapshot.
    pub updates: broadcast::Receiver<Arc<Update>>,
}

struct Current {
    revision: u64,
    model: Model,
}

pub struct Hub {
    current: Mutex<Current>,
    feed: broadcast::Sender<Arc<Update>>,
}

impl Hub {
    pub fn new(capacity: usize) -> Hub {
        let (feed, _) = broadcast::channel(capacity);
        Hub { current: Mutex::new(Current { revision: 0, model: Model::default() }), feed }
    }

    // Publishes a poll's model; returns its revision. Every poll is an update, even
    // one that changes nothing, so a client sees generated_at move while the
    // backend is alive.
    pub fn publish(&self, model: Model) -> u64 {
        let mut cur = self.current.lock().unwrap();
        Self::send(&mut cur, &self.feed, model)
    }

    // Publishes the current model as `amend` changes it, under the one lock, so a
    // poll published meanwhile is never overwritten by an older model (the Watch's
    // heartbeat, which ages the sources' freshness between polls).
    pub fn amend(&self, amend: impl FnOnce(&mut Model)) -> u64 {
        let mut cur = self.current.lock().unwrap();
        let mut model = cur.model.clone();
        amend(&mut model);
        Self::send(&mut cur, &self.feed, model)
    }

    fn send(cur: &mut Current, feed: &broadcast::Sender<Arc<Update>>, model: Model) -> u64 {
        let update = Update {
            revision: cur.revision + 1,
            generated_at: model.generated_at,
            changes: diff(&cur.model, &model),
        };
        cur.revision = update.revision;
        cur.model = model;
        // No subscriber is no error.
        let _ = feed.send(Arc::new(update));
        cur.revision
    }

    pub fn subscribe(&self) -> Subscription {
        let cur = self.current.lock().unwrap();
        Subscription { revision: cur.revision, snapshot: cur.model.clone(), updates: self.feed.subscribe() }
    }

    pub fn current(&self) -> (u64, Model) {
        let cur = self.current.lock().unwrap();
        (cur.revision, cur.model.clone())
    }
}
