//! The model between onscreen-core and the contract: the core's model goes into kernel state and onto the wire as the
//! generated messages, and comes back from kernel state as the core's, unchanged (a round trip loses nothing, so the
//! Watch's changes are the core's diff of what kernel holds).

use onscreen_core::model as core;
use onscreen_core::watch::{Change, Update};
use onscreen_model::types::services::onscreen as pb;

fn source(s: core::Source) -> pb::Source {
    match s {
        core::Source::Github => pb::Source::Github,
        core::Source::Gitlab => pb::Source::Gitlab,
        core::Source::Cluster => pb::Source::Cluster,
    }
}

fn kind(k: core::Kind) -> pb::Kind {
    match k {
        core::Kind::Issue => pb::Kind::Issue,
        core::Kind::PullRequest => pb::Kind::PullRequest,
        core::Kind::Pipeline => pb::Kind::Pipeline,
        core::Kind::Job => pb::Kind::Job,
        core::Kind::Deployment => pb::Kind::Deployment,
        core::Kind::Release => pb::Kind::Release,
        core::Kind::Node => pb::Kind::Node,
        core::Kind::Person => pb::Kind::Person,
    }
}

fn state(s: core::State) -> pb::State {
    match s {
        core::State::Unspecified => pb::State::Unspecified,
        core::State::WaitingOnJody => pb::State::WaitingOnJody,
        core::State::NeedsDecision => pb::State::NeedsDecision,
        core::State::Approved => pb::State::Approved,
        core::State::InProgress => pb::State::InProgress,
        core::State::Pending => pb::State::Pending,
        core::State::Running => pb::State::Running,
        core::State::Stuck => pb::State::Stuck,
        core::State::Closed => pb::State::Closed,
        core::State::Released => pb::State::Released,
    }
}

fn edge_kind(k: core::EdgeKind) -> pb::EdgeKind {
    match k {
        core::EdgeKind::BlockedBy => pb::EdgeKind::BlockedBy,
        core::EdgeKind::WaitingOnJody => pb::EdgeKind::WaitingOnJody,
        core::EdgeKind::WaitingForNode => pb::EdgeKind::WaitingForNode,
        core::EdgeKind::WaitingForSlot => pb::EdgeKind::WaitingForSlot,
        core::EdgeKind::WaitingForManager => pb::EdgeKind::WaitingForManager,
        core::EdgeKind::WaitingForFix => pb::EdgeKind::WaitingForFix,
    }
}

pub fn item(i: &core::Item) -> pb::Item {
    pb::Item {
        id: i.id.clone(),
        kind: kind(i.kind) as i32,
        state: state(i.state) as i32,
        source: source(i.source) as i32,
        title: i.title.clone(),
        url: i.url.clone(),
        scope: i.scope.clone(),
        labels: i.labels.clone(),
        status: i.status.clone(),
        updated_at: i.updated_at.clone(),
        note: i.note.clone(),
        ..Default::default()
    }
}

pub fn edge(e: &core::Edge) -> pb::Edge {
    pb::Edge {
        from: e.from.clone(),
        kind: edge_kind(e.kind) as i32,
        to: e.to.clone(),
        reason: e.reason.clone(),
        ..Default::default()
    }
}

pub fn freshness(f: &core::Freshness) -> pb::Freshness {
    pb::Freshness {
        source: source(f.source) as i32,
        last_success: f.last_success,
        last_attempt: f.last_attempt,
        error: f.error.clone(),
        stale: f.stale,
        ..Default::default()
    }
}

/// The whole model, every list in the core's order (items by id, edges sorted, freshness by source).
pub fn model(m: &core::Model) -> pb::Model {
    pb::Model {
        generated_at: m.generated_at,
        items: m.items.values().map(item).collect(),
        edges: m.edges.iter().map(edge).collect(),
        freshness: m.freshness.values().map(freshness).collect(),
        ..Default::default()
    }
}

/// A delta of the Watch: one revision's changes, in the order the core's diff gives them.
pub fn changes(update: &Update) -> pb::Changes {
    let mut c = pb::Changes { revision: update.revision as i64, generated_at: update.generated_at, ..Default::default() };
    for change in &update.changes {
        match change {
            Change::Remove(id) => c.removed.push(id.clone()),
            Change::Upsert(i) => c.upserted.push(item(i)),
            Change::Unlink(e) => c.unlinked.push(edge(e)),
            Change::Link(e) => c.linked.push(edge(e)),
            Change::Freshness(f) => c.freshness.push(freshness(f)),
        }
    }
    c
}

