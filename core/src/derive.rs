// From the sources to the model: each item's state, and the edges of what waits on
// what, read off the shapes tacplus-dev's issues, pull requests, looper jobs and pods
// have (labels, `Blocked-by:` lines, backport branches, `looper-<repo>-manager`
// jobs, the GitLab runner's pod annotations).

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{Edge, EdgeKind, Item, Kind, Model, Source, State};
use crate::sources::{Cluster, Comment, GithubRepo, GitlabProject, Inputs, Issue, Job, Pod};
use crate::Config;

// The annotation the GitLab runner's Kubernetes executor puts on a job's pod.
const JOB_ID_ANNOTATION: &str = "job.runner.gitlab.com/id";

pub fn build(inputs: &Inputs, freshness: Vec<crate::model::Freshness>, cfg: &Config, now: i64) -> Model {
    let mut m = Model { generated_at: now, ..Model::default() };
    for f in freshness {
        m.freshness.insert(f.source, f);
    }

    let jody = format!("person:{}", cfg.jody);
    m.items.insert(
        jody.clone(),
        Item {
            id: jody.clone(),
            kind: Kind::Person,
            state: State::Unspecified,
            source: Source::Github,
            title: cfg.jody.clone(),
            url: format!("https://github.com/{}", cfg.jody),
            scope: String::new(),
            labels: Vec::new(),
            status: String::new(),
            updated_at: String::new(),
            note: String::new(),
        },
    );

    let pods = inputs.cluster.as_ref().map(unscheduled_jobs).unwrap_or_default();
    if let Some(projects) = &inputs.gitlab {
        for p in projects {
            gitlab(&mut m, p, &pods);
        }
    }
    if let Some(cluster) = &inputs.cluster {
        kubernetes(&mut m, cluster);
    }
    if let Some(repos) = &inputs.github {
        // Every issue's state first: a Blocked-by line may name any repository's.
        let closed: BTreeSet<String> = repos
            .iter()
            .flat_map(|r| r.issues.iter().filter(|i| i.state != "open").map(move |i| issue_id(&r.name, i.number)))
            .collect();
        for r in repos {
            github(&mut m, r, &closed, inputs.gitlab.as_deref(), cfg, &jody);
        }
    }
    m
}

fn issue_id(repo: &str, n: u64) -> String {
    format!("github:{repo}#{n}")
}

fn has(labels: &[String], name: &str) -> bool {
    labels.iter().any(|l| l == name)
}

fn first_line(s: &str) -> String {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(200).collect()
}

