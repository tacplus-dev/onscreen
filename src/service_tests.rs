//! The service as the generated wrapper calls it, with the verified caller, and through the generated wrapper itself:
//! the Watch delivers the snapshot and then the changes, a stale source shows as stale, Get gives an item's chain of
//! waits, and only the allowed principals read. The model reaches the board through the store (kernel state) as each
//! poll writes it.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use collection::{WatchSource, WatchStream};
use futures::StreamExt;
use key::keys;
use onscreen_core::model::{Edge, EdgeKind, Freshness, Item, Kind, Model, Source, State};
use onscreen_model::types::services::onscreen as pb;
use onscreen_poll::credentials::{Endpoints, ExternalIdentity, GcpCredentials};
use onscreen_poll::http::{Error, Http};
use onscreen_poll::{Clients, Poller};
use servicemanager::auth::Caller;
use onscreen_model::s2sm::internal::grpc::servers::services::onscreen::on_screen::{
    Authorizer, OnScreenHandler, ValidationWrapper,
};
use onscreen_model::types::services::onscreen::on_screen_server::OnScreen;
use tonic::{Code, Status};

use crate::convert;
use crate::poll::{self, Polling, Store};
use crate::service::{Board, OnScreenService};

const NOW: i64 = 1_796_068_800; // 2026-11-30T20:00:00Z
const JODY: &str = "jody@seabeam.net";

fn caller(email: Option<&str>) -> Caller {
    let mut token = token::token::Token::new();
    token.set_subject("https://accounts.google.com:1234").unwrap();
    token.set_namespace("/tenants/people").unwrap();
    if let Some(email) = email {
        token.set_custom_field("email", serde_json::Value::String(email.to_string())).unwrap();
    }
    Caller::new(token, "request-1".to_string())
}

fn item(id: &str, kind: Kind, state: State, source: Source) -> Item {
    Item {
        id: id.to_string(),
        kind,
        state,
        source,
        title: id.to_string(),
        url: format!("https://example.com/{id}"),
        scope: "tacplus-dev/tacplus".to_string(),
        labels: vec![],
        status: "open".to_string(),
        updated_at: "2026-11-30T19:00:00Z".to_string(),
        note: String::new(),
    }
}

fn edge(from: &str, kind: EdgeKind, to: &str) -> Edge {
    Edge { from: from.to_string(), kind, to: to.to_string(), reason: format!("{from} waits on {to}") }
}

fn fresh(now: i64) -> BTreeMap<Source, Freshness> {
    Source::ALL
        .iter()
        .map(|&s| (s, Freshness { source: s, last_success: now, last_attempt: now, error: String::new(), stale: false }))
        .collect()
}

const LAND: &str = "github:tacplus-dev/tacplus#950";
const MANAGER: &str = "gitlab:tacplus-dev/looper/jobs/17750399120";
const REPORT: &str = "gitlab:tacplus-dev/looper/jobs/17750399001";
const DECISION: &str = "github:tacplus-dev/looper#310";
const JODY_ITEM: &str = "person:jodydadescott";

// Today's shapes: a land waiting for its repository's manager, which waits behind a report for the runner's slot;
// a needs-decision waiting on Jody.
fn today() -> Model {
    let items = [
        item(LAND, Kind::Issue, State::Pending, Source::Github),
        item(MANAGER, Kind::Job, State::Pending, Source::Gitlab),
        item(REPORT, Kind::Job, State::Running, Source::Gitlab),
        item(DECISION, Kind::Issue, State::NeedsDecision, Source::Github),
        item(JODY_ITEM, Kind::Person, State::Unspecified, Source::Github),
    ];
    Model {
        generated_at: NOW,
        items: items.into_iter().map(|i| (i.id.clone(), i)).collect(),
        edges: [
            edge(LAND, EdgeKind::WaitingForManager, MANAGER),
            edge(MANAGER, EdgeKind::WaitingForSlot, REPORT),
            edge(DECISION, EdgeKind::WaitingOnJody, JODY_ITEM),
        ]
        .into_iter()
        .collect(),
        freshness: fresh(NOW),
    }
}