// ---------------------------------------------------------------------------
// Back from kernel state. Every enum the model holds is one the core knows; a value it does not (a newer writer's,
// or none) is refused, never guessed.
// ---------------------------------------------------------------------------

fn source_back(v: i32) -> Result<core::Source, String> {
    match pb::Source::try_from(v) {
        Ok(pb::Source::Github) => Ok(core::Source::Github),
        Ok(pb::Source::Gitlab) => Ok(core::Source::Gitlab),
        Ok(pb::Source::Cluster) => Ok(core::Source::Cluster),
        _ => Err(format!("unknown source {v}")),
    }
}

fn kind_back(v: i32) -> Result<core::Kind, String> {
    match pb::Kind::try_from(v) {
        Ok(pb::Kind::Issue) => Ok(core::Kind::Issue),
        Ok(pb::Kind::PullRequest) => Ok(core::Kind::PullRequest),
        Ok(pb::Kind::Pipeline) => Ok(core::Kind::Pipeline),
        Ok(pb::Kind::Job) => Ok(core::Kind::Job),
        Ok(pb::Kind::Deployment) => Ok(core::Kind::Deployment),
        Ok(pb::Kind::Release) => Ok(core::Kind::Release),
        Ok(pb::Kind::Node) => Ok(core::Kind::Node),
        Ok(pb::Kind::Person) => Ok(core::Kind::Person),
        _ => Err(format!("unknown kind {v}")),
    }
}

fn state_back(v: i32) -> Result<core::State, String> {
    match pb::State::try_from(v) {
        Ok(pb::State::Unspecified) => Ok(core::State::Unspecified),
        Ok(pb::State::WaitingOnJody) => Ok(core::State::WaitingOnJody),
        Ok(pb::State::NeedsDecision) => Ok(core::State::NeedsDecision),
        Ok(pb::State::Approved) => Ok(core::State::Approved),
        Ok(pb::State::InProgress) => Ok(core::State::InProgress),
        Ok(pb::State::Pending) => Ok(core::State::Pending),
        Ok(pb::State::Running) => Ok(core::State::Running),
        Ok(pb::State::Stuck) => Ok(core::State::Stuck),
        Ok(pb::State::Closed) => Ok(core::State::Closed),
        Ok(pb::State::Released) => Ok(core::State::Released),
        Err(_) => Err(format!("unknown state {v}")),
    }
}

fn edge_kind_back(v: i32) -> Result<core::EdgeKind, String> {
    match pb::EdgeKind::try_from(v) {
        Ok(pb::EdgeKind::BlockedBy) => Ok(core::EdgeKind::BlockedBy),
        Ok(pb::EdgeKind::WaitingOnJody) => Ok(core::EdgeKind::WaitingOnJody),
        Ok(pb::EdgeKind::WaitingForNode) => Ok(core::EdgeKind::WaitingForNode),
        Ok(pb::EdgeKind::WaitingForSlot) => Ok(core::EdgeKind::WaitingForSlot),
        Ok(pb::EdgeKind::WaitingForManager) => Ok(core::EdgeKind::WaitingForManager),
        Ok(pb::EdgeKind::WaitingForFix) => Ok(core::EdgeKind::WaitingForFix),
        _ => Err(format!("unknown edge kind {v}")),
    }
}

/// The core's model of what kernel state holds.
pub fn model_back(m: &pb::Model) -> Result<core::Model, String> {
    let mut out = core::Model { generated_at: m.generated_at, ..Default::default() };
    for i in &m.items {
        let item = core::Item {
            id: i.id.clone(),
            kind: kind_back(i.kind)?,
            state: state_back(i.state)?,
            source: source_back(i.source)?,
            title: i.title.clone(),
            url: i.url.clone(),
            scope: i.scope.clone(),
            labels: i.labels.clone(),
            status: i.status.clone(),
            updated_at: i.updated_at.clone(),
            note: i.note.clone(),
        };
        out.items.insert(item.id.clone(), item);
    }
    for e in &m.edges {
        out.edges.insert(core::Edge {
            from: e.from.clone(),
            kind: edge_kind_back(e.kind)?,
            to: e.to.clone(),
            reason: e.reason.clone(),
        });
    }
    for f in &m.freshness {
        let source = source_back(f.source)?;
        out.freshness.insert(
            source,
            core::Freshness {
                source,
                last_success: f.last_success,
                last_attempt: f.last_attempt,
                error: f.error.clone(),
                stale: f.stale,
            },
        );
    }
    Ok(out)
}
