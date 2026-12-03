// The poller against the APIs, served from the recorded fixtures: the model it
// polls is the model of the fixtures; an unchanged page is asked for conditionally;
// a source that fails is stale and keeps its last read; GitHub is not read below
// its rate limit's floor.

mod fake;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fake::{Answer, Api, Seen};
use onscreen_core::freshness::Tracker;
use onscreen_core::model::{Model, Source, State};
use onscreen_core::sources::{Cluster, GithubRepo, GitlabProject, Inputs, List};
use onscreen_core::Config;
use onscreen_poll::http::{Credential, Error, Http};
use onscreen_poll::{Clients, Poller, Settings};
use serde_json::{json, Value};

const NOW: i64 = 1_796_068_800;
const NAMESPACES: [&str; 3] = ["deploymentproxy", "gitlab-runner", "seatrials"];

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/today")
}

fn file(rel: &str) -> Value {
    fs::read_to_string(fixtures().join(rel)).map(|t| serde_json::from_str(&t).unwrap()).unwrap_or(json!([]))
}

fn repos() -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(fixtures().join("github"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    out.sort();
    out
}

fn config() -> Config {
    Config { jody: "jodydadescott".into(), looper_project: "tacplus-dev/looper".into(), stale_after_seconds: 180 }
}

// The fixtures as the APIs answer them.
fn answer(seen: &Seen) -> Answer {
    let (path, query) = seen.path.split_once('?').unwrap_or((&seen.path, ""));
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let body = match parts.as_slice() {
        ["orgs", "tacplus-dev", "repos"] => {
            let mut list: Vec<Value> =
                repos().iter().map(|r| json!({"full_name": format!("tacplus-dev/{r}"), "archived": false})).collect();
            list.push(json!({"full_name": "tacplus-dev/retired", "archived": true}));
            Value::Array(list)
        }
        ["repos", "tacplus-dev", repo, "issues"] => {
            let want = if query.contains("state=open") { "open" } else { "closed" };
            let all = file(&format!("github/{repo}/issues.json"));
            Value::Array(all.as_array().unwrap().iter().filter(|i| i["state"] == want).cloned().collect())
        }
        ["repos", "tacplus-dev", repo, "issues", "comments"] => file(&format!("github/{repo}/comments.json")),
        ["repos", "tacplus-dev", repo, what] => file(&format!("github/{repo}/{what}.json")),
        ["projects", project, what] => file(&format!("gitlab/{}/{what}.json", project.replace("%2F", "_"))),
        ["api", "v1", "nodes"] => file("cluster/nodes.json"),
        ["api", "v1", "namespaces", ns, "pods"] => in_namespace(file("cluster/pods.json"), ns),
        ["apis", "apps", "v1", "namespaces", ns, "deployments"] => in_namespace(file("cluster/deployments.json"), ns),
        _ => return Answer::status(404),
    };
    Answer::json(body.to_string())
}

fn in_namespace(list: Value, ns: &str) -> Value {
    let items: Vec<Value> =
        list["items"].as_array().unwrap().iter().filter(|i| i["metadata"]["namespace"] == ns).cloned().collect();
    json!({"items": items})
}

// The same fixtures, read straight from the files.
fn expected() -> Model {
    let parse = |rel: &str| file(rel);
    let github = repos()
        .into_iter()
        .map(|r| GithubRepo {
            name: format!("tacplus-dev/{r}"),
            issues: serde_json::from_value(parse(&format!("github/{r}/issues.json"))).unwrap(),
            pulls: serde_json::from_value(parse(&format!("github/{r}/pulls.json"))).unwrap(),
            releases: serde_json::from_value(parse(&format!("github/{r}/releases.json"))).unwrap(),
            comments: serde_json::from_value(parse(&format!("github/{r}/comments.json"))).unwrap(),
        })
        .collect();
    let gitlab = ["looper", "build"]
        .iter()
        .map(|p| GitlabProject {
            path: format!("tacplus-dev/{p}"),
            pipelines: serde_json::from_value(parse(&format!("gitlab/tacplus-dev_{p}/pipelines.json"))).unwrap(),
            jobs: serde_json::from_value(parse(&format!("gitlab/tacplus-dev_{p}/jobs.json"))).unwrap(),
        })
        .collect();
    let nodes: List<_> = serde_json::from_value(parse("cluster/nodes.json")).unwrap();
    let pods: List<_> = serde_json::from_value(parse("cluster/pods.json")).unwrap();
    let deployments: List<_> = serde_json::from_value(parse("cluster/deployments.json")).unwrap();
    let inputs = Inputs {
        github: Some(github),
        gitlab: Some(gitlab),
        cluster: Some(Cluster { nodes: nodes.items, pods: pods.items, deployments: deployments.items }),
    };
    let mut t = Tracker::default();
    for s in Source::ALL {
        t.success(s, NOW);
    }
    onscreen_core::build(&inputs, t.snapshot(NOW, 180), &config(), NOW)
}

struct Bearer(&'static str);

#[async_trait::async_trait]
impl Credential for Bearer {
    async fn header(&self) -> Result<(String, String), Error> {
        Ok(("Authorization".into(), format!("Bearer {}", self.0)))
    }
}

fn poller(api: &Api) -> Poller {
    let settings = Settings {
        model: config(),
        github_api: api.base.clone(),
        github_org: "tacplus-dev".into(),
        gitlab_api: api.base.clone(),
        gitlab_projects: vec!["tacplus-dev/build".into(), "tacplus-dev/looper".into()],
        cluster_api: api.base.clone(),
        cluster_namespaces: NAMESPACES.iter().map(|s| s.to_string()).collect(),
    };
    let http = || Http::new(reqwest::Client::new());
    Poller::new(
        settings,
        Clients {
            github: http(),
            github_cred: Some(Arc::new(Bearer("github"))),
            gitlab: http(),
            gitlab_cred: Some(Arc::new(Bearer("gitlab"))),
            cluster: http(),
            cluster_cred: Some(Arc::new(Bearer("cluster"))),
        },
    )
}

#[tokio::test]
async fn the_polled_model_is_the_fixtures_model() {
    let api = Api::start(answer).await;
    let model = poller(&api).poll(NOW).await;
    assert_eq!(model, expected());
    assert_eq!(model.items["github:tacplus-dev/tacplus#950"].state, State::Pending);
    // Each source with its own credential, and nothing but GETs of the three.
    for s in api.seen() {
        let want = if s.path.starts_with("/projects/") {
            "Bearer gitlab"
        } else if s.path.starts_with("/api") {
            "Bearer cluster"
        } else {
            "Bearer github"
        };
        assert_eq!(s.authorization, want, "{}", s.path);
    }
    assert!(!api.seen().iter().any(|s| s.path.contains("tacplus-dev/retired")), "an archived repository is not read");
}

#[tokio::test]
async fn every_page_of_a_list_is_read() {
    // GitHub's next link is absolute: the fake's own address, known once it listens.
    let base = Arc::new(std::sync::OnceLock::<String>::new());
    let b = base.clone();
    let api = Api::start(move |seen| {
        let open = || -> Vec<Value> {
            let all = file("github/tacplus/issues.json");
            all.as_array().unwrap().iter().filter(|i| i["state"] == "open").cloned().collect()
        };
        if seen.path == "/repos/tacplus-dev/tacplus/issues?state=open&per_page=100" {
            let next = format!("<{}/repos/tacplus-dev/tacplus/issues?state=open&per_page=100&page=2>; rel=\"next\"", b.get().unwrap());
            return Answer::json(Value::Array(open()[..2].to_vec()).to_string()).header("Link", &next);
        }
        if seen.path == "/repos/tacplus-dev/tacplus/issues?state=open&per_page=100&page=2" {
            return Answer::json(Value::Array(open()[2..].to_vec()).to_string());
        }
        answer(seen)
    })
    .await;
    base.set(api.base.clone()).unwrap();
    let model = poller(&api).poll(NOW).await;
    assert_eq!(model, expected());
    assert!(api.seen().iter().any(|s| s.path.ends_with("&page=2")));
}

#[tokio::test]
async fn an_unchanged_page_is_asked_for_conditionally() {
    let api = Api::start(|seen| {
        if seen.path.starts_with("/repos/tacplus-dev/tacplus/releases") {
            if seen.if_none_match == "\"r1\"" {
                return Answer::status(304).header("ETag", "\"r1\"");
            }
            return answer(seen).header("ETag", "\"r1\"");
        }
        answer(seen)
    })
    .await;
    let mut p = poller(&api);
    let first = p.poll(NOW).await;
    api.clear();
    let second = p.poll(NOW + 60).await;
    let asked: Vec<Seen> = api.seen().into_iter().filter(|s| s.path.contains("/releases")).collect();
    let tacplus: Vec<&Seen> = asked.iter().filter(|s| s.path.contains("/tacplus/")).collect();
    assert_eq!(tacplus.len(), 1);
    assert_eq!(tacplus[0].if_none_match, "\"r1\"");
    // The 304 is the page read before.
    assert_eq!(first.items["github:tacplus-dev/tacplus@v2.6.17"], second.items["github:tacplus-dev/tacplus@v2.6.17"]);
}

#[tokio::test]
async fn a_source_that_fails_is_stale_and_keeps_its_last_read() {
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let f = fail.clone();
    let api = Api::start(move |seen| {
        if f.load(std::sync::atomic::Ordering::SeqCst) && seen.path.starts_with("/projects/tacplus-dev%2Flooper/jobs") {
            return Answer::status(503);
        }
        answer(seen)
    })
    .await;
    let mut p = poller(&api);
    p.poll(NOW).await;
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let m = p.poll(NOW + 60).await;
    let gl = &m.freshness[&Source::Gitlab];
    assert!(gl.stale);
    assert_eq!(gl.last_success, NOW);
    assert!(gl.error.contains("503"), "{}", gl.error);
    assert!(m.items.contains_key("gitlab:tacplus-dev/looper/jobs/17750399120"));
    assert!(!m.freshness[&Source::Github].stale);
    assert!(!m.freshness[&Source::Cluster].stale);
}

#[tokio::test]
async fn a_source_with_no_credential_is_stale_not_empty() {
    let api = Api::start(answer).await;
    let mut p = {
        let settings = Settings {
            model: config(),
            github_api: api.base.clone(),
            github_org: "tacplus-dev".into(),
            gitlab_api: api.base.clone(),
            gitlab_projects: vec!["tacplus-dev/looper".into()],
            cluster_api: api.base.clone(),
            cluster_namespaces: vec![],
        };
        let http = || Http::new(reqwest::Client::new());
        Poller::new(
            settings,
            Clients {
                github: http(),
                github_cred: Some(Arc::new(Bearer("github"))),
                gitlab: http(),
                gitlab_cred: None,
                cluster: http(),
                cluster_cred: None,
            },
        )
    };
    let m = p.poll(NOW).await;
    for s in [Source::Gitlab, Source::Cluster] {
        let f = &m.freshness[&s];
        assert!(f.stale);
        assert_eq!(f.last_success, 0);
        assert!(f.error.contains("no credential configured"), "{}", f.error);
    }
    assert!(!m.freshness[&Source::Github].stale);
    // Neither is asked for anything without its credential.
    assert!(api.seen().iter().all(|s| s.authorization == "Bearer github"), "{:?}", api.seen());
}

#[tokio::test]
async fn github_is_not_read_below_its_rate_limits_floor() {
    let api = Api::start(|seen| answer(seen).header("X-RateLimit-Remaining", "120").header("X-RateLimit-Reset", "1796072400"))
        .await;
    let mut p = poller(&api);
    let first = p.poll(NOW).await;
    assert!(!first.freshness[&Source::Github].stale);
    api.clear();
    let m = p.poll(NOW + 60).await;
    let gh = &m.freshness[&Source::Github];
    assert!(gh.stale);
    assert!(gh.error.contains("rate limit"), "{}", gh.error);
    assert!(!api.seen().iter().any(|s| s.path.starts_with("/repos") || s.path.starts_with("/orgs")));
    assert!(m.items.contains_key("github:tacplus-dev/tacplus#950"), "its last read stays");
}

#[tokio::test]
async fn new_settings_read_by_them_and_keep_the_last_reads() {
    let api = Api::start(answer).await;
    let mut p = poller(&api);
    p.poll(NOW).await;
    api.clear();
    // Config now names one namespace and no GitLab project.
    p.configure(Settings {
        model: config(),
        github_api: api.base.clone(),
        github_org: "tacplus-dev".into(),
        gitlab_api: api.base.clone(),
        gitlab_projects: vec![],
        cluster_api: api.base.clone(),
        cluster_namespaces: vec!["seatrials".into()],
    });
    let m = p.poll(NOW + 60).await;
    let paths: Vec<String> = api.seen().into_iter().map(|s| s.path).collect();
    assert!(!paths.iter().any(|p| p.starts_with("/projects/")), "{paths:?}");
    assert!(!paths.iter().any(|p| p.contains("/namespaces/gitlab-runner/")), "{paths:?}");
    assert!(paths.iter().any(|p| p.contains("/namespaces/seatrials/")), "{paths:?}");
    assert!(!m.freshness[&Source::Cluster].stale);
    assert_eq!(m.freshness[&Source::Github].last_success, NOW + 60);
}
