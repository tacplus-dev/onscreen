// The Watch feed: a subscriber gets the snapshot first, then each poll's changes,
// and the snapshot with the changes applied is the model of that poll.

mod common;

use common::{config, load, NOW};
use onscreen_core::freshness::Tracker;
use onscreen_core::model::{EdgeKind, Model, Source, State};
use onscreen_core::watch::{apply, Change, Hub};
use onscreen_core::build;
use tokio::sync::broadcast::error::TryRecvError;

fn model(layers: &[&str], now: i64) -> Model {
    let mut t = Tracker::default();
    for s in Source::ALL {
        t.success(s, now - 30);
    }
    build(&load(layers), t.snapshot(now, config().stale_after_seconds), &config(), now)
}

#[test]
fn the_snapshot_first_then_the_changes() {
    let hub = Hub::new(16);
    let today = model(&["today"], NOW);
    assert_eq!(hub.publish(today.clone()), 1);

    let mut sub = hub.subscribe();
    assert_eq!(sub.revision, 1);
    assert_eq!(sub.snapshot, today);
    assert!(matches!(sub.updates.try_recv(), Err(TryRecvError::Empty)));

    // A minute later cloud#15 has closed.
    let later = model(&["today", "later"], NOW + 60);
    assert_eq!(hub.publish(later.clone()), 2);
    let update = sub.updates.try_recv().unwrap();
    assert_eq!(update.revision, 2);
    assert_eq!(update.generated_at, NOW + 60);

    let upserted: Vec<(&str, State)> = update
        .changes
        .iter()
        .filter_map(|c| match c {
            Change::Upsert(i) => Some((i.id.as_str(), i.state)),
            _ => None,
        })
        .collect();
    assert_eq!(
        upserted,
        vec![
            ("github:tacplus-dev/cloud#15", State::Closed),
            ("github:tacplus-dev/onscreen#1", State::InProgress),
        ]
    );
    let unlinked: Vec<(&str, EdgeKind)> = update
        .changes
        .iter()
        .filter_map(|c| match c {
            Change::Unlink(e) => Some((e.from.as_str(), e.kind)),
            _ => None,
        })
        .collect();
    assert_eq!(
        unlinked,
        vec![
            ("github:tacplus-dev/cloud#15", EdgeKind::WaitingOnJody),
            ("github:tacplus-dev/onscreen#1", EdgeKind::BlockedBy),
        ]
    );
    assert!(!update.changes.iter().any(|c| matches!(c, Change::Remove(_) | Change::Link(_))));

    let mut replayed = sub.snapshot.clone();
    apply(&mut replayed, &update);
    assert_eq!(replayed, later);
}

#[test]
fn a_poll_that_changes_nothing_still_moves_generated_at() {
    let hub = Hub::new(16);
    hub.publish(model(&["today"], NOW));
    let mut sub = hub.subscribe();
    hub.publish(model(&["today"], NOW + 60));
    let update = sub.updates.try_recv().unwrap();
    assert_eq!(update.generated_at, NOW + 60);
    // Only each source's freshness moved.
    assert_eq!(update.changes.len(), 3);
    assert!(update.changes.iter().all(|c| matches!(c, Change::Freshness(_))));
}

#[test]
fn a_late_subscriber_gets_the_latest_snapshot() {
    let hub = Hub::new(16);
    hub.publish(model(&["today"], NOW));
    let later = model(&["today", "later"], NOW + 60);
    hub.publish(later.clone());
    let sub = hub.subscribe();
    assert_eq!(sub.revision, 2);
    assert_eq!(sub.snapshot, later);
}

#[test]
fn a_removed_item_and_its_edges_go() {
    let today = model(&["today"], NOW);
    let mut gone = today.clone();
    gone.items.remove("github:tacplus-dev/looper#310");
    gone.edges.retain(|e| e.from != "github:tacplus-dev/looper#310");
    let hub = Hub::new(16);
    hub.publish(today);
    let mut sub = hub.subscribe();
    hub.publish(gone.clone());
    let update = sub.updates.try_recv().unwrap();
    assert!(update.changes.contains(&Change::Remove("github:tacplus-dev/looper#310".to_string())));
    let mut replayed = sub.snapshot.clone();
    apply(&mut replayed, &update);
    assert_eq!(replayed, gone);
}

#[test]
fn an_amend_changes_the_current_model_and_is_an_update() {
    let hub = Hub::new(16);
    hub.publish(model(&["today"], NOW));
    let mut sub = hub.subscribe();
    // The heartbeat a while after the poll: GitHub's last read has aged past stale_after.
    assert_eq!(hub.amend(|m| m.freshness.get_mut(&Source::Github).unwrap().stale = true), 2);
    let update = sub.updates.try_recv().unwrap();
    assert_eq!(update.generated_at, NOW, "an amend is no poll");
    assert!(matches!(&update.changes[..], [Change::Freshness(f)] if f.source == Source::Github && f.stale));
    assert!(hub.current().1.freshness[&Source::Github].stale);
}
