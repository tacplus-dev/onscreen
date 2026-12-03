// The OnScreen model: items, each with its state and URL, the edges of what waits
// on what, and each source's freshness. Everything is ordered (BTreeMap, sorted
// edges) so the same inputs give the same model, byte for byte.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Github,
    Gitlab,
    Cluster,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::Github, Source::Gitlab, Source::Cluster];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Issue,
    PullRequest,
    Pipeline,
    Job,
    Deployment,
    Release,
    Node,
    // Whom a needs-decision or an unapproved issue waits on (Jody).
    Person,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    // A person has no state of their own.
    Unspecified,
    WaitingOnJody,
    NeedsDecision,
    Approved,
    InProgress,
    Pending,
    Running,
    Stuck,
    Closed,
    Released,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    // A `Blocked-by:` line naming an open issue or pull request.
    BlockedBy,
    // A needs-decision (or an issue nobody approved yet) waiting on Jody.
    WaitingOnJody,
    // A job whose pod no node can take yet.
    WaitingForNode,
    // A job waiting for a runner slot, behind the jobs that hold or are ahead of it.
    WaitingForSlot,
    // A land (`looper:landing`) waiting for its repository's manager job.
    WaitingForManager,
    // A backport waiting for its fix on main (its main issue still open).
    WaitingForFix,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Item {
    // Stable and unique: `github:<owner>/<repo>#<n>`, `github:<owner>/<repo>@<tag>`,
    // `gitlab:<project>/pipelines/<id>`, `gitlab:<project>/jobs/<id>`,
    // `cluster:node/<name>`, `cluster:deployment/<ns>/<name>`, `person:<login>`.
    pub id: String,
    pub kind: Kind,
    pub state: State,
    pub source: Source,
    pub title: String,
    pub url: String,
    // `<owner>/<repo>`, the GitLab project's path, or the namespace.
    pub scope: String,
    pub labels: Vec<String>,
    // The source's own word for it (`open`, `pending`, `failed`, `Ready`, ...).
    pub status: String,
    pub updated_at: String,
    // One line for the drill-down: the latest looper comment, the reason it is stuck.
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Edge {
    pub from: String,
    pub kind: EdgeKind,
    // The item waited on; empty when it is no item (no node has room, no manager job yet).
    pub to: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Freshness {
    pub source: Source,
    // Unix seconds of the last poll that read the source whole; 0 if none has.
    pub last_success: i64,
    pub last_attempt: i64,
    // Why the last poll failed; empty when it did not.
    pub error: String,
    pub stale: bool,
}

impl Freshness {
    pub fn never(source: Source) -> Freshness {
        Freshness { source, last_success: 0, last_attempt: 0, error: String::new(), stale: true }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Model {
    pub generated_at: i64,
    pub items: BTreeMap<String, Item>,
    pub edges: BTreeSet<Edge>,
    pub freshness: BTreeMap<Source, Freshness>,
}

// One step of an item's chain of waits, for Get's drill-down.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Link {
    // 1 for what the item waits on directly, 2 for what that waits on, ...
    pub depth: u32,
    pub edge: Edge,
}

impl Model {
    pub fn waits_of<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Edge> + 'a {
        self.edges.iter().filter(move |e| e.from == id)
    }

    // The chain of waits below `id`, depth first in edge order, each edge once, so a
    // cycle (two issues blocked by each other) ends rather than loops.
    pub fn chain(&self, id: &str) -> Vec<Link> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut visited = BTreeSet::new();
        self.walk(id, 1, &mut out, &mut seen, &mut visited);
        out
    }

    fn walk<'a>(
        &'a self,
        id: &'a str,
        depth: u32,
        out: &mut Vec<Link>,
        seen: &mut BTreeSet<&'a Edge>,
        visited: &mut BTreeSet<&'a str>,
    ) {
        if !visited.insert(id) {
            return;
        }
        for edge in self.waits_of(id) {
            if !seen.insert(edge) {
                continue;
            }
            out.push(Link { depth, edge: edge.clone() });
            if !edge.to.is_empty() {
                self.walk(&edge.to, depth + 1, out, seen, visited);
            }
        }
    }
}