// A minute later: the report finished, the manager runs, and GitLab failed to answer.
fn later() -> Model {
    let mut m = today();
    m.generated_at = NOW + 60;
    m.items.remove(REPORT);
    m.items.get_mut(MANAGER).unwrap().state = State::Running;
    m.edges.remove(&edge(MANAGER, EdgeKind::WaitingForSlot, REPORT));
    let gl = m.freshness.get_mut(&Source::Gitlab).unwrap();
    gl.last_attempt = NOW + 60;
    gl.error = "GitLab: 503".to_string();
    gl.stale = true;
    m
}

fn service() -> (Arc<Board>, OnScreenService) {
    let board = Arc::new(Board::new(NOW - 5));
    board.set_allowed(vec![JODY.to_string()]);
    (board.clone(), OnScreenService::new(board))
}

type Watched = WatchSource<pb::Model, pb::Changes>;

async fn watch(svc: &OnScreenService) -> Watched {
    svc.watch(Some(&caller(Some(JODY))), pb::WatchRequest::default()).await.unwrap()
}

// The source's snapshot (one model), and its feed of changes.
async fn open(source: Watched) -> (i64, pb::Model, WatchStream<pb::Changes>) {
    let mut snapshot = source.snapshot;
    let model = snapshot.next().await.expect("a snapshot").expect("not an error");
    assert!(snapshot.next().await.is_none(), "the snapshot is one model");
    (source.revision, model, (source.changes)())
}

async fn next(changes: &mut WatchStream<pb::Changes>) -> pb::Changes {
    changes.next().await.expect("a delta").expect("not an error")
}

#[tokio::test]
async fn the_watch_delivers_the_snapshot_then_the_changes() {
    let (board, svc) = service();
    board.publish(today());
    let (revision, snapshot, mut changes) = open(watch(&svc).await).await;
    assert_eq!(revision, 2);
    assert_eq!(snapshot, convert::model(&today()));

    board.publish(later());
    let c = next(&mut changes).await;
    assert_eq!(c.revision, 3);
    assert_eq!(c.generated_at, NOW + 60);
    assert_eq!(c.removed, vec![REPORT.to_string()]);
    assert_eq!(c.upserted.iter().map(|i| (i.id.as_str(), i.state())).collect::<Vec<_>>(), [(MANAGER, pb::State::Running)]);
    assert_eq!(c.unlinked, vec![convert::edge(&edge(MANAGER, EdgeKind::WaitingForSlot, REPORT))]);
    assert!(c.linked.is_empty());
    assert_eq!(c.freshness.len(), 1);
    assert!(c.freshness[0].stale);
    assert_eq!(c.freshness[0].source(), pb::Source::Gitlab);

    // A poll that changes nothing is still a delta, so generated_at moves while the backend is alive.
    let mut same = later();
    same.generated_at = NOW + 120;
    board.publish(same);
    let third = next(&mut changes).await;
    assert_eq!((third.revision, third.generated_at), (4, NOW + 120));
    assert!(third.removed.is_empty() && third.upserted.is_empty() && third.linked.is_empty() && third.unlinked.is_empty());
}

#[tokio::test]
async fn before_the_first_poll_every_source_is_stale_not_empty() {
    let (_, svc) = service();
    let (_, m, _) = open(watch(&svc).await).await;
    assert!(m.items.is_empty());
    assert_eq!(m.freshness.len(), 3);
    assert!(m.freshness.iter().all(|f| f.stale && f.last_success == 0));
}

