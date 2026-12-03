// The model built from recorded GitHub, GitLab and Kubernetes responses of
// 2026-11-30 (tests/fixtures/today): deterministic, and the waits as they stood that
// day: a tacplus land behind its manager, the manager behind its reports, a
// needs-decision waiting on Jody, a backport waiting for its fix, a Blocked-by line,
// and a build job no node can take.

mod common;

use common::{config, load, NOW};
use onscreen_core::freshness::Tracker;
use onscreen_core::model::{Edge, EdgeKind, Kind, Model, Source, State};
use onscreen_core::sources::Inputs;
use onscreen_core::build;

fn fresh() -> Tracker {
    let mut t = Tracker::default();
    for s in Source::ALL {
        t.success(s, NOW - 30);
    }
    t
}

fn model_of(inputs: &Inputs, tracker: &Tracker) -> Model {
    build(inputs, tracker.snapshot(NOW, config().stale_after_seconds), &config(), NOW)
}

fn today() -> Model {
    model_of(&load(&["today"]), &fresh())
}

fn waits(m: &Model, id: &str) -> Vec<Edge> {
    m.waits_of(id).cloned().collect()
}

fn edge(from: &str, kind: EdgeKind, to: &str) -> (String, EdgeKind, String) {
    (from.to_string(), kind, to.to_string())
}

fn shape(edges: &[Edge]) -> Vec<(String, EdgeKind, String)> {
    edges.iter().map(|e| (e.from.clone(), e.kind, e.to.clone())).collect()
}

const MANAGER: &str = "gitlab:tacplus-dev/looper/jobs/17750399120";
const REPORT_830: &str = "gitlab:tacplus-dev/looper/jobs/17750399004";
const REPORT_1038: &str = "gitlab:tacplus-dev/looper/jobs/17750398871";
const JODY: &str = "person:jodydadescott";

#[test]
fn the_same_fixtures_give_the_same_model() {
    let a = today();
    let b = today();
    assert_eq!(a, b);
    assert_eq!(serde_json::to_string(&a).unwrap(), serde_json::to_string(&b).unwrap());
    assert_eq!(a.generated_at, NOW);
}

#[test]
fn every_item_has_its_url() {
    let m = today();
    assert!(m.items.len() > 15, "{}", m.items.len());
    for item in m.items.values() {
        assert!(item.url.starts_with("https://"), "{}: {:?}", item.id, item.url);
    }
}

#[test]
fn a_land_waits_for_its_repositorys_manager_which_waits_behind_its_reports() {
    let m = today();
    let land = &m.items["github:tacplus-dev/tacplus#950"];
    assert_eq!(land.kind, Kind::Issue);
    assert_eq!(land.state, State::Pending);
    assert_eq!(land.url, "https://github.com/tacplus-dev/tacplus/issues/950");
    assert_eq!(
        shape(&waits(&m, &land.id)),
        vec![edge(&land.id, EdgeKind::WaitingForManager, MANAGER)]
    );

    let manager = &m.items[MANAGER];
    assert_eq!(manager.title, "looper-tacplus-manager");
    assert_eq!(manager.state, State::Pending);
    // Behind the two tacplus reports holding the control runner's slots; not
    // behind a finished job.
    assert_eq!(
        shape(&waits(&m, MANAGER)),
        vec![
            edge(MANAGER, EdgeKind::WaitingForSlot, REPORT_1038),
            edge(MANAGER, EdgeKind::WaitingForSlot, REPORT_830),
        ]
    );
    assert_eq!(m.items[REPORT_830].state, State::Running);

    // Get's drill-down: the land, its manager, the reports ahead of it.
    let chain: Vec<(u32, String)> = m.chain(&land.id).into_iter().map(|l| (l.depth, l.edge.to)).collect();
    assert_eq!(
        chain,
        vec![(1, MANAGER.to_string()), (2, REPORT_1038.to_string()), (2, REPORT_830.to_string())]
    );
}

#[test]
fn a_land_with_no_manager_job_yet_still_waits_for_it() {
    let m = today();
    let id = "github:tacplus-dev/registry#21";
    let w = waits(&m, id);
    assert_eq!(shape(&w), vec![edge(id, EdgeKind::WaitingForManager, "")]);
    assert!(w[0].reason.contains("looper-registry-manager"), "{}", w[0].reason);
}

#[test]
fn a_needs_decision_waits_on_jody() {
    let m = today();
    let id = "github:tacplus-dev/looper#310";
    assert_eq!(m.items[id].state, State::NeedsDecision);
    assert_eq!(shape(&waits(&m, id)), vec![edge(id, EdgeKind::WaitingOnJody, JODY)]);
    let jody = &m.items[JODY];
    assert_eq!(jody.kind, Kind::Person);
    assert_eq!(jody.url, "https://github.com/jodydadescott");
}

#[test]
fn an_issue_nobody_approved_waits_on_jody() {
    let m = today();
    let id = "github:tacplus-dev/cloud#15";
    assert_eq!(m.items[id].state, State::WaitingOnJody);
    assert_eq!(shape(&waits(&m, id)), vec![edge(id, EdgeKind::WaitingOnJody, JODY)]);
}

