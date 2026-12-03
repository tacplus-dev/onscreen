// Loads a recorded snapshot of the three sources (tests/fixtures/<name>): one
// directory per GitHub repository and GitLab project, each file one API response,
// and an overlay (later) whose files replace the base's at the same path.

use std::fs;
use std::path::{Path, PathBuf};

use onscreen_core::sources::{Cluster, GithubRepo, GitlabProject, Inputs, List};
use onscreen_core::Config;
use serde::de::DeserializeOwned;

pub const NOW: i64 = 1_796_068_800; // 2026-11-30T20:00:00Z

pub fn config() -> Config {
    Config {
        jody: "jodydadescott".to_string(),
        looper_project: "tacplus-dev/looper".to_string(),
        stale_after_seconds: 180,
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read<T: DeserializeOwned + Default>(layers: &[&str], rel: &str) -> T {
    for layer in layers.iter().rev() {
        let path = root().join(layer).join(rel);
        if path.exists() {
            let text = fs::read_to_string(&path).unwrap();
            return serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    T::default()
}

fn dirs(layer: &str, source: &str) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(root().join(layer).join(source))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    out.sort();
    out
}

// `layers`: the base snapshot first, then each overlay.
pub fn load(layers: &[&str]) -> Inputs {
    let github = dirs(layers[0], "github")
        .into_iter()
        .map(|repo| GithubRepo {
            name: format!("tacplus-dev/{repo}"),
            issues: read(layers, &format!("github/{repo}/issues.json")),
            pulls: read(layers, &format!("github/{repo}/pulls.json")),
            releases: read(layers, &format!("github/{repo}/releases.json")),
            comments: read(layers, &format!("github/{repo}/comments.json")),
        })
        .collect();
    let gitlab = dirs(layers[0], "gitlab")
        .into_iter()
        .map(|dir| GitlabProject {
            path: dir.replacen('_', "/", 1),
            pipelines: read(layers, &format!("gitlab/{dir}/pipelines.json")),
            jobs: read(layers, &format!("gitlab/{dir}/jobs.json")),
        })
        .collect();
    let nodes: List<_> = read(layers, "cluster/nodes.json");
    let pods: List<_> = read(layers, "cluster/pods.json");
    let deployments: List<_> = read(layers, "cluster/deployments.json");
    Inputs {
        github: Some(github),
        gitlab: Some(gitlab),
        cluster: Some(Cluster { nodes: nodes.items, pods: pods.items, deployments: deployments.items }),
    }
}