#[tokio::test]
async fn a_stale_source_shows_as_stale_and_keeps_its_last_read() {
    let (board, svc) = service();
    board.publish(later());
    let (_, m, _) = open(watch(&svc).await).await;
    let gl = m.freshness.iter().find(|f| f.source() == pb::Source::Gitlab).unwrap();
    assert!(gl.stale);
    assert_eq!(gl.last_success, NOW);
    assert_eq!(gl.error, "GitLab: 503");
    assert!(m.items.iter().any(|i| i.id == MANAGER), "GitLab's last read stays on screen");
    assert!(m.freshness.iter().filter(|f| f.source() != pb::Source::Gitlab).all(|f| !f.stale));
}

#[tokio::test]
async fn a_source_not_read_for_too_long_turns_stale_at_the_heartbeat() {
    let (board, svc) = service();
    board.set_stale_after(180);
    board.publish(today());
    let (_, _, mut changes) = open(watch(&svc).await).await;
    // Between polls: nothing has aged yet, and the heartbeat is still a delta.
    board.tick(NOW + 10);
    let beat = next(&mut changes).await;
    assert_eq!((beat.revision, beat.generated_at), (3, NOW));
    assert!(beat.freshness.is_empty());
    // No poll has come for longer than stale_after (one hangs): every source shows stale.
    board.tick(NOW + 181);
    let aged = next(&mut changes).await;
    assert_eq!(aged.freshness.len(), 3);
    assert!(aged.freshness.iter().all(|f| f.stale && f.last_success == NOW));
}

#[tokio::test]
async fn a_resume_is_served_only_from_the_boards_revision() {
    let (board, svc) = service();
    board.publish(today());
    let resume = |from_revision| {
        let svc = &svc;
        async move { svc.watch(Some(&caller(Some(JODY))), pb::WatchRequest { from_revision, ..Default::default() }).await }
    };
    // At the board's revision: its changes from there.
    let source = resume(2).await.unwrap();
    assert_eq!(source.revision, 2);
    // An earlier one, or one this instance never had (another's, or before a restart): watch again from 0.
    assert_eq!(resume(1).await.err().unwrap().code(), Code::OutOfRange);
    assert_eq!(resume(9).await.err().unwrap().code(), Code::OutOfRange);
}