#[test]
fn a_backport_waits_for_its_fix_on_main() {
    let m = today();
    let id = "github:tacplus-dev/tacplus#997";
    let pr = &m.items[id];
    assert_eq!(pr.kind, Kind::PullRequest);
    assert_eq!(pr.state, State::Pending);
    assert_eq!(pr.url, "https://github.com/tacplus-dev/tacplus/pull/997");
    assert_eq!(
        shape(&waits(&m, id)),
        vec![edge(id, EdgeKind::WaitingForFix, "github:tacplus-dev/tacplus#830")]
    );
    // #1034 backports #1033, which is closed: its fix is on main, nothing to wait for.
    assert_eq!(waits(&m, "github:tacplus-dev/tacplus#1034"), vec![]);
    assert_eq!(m.items["github:tacplus-dev/tacplus#1033"].state, State::Closed);
}

#[test]
fn a_blocked_by_line_naming_an_open_issue_is_an_edge() {
    let m = today();
    let id = "github:tacplus-dev/onscreen#1";
    assert_eq!(m.items[id].state, State::Pending);
    // The body and the members' comments name cloud#15 four ways; one edge.
    assert_eq!(
        shape(&waits(&m, id)),
        vec![edge(id, EdgeKind::BlockedBy, "github:tacplus-dev/cloud#15")]
    );
}

#[test]
fn a_job_whose_pod_no_node_can_take_waits_for_a_node() {
    let m = today();
    let id = "gitlab:tacplus-dev/build/jobs/17750401002";
    // GitLab says running (the runner took it); its pod is still unscheduled.
    assert_eq!(m.items[id].status, "running");
    assert_eq!(m.items[id].state, State::Pending);
    let w = waits(&m, id);
    assert_eq!(shape(&w), vec![edge(id, EdgeKind::WaitingForNode, "")]);
    assert!(w[0].reason.contains("Insufficient cpu"), "{}", w[0].reason);
}

#[test]
fn releases_pipelines_deployments_and_nodes() {
    let m = today();
    let rel = &m.items["github:tacplus-dev/tacplus@v2.6.17"];
    assert_eq!((rel.kind, rel.state), (Kind::Release, State::Released));
    assert_eq!(rel.url, "https://github.com/tacplus-dev/tacplus/releases/tag/v2.6.17");

    let p = &m.items["gitlab:tacplus-dev/looper/pipelines/2186330001"];
    assert_eq!((p.kind, p.state), (Kind::Pipeline, State::Running));
    assert_eq!(m.items["gitlab:tacplus-dev/looper/pipelines/2186290417"].state, State::Closed);
    assert_eq!(m.items["gitlab:tacplus-dev/looper/jobs/17750344505"].state, State::Closed);

    let ok = &m.items["cluster:deployment/deploymentproxy/deploymentproxy"];
    assert_eq!((ok.kind, ok.state), (Kind::Deployment, State::Running));
    let stuck = &m.items["cluster:deployment/seatrials/gateway"];
    assert_eq!(stuck.state, State::Stuck);
    assert!(stuck.note.contains("ProgressDeadlineExceeded"), "{}", stuck.note);

    let node = &m.items["cluster:node/gke-dev-control-6b1f0c2e-k2xq"];
    assert_eq!((node.kind, node.state), (Kind::Node, State::Running));
}

#[test]
fn the_latest_looper_comment_is_the_items_note() {
    let m = today();
    let note = &m.items["github:tacplus-dev/onscreen#1"].note;
    assert!(note.starts_with("Looper: this issue's blocker"), "{note}");
}

#[test]
fn a_source_that_fails_is_stale_and_keeps_its_last_read() {
    let mut t = fresh();
    t.failure(Source::Gitlab, NOW - 5, "GET /projects/tacplus-dev%2Flooper/jobs: 503");
    let m = model_of(&load(&["today"]), &t);
    let gl = &m.freshness[&Source::Gitlab];
    assert!(gl.stale);
    assert_eq!(gl.last_success, NOW - 30);
    assert_eq!(gl.error, "GET /projects/tacplus-dev%2Flooper/jobs: 503");
    assert!(m.items.contains_key(MANAGER), "its last good read stays on screen");
    assert!(!m.freshness[&Source::Github].stale);
}

#[test]
fn a_source_never_read_is_stale_not_empty() {
    let mut t = Tracker::default();
    t.success(Source::Github, NOW - 30);
    t.failure(Source::Cluster, NOW - 5, "nodes is forbidden");
    let mut inputs = load(&["today"]);
    inputs.gitlab = None;
    inputs.cluster = None;
    let m = model_of(&inputs, &t);
    for s in [Source::Gitlab, Source::Cluster] {
        let f = &m.freshness[&s];
        assert!(f.stale, "{s:?}");
        assert_eq!(f.last_success, 0);
    }
    assert_eq!(m.freshness[&Source::Cluster].error, "nodes is forbidden");
    assert!(m.items.values().all(|i| i.source == Source::Github));
    // A land with no read of GitLab cannot tell its manager: it still waits for it.
    assert_eq!(
        shape(&waits(&m, "github:tacplus-dev/tacplus#950")),
        vec![edge("github:tacplus-dev/tacplus#950", EdgeKind::WaitingForManager, "")]
    );
}

#[test]
fn a_source_not_read_for_too_long_is_stale() {
    let mut t = fresh();
    t.success(Source::Cluster, NOW - 181);
    let m = model_of(&load(&["today"]), &t);
    assert!(m.freshness[&Source::Cluster].stale);
    assert!(m.freshness[&Source::Cluster].error.is_empty());
}