fn github(
    m: &mut Model,
    repo: &GithubRepo,
    closed: &BTreeSet<String>,
    gitlab: Option<&[GitlabProject]>,
    cfg: &Config,
    jody: &str,
) {
    let mut comments: BTreeMap<u64, Vec<&Comment>> = BTreeMap::new();
    for c in &repo.comments {
        if let Some(n) = c.issue_url.rsplit('/').next().and_then(|n| n.parse().ok()) {
            comments.entry(n).or_default().push(c);
        }
    }
    for list in comments.values_mut() {
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    }
    let pulls: BTreeMap<u64, _> = repo.pulls.iter().map(|p| (p.number, p)).collect();

    for issue in &repo.issues {
        let id = issue_id(&repo.name, issue.number);
        let labels: Vec<String> = issue.labels.iter().map(|l| l.name.clone()).collect();
        let these = comments.get(&issue.number).map(Vec::as_slice).unwrap_or(&[]);
        let note = these
            .iter()
            .rev()
            .find(|c| c.user.kind == "Bot" || c.body.starts_with("Looper"))
            .map(|c| first_line(&c.body))
            .unwrap_or_default();
        let open = issue.state == "open";
        let mut edges = Vec::new();
        let state = if issue.pull_request.is_some() {
            let pull = pulls.get(&issue.number);
            if open {
                if let Some(n) = backport_of(pull.map(|p| p.head.name.as_str()).unwrap_or(""), issue.body.as_deref()) {
                    let fix = issue_id(&repo.name, n);
                    if !closed.contains(&fix) {
                        edges.push(edge(&id, EdgeKind::WaitingForFix, &fix, &format!("the fix of #{n} is not on main")));
                    }
                }
            }
            if !open {
                State::Closed
            } else if pull.is_some_and(|p| p.draft) {
                State::InProgress
            } else {
                State::Pending
            }
        } else if !open {
            State::Closed
        } else {
            for target in blocked_by(&repo.name, issue, these) {
                if !closed.contains(&target) && target != id {
                    edges.push(edge(&id, EdgeKind::BlockedBy, &target, ""));
                }
            }
            let approved = has(&labels, "approved");
            let decision = has(&labels, "needs-decision");
            if decision || !approved {
                let why = if decision { "needs a decision" } else { "not approved" };
                edges.push(edge(&id, EdgeKind::WaitingOnJody, jody, why));
            }
            if has(&labels, "looper:landing") {
                edges.push(manager_edge(&id, &repo.name, gitlab, cfg));
            }
            let blocked = edges.iter().any(|e| e.kind == EdgeKind::BlockedBy);
            if decision {
                State::NeedsDecision
            } else if has(&labels, "looper:stuck") {
                State::Stuck
            } else if !approved {
                State::WaitingOnJody
            } else if blocked || has(&labels, "looper:landing") {
                State::Pending
            } else if has(&labels, "looper:in-progress") {
                State::InProgress
            } else {
                State::Approved
            }
        };
        m.edges.extend(edges);
        m.items.insert(
            id.clone(),
            Item {
                id,
                kind: if issue.pull_request.is_some() { Kind::PullRequest } else { Kind::Issue },
                state,
                source: Source::Github,
                title: issue.title.clone(),
                url: issue.html_url.clone(),
                scope: repo.name.clone(),
                labels,
                status: issue.state.clone(),
                updated_at: issue.updated_at.clone(),
                note,
            },
        );
    }

    for rel in &repo.releases {
        let id = format!("github:{}@{}", repo.name, rel.tag_name);
        m.items.insert(
            id.clone(),
            Item {
                id,
                kind: Kind::Release,
                state: if rel.draft { State::Pending } else { State::Released },
                source: Source::Github,
                title: rel.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| rel.tag_name.clone()),
                url: rel.html_url.clone(),
                scope: repo.name.clone(),
                labels: Vec::new(),
                status: if rel.draft { "draft".into() } else { "published".into() },
                updated_at: rel.published_at.clone().unwrap_or_else(|| rel.created_at.clone()),
                note: String::new(),
            },
        );
    }
}

fn edge(from: &str, kind: EdgeKind, to: &str, reason: &str) -> Edge {
    Edge { from: from.to_string(), kind, to: to.to_string(), reason: reason.to_string() }
}

// The issues a `Blocked-by:` line names, in the body and in the comments of the
// repository's members and of bots (the looper writes them): `#N`, `owner/repo#N`
// or the issue's or pull request's URL.
fn blocked_by(repo: &str, issue: &Issue, comments: &[&Comment]) -> BTreeSet<String> {
    let trusted = |c: &&&Comment| {
        c.user.kind == "Bot" || matches!(c.author_association.as_str(), "OWNER" | "MEMBER" | "COLLABORATOR")
    };
    let texts = std::iter::once(issue.body.as_deref().unwrap_or(""))
        .chain(comments.iter().filter(trusted).map(|c| c.body.as_str()));
    let mut out = BTreeSet::new();
    for text in texts {
        for line in text.lines() {
            let Some(rest) = line.trim().strip_prefix("Blocked-by:") else { continue };
            let Some(word) = rest.split_whitespace().next() else { continue };
            if let Some(target) = issue_ref(repo, word) {
                out.insert(target);
            }
        }
    }
    out
}

fn issue_ref(repo: &str, word: &str) -> Option<String> {
    if let Some(path) = word.strip_prefix("https://github.com/") {
        let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
        if let [owner, name, "issues" | "pull", n] = parts.as_slice() {
            return Some(issue_id(&format!("{owner}/{name}"), n.parse().ok()?));
        }
        return None;
    }
    let (target_repo, n) = word.split_once('#')?;
    let n: u64 = n.parse().ok()?;
    if target_repo.is_empty() {
        Some(issue_id(repo, n))
    } else if target_repo.contains('/') {
        Some(issue_id(target_repo, n))
    } else {
        None
    }
}