#[tokio::test]
async fn get_gives_an_item_and_its_chain_of_waits() {
    let (board, svc) = service();
    board.publish(today());
    let got = svc
        .get(Some(&caller(Some(JODY))), pb::GetRequest { id: LAND.to_string(), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(got.item.unwrap().id, LAND);
    assert_eq!(got.generated_at, NOW);
    assert_eq!(got.freshness.len(), 3);
    let chain: Vec<(u32, pb::EdgeKind, String)> = got
        .chain
        .iter()
        .map(|l| (l.depth, l.edge.as_ref().unwrap().kind(), l.to.as_ref().unwrap().id.clone()))
        .collect();
    assert_eq!(
        chain,
        [(1, pb::EdgeKind::WaitingForManager, MANAGER.to_string()), (2, pb::EdgeKind::WaitingForSlot, REPORT.to_string())]
    );

    let none = svc.get(Some(&caller(Some(JODY))), pb::GetRequest { id: "github:nope#1".into(), ..Default::default() }).await;
    assert_eq!(none.unwrap_err().code(), Code::NotFound);
}

#[tokio::test]
async fn only_the_allowed_principals_read() {
    let (board, svc) = service();
    board.publish(today());
    let get = |c: Option<Caller>| {
        let svc = &svc;
        async move { svc.get(c.as_ref(), pb::GetRequest { id: LAND.into(), ..Default::default() }).await }
    };
    assert!(get(Some(caller(Some("Jody@SeaBeam.net")))).await.is_ok());
    assert_eq!(get(None).await.unwrap_err().code(), Code::Unauthenticated);
    assert_eq!(get(Some(caller(Some("someone@seabeam.net")))).await.unwrap_err().code(), Code::PermissionDenied);
    assert_eq!(get(Some(caller(None))).await.unwrap_err().code(), Code::PermissionDenied);
    let watched = svc.watch(Some(&caller(Some("someone@seabeam.net"))), pb::WatchRequest::default()).await;
    assert_eq!(watched.err().unwrap().code(), Code::PermissionDenied);

    // An empty list reads nothing.
    board.set_allowed(vec![]);
    assert_eq!(get(Some(caller(Some(JODY)))).await.unwrap_err().code(), Code::PermissionDenied);
}

#[test]
fn the_model_comes_back_from_kernel_state_unchanged() {
    let mut m = later();
    for (n, (kind, state)) in [
        (Kind::PullRequest, State::WaitingOnJody),
        (Kind::Pipeline, State::Approved),
        (Kind::Deployment, State::InProgress),
        (Kind::Release, State::Released),
        (Kind::Node, State::Stuck),
        (Kind::Issue, State::Closed),
    ]
    .into_iter()
    .enumerate()
    {
        let i = item(&format!("x{n}"), kind, state, Source::Cluster);
        m.items.insert(i.id.clone(), i);
    }
    for kind in [EdgeKind::BlockedBy, EdgeKind::WaitingForNode, EdgeKind::WaitingForFix] {
        m.edges.insert(edge("x0", kind, "x1"));
    }
    assert_eq!(convert::model_back(&convert::model(&m)).unwrap(), m);

    let mut unknown = convert::model(&m);
    unknown.items[0].kind = 99;
    assert!(convert::model_back(&unknown).is_err());
}

// ---------------------------------------------------------------------------
// A poll goes to kernel state, and kernel's delivery of it to the board.
// ---------------------------------------------------------------------------

struct NoIdentity;

#[async_trait::async_trait]
impl ExternalIdentity for NoIdentity {
    async fn token_for_external(&self, _audience: &str) -> Result<String, Error> {
        Err(Error("no identity in a test".into()))
    }
}

/// Kernel state as the board sees it: a write is delivered back, as the state client's watch delivers it.
struct FakeKernel {
    board: Arc<Board>,
    written: Mutex<Vec<pb::Model>>,
    down: bool,
}

#[async_trait::async_trait]
impl Store for FakeKernel {
    async fn set(&self, model: pb::Model) -> Result<(), String> {
        if self.down {
            return Err("kernel: unavailable".into());
        }
        self.written.lock().unwrap().push(model.clone());
        self.board.publish_state(&model);
        Ok(())
    }
}

// Pollers with no credential for any source: no network, and every source stale with its reason.
fn polling() -> Polling {
    let credentials = Arc::new(GcpCredentials::new(Arc::new(NoIdentity), Endpoints::default()));
    let http = || Http::new(reqwest::Client::new());
    let clients =
        Clients { github: http(), github_cred: None, gitlab: http(), gitlab_cred: None, cluster: http(), cluster_cred: None };
    Polling::new(Poller::new(poll::settings(&pb::Config::default()), clients), credentials)
}

#[tokio::test]
async fn each_poll_goes_to_kernel_state_and_the_watch_is_served_from_it() {
    let (board, svc) = service();
    let kernel = FakeKernel { board: board.clone(), written: Mutex::new(vec![]), down: false };
    let p = polling();
    p.configure(&pb::Config { github_org: "tacplus-dev".into(), stale_after_seconds: 180, ..Default::default() })
        .await
        .unwrap();
    let (_, _, mut changes) = open(watch(&svc).await).await;

    p.once(&kernel, &board, NOW).await;
    let written = kernel.written.lock().unwrap().clone();
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].generated_at, NOW);
    let c = next(&mut changes).await;
    assert_eq!(c.generated_at, NOW);
    // Each source failed (no credential): stale, with why, and none silently empty.
    assert_eq!(c.freshness.len(), 3);
    assert!(c.freshness.iter().all(|f| f.stale && f.error.contains("no credential configured")), "{:?}", c.freshness);
}

