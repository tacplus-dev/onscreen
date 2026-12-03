// onscreen-core: the OnScreen model built from what the pollers read (#1).
//
// `build` turns the last good read of each source (sources::Inputs) and each
// source's freshness into one Model: every item with its state and URL, and the
// edges of what waits on what. It reads no clock and no network: `now` is given, so
// recorded fixtures give the same model every time. watch::Hub serves it.

pub mod authz;
pub mod freshness;
pub mod model;
pub mod sources;
pub mod watch;

mod derive;

pub use derive::build;

#[derive(Clone, Debug)]
pub struct Config {
    // Jody's GitHub login: whom a needs-decision, or an issue nobody approved, waits on.
    pub jody: String,
    // The GitLab project whose `looper-<repo>-manager` jobs land each repository's work.
    pub looper_project: String,
    // A source whose last good read is older than this is stale (three polls).
    pub stale_after_seconds: i64,
}
