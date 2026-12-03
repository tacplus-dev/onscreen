// What the pollers read, as the APIs answer it: only the fields the model uses, so a
// recorded response (tests/fixtures) parses exactly as a live one does.
//
// GitHub: GET /repos/{o}/{r}/issues (issues and pull requests), /pulls, /releases and
// /issues/comments. GitLab: GET /projects/{id}/pipelines and /jobs. Kubernetes:
// GET /api/v1/nodes, /api/v1/pods and /apis/apps/v1/deployments (lists).

use std::collections::BTreeMap;

use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Label {
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct User {
    pub login: String,
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PullRef {
    #[serde(default)]
    pub merged_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub html_url: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub labels: Vec<Label>,
    #[serde(default)]
    pub user: User,
    #[serde(default)]
    pub author_association: String,
    // Set on a pull request: the issues API lists both.
    #[serde(default)]
    pub pull_request: Option<PullRef>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Branch {
    #[serde(rename = "ref")]
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Pull {
    pub number: u64,
    #[serde(default)]
    pub draft: bool,
    pub head: Branch,
    pub base: Branch,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub draft: bool,
    pub html_url: String,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Comment {
    pub issue_url: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub user: User,
    #[serde(default)]
    pub author_association: String,
}

// One repository of the organisation, as one poll read it.
#[derive(Clone, Debug, Default)]
pub struct GithubRepo {
    // `<owner>/<repo>`.
    pub name: String,
    pub issues: Vec<Issue>,
    pub pulls: Vec<Pull>,
    pub releases: Vec<Release>,
    pub comments: Vec<Comment>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PipelineRef {
    pub id: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Runner {
    pub id: u64,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Job {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub stage: String,
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub pipeline: Option<PipelineRef>,
    #[serde(default)]
    pub tag_list: Vec<String>,
    #[serde(default)]
    pub runner: Option<Runner>,
    pub web_url: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Pipeline {
    pub id: u64,
    pub status: String,
    #[serde(default)]
    pub source: String,
    #[serde(rename = "ref", default)]
    pub git_ref: String,
    #[serde(default)]
    pub updated_at: String,
    pub web_url: String,
}

// One GitLab project, as one poll read it.
#[derive(Clone, Debug, Default)]
pub struct GitlabProject {
    // Its path, `tacplus-dev/looper`.
    pub path: String,
    pub pipelines: Vec<Pipeline>,
    pub jobs: Vec<Job>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct List<T> {
    #[serde(default = "Vec::new")]
    pub items: Vec<T>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Meta {
    pub name: String,
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub annotations: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Condition {
    #[serde(rename = "type")]
    pub kind: String,
    pub status: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct NodeStatus {
    #[serde(default)]
    pub conditions: Vec<Condition>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Node {
    pub metadata: Meta,
    #[serde(default)]
    pub status: NodeStatus,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodSpec {
    #[serde(default)]
    pub node_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PodStatus {
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub conditions: Vec<Condition>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Pod {
    pub metadata: Meta,
    #[serde(default)]
    pub spec: PodSpec,
    #[serde(default)]
    pub status: PodStatus,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct DeploymentSpec {
    #[serde(default)]
    pub replicas: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentStatus {
    #[serde(default)]
    pub replicas: i64,
    #[serde(default)]
    pub available_replicas: i64,
    #[serde(default)]
    pub conditions: Vec<Condition>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Deployment {
    pub metadata: Meta,
    #[serde(default)]
    pub spec: DeploymentSpec,
    #[serde(default)]
    pub status: DeploymentStatus,
}

#[derive(Clone, Debug, Default)]
pub struct Cluster {
    pub nodes: Vec<Node>,
    pub pods: Vec<Pod>,
    pub deployments: Vec<Deployment>,
}

// The last good read of each source. A source whose poll fails keeps its last good
// read here (its items stay on screen, marked stale by its freshness); one that has
// never been read is None and shows as stale, never as an empty source.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub github: Option<Vec<GithubRepo>>,
    pub gitlab: Option<Vec<GitlabProject>>,
    pub cluster: Option<Cluster>,
}