#[tokio::test]
async fn a_poll_kernel_refuses_is_still_served() {
    let (board, svc) = service();
    let kernel = FakeKernel { board: board.clone(), written: Mutex::new(vec![]), down: true };
    let p = polling();
    let (_, _, mut changes) = open(watch(&svc).await).await;
    p.once(&kernel, &board, NOW).await;
    assert_eq!(next(&mut changes).await.generated_at, NOW);
}

#[tokio::test]
async fn config_that_names_some_credentials_but_not_all_is_refused() {
    let p = polling();
    let err = p.configure(&pb::Config { wif_provider: "projects/1/locations/global/workloadIdentityPools/p/providers/q".into(), ..Default::default() }).await;
    assert!(err.unwrap_err().contains("not"));
}

// ---------------------------------------------------------------------------
// Through the generated wrapper and the generated Authorizer, as the ServiceManager wires them: the WATCH envelope
// (snapshot_item, snapshot_done, then the deltas) and the door are tacplus's, and these pin that the contract declares
// them and that the email the handler reads is the verified token's.
// ---------------------------------------------------------------------------

/// The ServiceManager's AuthorizerAdapter in what it decides: the generated Authorizer behind the wrapper's trait.
struct RealAuthorizer(Arc<grpcserver::authorizer::Authorizer>);

fn to_status(e: grpcserver::authorizer::AuthorizerError) -> Status {
    match e.code {
        16 => Status::unauthenticated(e.message),
        _ => Status::permission_denied(e.message),
    }
}

#[tonic::async_trait]
impl Authorizer for RealAuthorizer {
    async fn authorize(&self, full_method: &str, authorization: Option<&str>) -> Result<HashMap<String, String>, Status> {
        let method = full_method.rsplit('/').next().unwrap_or(full_method);
        self.0
            .authorize_grpc(full_method, method, authorization, &HashMap::new())
            .await
            .map(|tw| grpcserver::authorizer::Authorizer::identity_claims(&tw))
            .map_err(to_status)
    }
    async fn check_at_or_below(
        &self,
        full_method: &str,
        authorization: Option<&str>,
        target_namespace: &str,
    ) -> Result<HashMap<String, String>, Status> {
        self.0
            .check_caller_at_or_below_method(full_method, authorization, target_namespace)
            .map(|tw| grpcserver::authorizer::Authorizer::identity_claims(&tw))
            .map_err(to_status)
    }
    async fn authenticate(&self, full_method: &str, authorization: Option<&str>) -> Result<HashMap<String, String>, Status> {
        self.0
            .authenticate_caller_method(full_method, authorization)
            .map(|tw| grpcserver::authorizer::Authorizer::identity_claims(&tw))
            .map_err(to_status)
    }
}

fn verifying_jwk(key: &keys::ImmutableKey) -> jwk::ImmutableJwk {
    let x = match key.public_key() {
        keys::PublicKey::Ed25519(ed) => base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ed.as_bytes()),
        _ => panic!("expected an ed25519 public key"),
    };
    jwk::ImmutableJwk::new(jwk::jwk::Jwk {
        kty: "OKP".to_string(),
        alg: Some("EdDSA".to_string()),
        kid: key.id().to_string(),
        key_use: Some("sig".to_string()),
        n: None,
        e: None,
        crv: Some("Ed25519".to_string()),
        x: Some(x),
        y: None,
        exp: None,
        created: None,
    })
    .expect("build jwk")
}

/// A signed user token for OnScreen, with the IdP's verified email when there is one.
fn bearer(key: &keys::ImmutableKey, email: Option<&str>) -> String {
    let exp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64 + 3600;
    let mut tok = token::token::Token::new();
    tok.set_issuer("test-issuer").unwrap();
    tok.set_audience("onscreen").unwrap();
    tok.set_expiration(exp).unwrap();
    tok.set_namespace("/tenants/people").unwrap();
    tok.set_sub_type("user").unwrap();
    tok.set_subject("spiffe://example.com/tenants/people/users/jody").unwrap();
    if let Some(email) = email {
        tok.set_custom_field("email", serde_json::Value::String(email.to_string())).unwrap();
    }
    tok.sign(key).expect("sign");
    format!("Bearer {}", tok.base64().expect("signed token has base64"))
}