// The main issue a backport pull request backports: its branch `backport/<n>-...` or
// `looper/<repo>-<n>-backport-...`, else its description's `Backport of ... #<n>`.
fn backport_of(head: &str, body: Option<&str>) -> Option<u64> {
    if let Some(rest) = head.strip_prefix("backport/") {
        if let Ok(n) = rest.split('-').next().unwrap_or("").parse() {
            return Some(n);
        }
    }
    if let Some(rest) = head.strip_prefix("looper/") {
        if let Some((before, _)) = rest.split_once("-backport") {
            if let Ok(n) = before.rsplit('-').next().unwrap_or("").parse() {
                return Some(n);
            }
        }
    }
    let line = body?.lines().find_map(|l| l.split_once("Backport of ").map(|(_, r)| r))?;
    let digits: String = line.split_once('#')?.1.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn finished(status: &str) -> bool {
    matches!(status, "success" | "failed" | "canceled" | "skipped")
}

fn waiting(status: &str) -> bool {
    matches!(status, "created" | "pending" | "waiting_for_resource" | "preparing" | "scheduled")
}

// A land waits for its repository's manager: the newest unfinished
// `looper-<repo>-manager` job of the looper project, or, with none yet, for one.
fn manager_edge(from: &str, repo: &str, gitlab: Option<&[GitlabProject]>, cfg: &Config) -> Edge {
    let short = repo.rsplit('/').next().unwrap_or(repo);
    let name = format!("looper-{short}-manager");
    let job = gitlab
        .unwrap_or(&[])
        .iter()
        .filter(|p| p.path == cfg.looper_project)
        .flat_map(|p| p.jobs.iter())
        .filter(|j| j.name == name && !finished(&j.status))
        .max_by_key(|j| j.id);
    match job {
        Some(j) => edge(from, EdgeKind::WaitingForManager, &job_id(&cfg.looper_project, j.id), ""),
        None if gitlab.is_none() => edge(from, EdgeKind::WaitingForManager, "", &format!("{name}: GitLab not read")),
        None => edge(from, EdgeKind::WaitingForManager, "", &format!("no {name} job yet")),
    }
}

fn job_id(project: &str, id: u64) -> String {
    format!("gitlab:{project}/jobs/{id}")
}

// The GitLab jobs whose pod no node can take yet, by job id, with the scheduler's word.
fn unscheduled_jobs(cluster: &Cluster) -> BTreeMap<u64, String> {
    cluster
        .pods
        .iter()
        .filter(|p| p.status.phase == "Pending")
        .filter_map(|p: &Pod| {
            let job = p.metadata.annotations.get(JOB_ID_ANNOTATION).or(p.metadata.labels.get(JOB_ID_ANNOTATION))?;
            let c = p.status.conditions.iter().find(|c| c.kind == "PodScheduled" && c.status == "False")?;
            Some((job.parse().ok()?, if c.message.is_empty() { c.reason.clone() } else { c.message.clone() }))
        })
        .collect()
}

fn gitlab(m: &mut Model, p: &GitlabProject, unscheduled: &BTreeMap<u64, String>) {
    for pl in &p.pipelines {
        let id = format!("gitlab:{}/pipelines/{}", p.path, pl.id);
        m.items.insert(
            id.clone(),
            Item {
                id,
                kind: Kind::Pipeline,
                state: run_state(&pl.status),
                source: Source::Gitlab,
                title: format!("pipeline {} ({}, {})", pl.id, pl.source, pl.git_ref),
                url: pl.web_url.clone(),
                scope: p.path.clone(),
                labels: Vec::new(),
                status: pl.status.clone(),
                updated_at: pl.updated_at.clone(),
                note: String::new(),
            },
        );
    }
    for j in &p.jobs {
        let id = job_id(&p.path, j.id);
        let mut state = run_state(&j.status);
        let mut note = String::new();
        if !finished(&j.status) {
            if let Some(why) = unscheduled.get(&j.id) {
                state = State::Pending;
                note = why.clone();
                m.edges.insert(edge(&id, EdgeKind::WaitingForNode, "", why));
            } else if waiting(&j.status) {
                for ahead in p.jobs.iter().filter(|o| ahead_of(o, j)) {
                    m.edges.insert(edge(&id, EdgeKind::WaitingForSlot, &job_id(&p.path, ahead.id), &ahead.status));
                }
            }
        }
        m.items.insert(
            id.clone(),
            Item {
                id,
                kind: Kind::Job,
                state,
                source: Source::Gitlab,
                title: j.name.clone(),
                url: j.web_url.clone(),
                scope: p.path.clone(),
                labels: j.tag_list.clone(),
                status: j.status.clone(),
                updated_at: j.finished_at.clone().or(j.started_at.clone()).unwrap_or_else(|| j.created_at.clone()),
                note,
            },
        );
    }
}

// `other` holds or is ahead of `job` for a slot of the same runners (the same
// tags): it runs, or it waits too and the runner takes it first (lower id).
fn ahead_of(other: &Job, job: &Job) -> bool {
    let tags = |j: &Job| j.tag_list.iter().cloned().collect::<BTreeSet<_>>();
    other.id != job.id
        && tags(other) == tags(job)
        && (other.status == "running" || (waiting(&other.status) && other.id < job.id))
}

fn run_state(status: &str) -> State {
    if status == "running" {
        State::Running
    } else if finished(status) {
        State::Closed
    } else {
        State::Pending
    }
}

fn kubernetes(m: &mut Model, c: &Cluster) {
    for n in &c.nodes {
        let ready = n.status.conditions.iter().find(|c| c.kind == "Ready");
        let ok = ready.is_some_and(|r| r.status == "True");
        let id = format!("cluster:node/{}", n.metadata.name);
        m.items.insert(
            id.clone(),
            Item {
                id,
                kind: Kind::Node,
                state: if ok { State::Running } else { State::Stuck },
                source: Source::Cluster,
                title: n.metadata.name.clone(),
                url: console_url("nodes", "", &n.metadata.name),
                scope: n.metadata.labels.get("cloud.google.com/gke-nodepool").cloned().unwrap_or_default(),
                labels: Vec::new(),
                status: if ok { "Ready".into() } else { "NotReady".into() },
                updated_at: String::new(),
                note: if ok { String::new() } else { ready.map(|r| format!("{}: {}", r.reason, r.message)).unwrap_or_default() },
            },
        );
    }
    for d in &c.deployments {
        let want = d.spec.replicas.unwrap_or(1);
        let stuck = d
            .status
            .conditions
            .iter()
            .find(|c| c.kind == "Progressing" && c.status == "False");
        let (state, note) = match stuck {
            Some(c) => (State::Stuck, format!("{}: {}", c.reason, c.message)),
            None if want == 0 => (State::Closed, String::new()),
            None if d.status.available_replicas >= want => (State::Running, String::new()),
            None => (State::Pending, String::new()),
        };
        let id = format!("cluster:deployment/{}/{}", d.metadata.namespace, d.metadata.name);
        m.items.insert(
            id.clone(),
            Item {
                id,
                kind: Kind::Deployment,
                state,
                source: Source::Cluster,
                title: d.metadata.name.clone(),
                url: console_url("deployments", &d.metadata.namespace, &d.metadata.name),
                scope: d.metadata.namespace.clone(),
                labels: Vec::new(),
                status: format!("{}/{} available", d.status.available_replicas, want),
                updated_at: String::new(),
                note,
            },
        );
    }
}

// A cluster object has no URL of its own: its page in the GKE console.
fn console_url(kind: &str, namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        format!("https://console.cloud.google.com/kubernetes/{kind}/{name}")
    } else {
        format!("https://console.cloud.google.com/kubernetes/{kind}/{namespace}/{name}")
    }
}
