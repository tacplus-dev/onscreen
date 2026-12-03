// The three sources, each read whole or not at all: a read that fails on any page
// is an error, and the poller keeps the last whole read.
//
// Every URL is a fixed one, the same every poll (no `since=<now>`), so GitHub's
// conditional requests answer an unchanged page 304, free of the rate limit.

use onscreen_core::sources::{Cluster, GithubRepo, GitlabProject, List};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::http::{Credential, Error, Http};

fn parse<T: DeserializeOwned>(what: &str, v: Value) -> Result<T, Error> {
    serde_json::from_value(v).map_err(|e| Error(format!("{what}: {e}")))
}

async fn list<T: DeserializeOwned>(http: &Http, url: String, cred: &dyn Credential) -> Result<Vec<T>, Error> {
    let items = http.list(&url, cred).await?;
    parse(&url, Value::Array(items))
}

#[derive(serde::Deserialize)]
struct Repo {
    full_name: String,
    #[serde(default)]
    archived: bool,
}

// GitHub: the organisation's repositories (but archived ones), and of each its open
// issues and pull requests, the 30 last closed, its open pull requests' branches, its
// 10 newest releases and its 100 newest comments.
pub async fn github(http: &Http, api: &str, org: &str, cred: &dyn Credential) -> Result<Vec<GithubRepo>, Error> {
    let mut repos: Vec<Repo> = list(http, format!("{api}/orgs/{org}/repos?per_page=100&sort=full_name"), cred).await?;
    repos.retain(|r| !r.archived);
    repos.sort_by(|a, b| a.full_name.cmp(&b.full_name));
    let mut out = Vec::new();
    for r in repos {
        let base = format!("{api}/repos/{}", r.full_name);
        let mut issues = list(http, format!("{base}/issues?state=open&per_page=100"), cred).await?;
        let closed = http
            .get(&format!("{base}/issues?state=closed&sort=updated&direction=desc&per_page=30"), cred)
            .await?;
        issues.extend(parse::<Vec<_>>("closed issues", closed)?);
        out.push(GithubRepo {
            issues,
            pulls: list(http, format!("{base}/pulls?state=open&per_page=100"), cred).await?,
            releases: parse("releases", http.get(&format!("{base}/releases?per_page=10"), cred).await?)?,
            comments: parse(
                "comments",
                http.get(&format!("{base}/issues/comments?sort=created&direction=desc&per_page=100"), cred).await?,
            )?,
            name: r.full_name,
        });
    }
    Ok(out)
}

// GitLab: of each project its 50 newest pipelines and 100 newest jobs (every
// running and pending one among them, and the recent finished ones).
pub async fn gitlab(
    http: &Http,
    api: &str,
    projects: &[String],
    cred: &dyn Credential,
) -> Result<Vec<GitlabProject>, Error> {
    let mut out = Vec::new();
    for path in projects {
        let base = format!("{api}/projects/{}", path.replace('/', "%2F"));
        out.push(GitlabProject {
            path: path.clone(),
            pipelines: parse("pipelines", http.get(&format!("{base}/pipelines?per_page=50"), cred).await?)?,
            jobs: parse("jobs", http.get(&format!("{base}/jobs?per_page=100"), cred).await?)?,
        });
    }
    Ok(out)
}

// The cluster, read-only: its nodes, and the pods and deployments of each namespace
// named (the GitLab runner's, where the jobs' pods are, and the fleets').
pub async fn cluster(http: &Http, api: &str, namespaces: &[String], cred: &dyn Credential) -> Result<Cluster, Error> {
    let nodes: List<_> = parse("nodes", http.get(&format!("{api}/api/v1/nodes"), cred).await?)?;
    let mut c = Cluster { nodes: nodes.items, ..Cluster::default() };
    for ns in namespaces {
        let pods: List<_> = parse("pods", http.get(&format!("{api}/api/v1/namespaces/{ns}/pods"), cred).await?)?;
        let deployments: List<_> =
            parse("deployments", http.get(&format!("{api}/apis/apps/v1/namespaces/{ns}/deployments"), cred).await?)?;
        c.pods.extend(pods.items);
        c.deployments.extend(deployments.items);
    }
    Ok(c)
}