struct Instance {
    wrapper: ValidationWrapper,
    key: keys::ImmutableKey,
    board: Arc<Board>,
}

async fn instance() -> Instance {
    let key = keys::generate_ed25519_key().expect("generate ed25519 key");
    let auth = Arc::new(grpcserver::authorizer::Authorizer::with_seeded_jwks(vec![verifying_jwk(&key)]));
    let (board, svc) = service();
    let wrapper = ValidationWrapper::new(Arc::new(svc));
    wrapper.set_authorize_func(Some(Arc::new(RealAuthorizer(auth)))).await;
    Instance { wrapper, key, board }
}

impl Instance {
    fn signed<T>(&self, msg: T, email: Option<&str>) -> tonic::Request<T> {
        let mut r = tonic::Request::new(msg);
        r.metadata_mut().insert("authorization", bearer(&self.key, email).parse().unwrap());
        r
    }
}

fn event(e: Option<Result<pb::WatchEvent, Status>>) -> pb::watch_event::Event {
    e.expect("an event").expect("not an error").event.expect("a framed event")
}

#[tokio::test]
async fn the_generated_watch_frames_the_snapshot_then_the_deltas() {
    let p = instance().await;
    p.board.publish(today());
    let mut stream = p.wrapper.watch(p.signed(pb::WatchRequest::default(), Some(JODY))).await.unwrap().into_inner();
    match event(stream.next().await) {
        pb::watch_event::Event::SnapshotItem(m) => assert_eq!(m, convert::model(&today())),
        other => panic!("expected the snapshot, got {other:?}"),
    }
    match event(stream.next().await) {
        pb::watch_event::Event::SnapshotDone(revision) => assert_eq!(revision, 2),
        other => panic!("expected snapshot_done, got {other:?}"),
    }
    p.board.publish(later());
    match event(stream.next().await) {
        pb::watch_event::Event::Delta(c) => {
            assert_eq!((c.revision, c.generated_at), (3, NOW + 60));
            assert_eq!(c.removed, vec![REPORT.to_string()]);
        }
        other => panic!("expected a delta, got {other:?}"),
    }

    // A second watcher resumes from the revision it has: the deltas after it, no snapshot.
    let resume = pb::WatchRequest { from_revision: 3, ..Default::default() };
    let mut resumed = p.wrapper.watch(p.signed(resume, Some(JODY))).await.unwrap().into_inner();
    p.board.tick(NOW + 70);
    match event(resumed.next().await) {
        pb::watch_event::Event::Delta(c) => assert_eq!(c.revision, 4),
        other => panic!("expected a delta, got {other:?}"),
    }
}

#[tokio::test]
async fn the_generated_door_and_the_allowed_principals() {
    let p = instance().await;
    p.board.publish(today());
    let get = || pb::GetRequest { id: LAND.to_string(), ..Default::default() };
    assert!(p.wrapper.get(p.signed(get(), Some(JODY))).await.is_ok());
    let code = |r: Result<tonic::Response<pb::GetResponse>, Status>| r.err().map(|s| s.code());
    assert_eq!(code(p.wrapper.get(tonic::Request::new(get())).await), Some(Code::Unauthenticated));
    assert_eq!(code(p.wrapper.get(p.signed(get(), Some("someone@seabeam.net"))).await), Some(Code::PermissionDenied));
    assert_eq!(code(p.wrapper.get(p.signed(get(), None)).await), Some(Code::PermissionDenied));
    let watched = p.wrapper.watch(p.signed(pb::WatchRequest::default(), Some("someone@seabeam.net"))).await;
    assert_eq!(watched.err().map(|s| s.code()), Some(Code::PermissionDenied));
}
