# OnScreen

A wall display of everything going on across tacplus-dev: what waits on Jody, what is running, what is pending and what
each thing waits for, what closed and released, and security. It runs full screen on a Mac display, live, read-only,
with drill-down.

Two parts, one tacplus project (`tacplus-dev/roadmap:decisions/onscreen-2026-11-04.md`):

- **The backend**, a tacplus service in Rust, deployed in the cluster. It polls GitHub and GitLab, reads the cluster,
  builds one model with a dependency graph of what waits on what, and serves it through a generated Watch stream.
- **The Mac app**, SwiftUI on the generated tacplus Swift client. It talks to the backend only, through the gateway,
  signed in with OIDC.

**The backend (#1)** is built, not deployed yet (see STATE.md and ROADMAP.md):

- `proto/services/onscreen.proto`, the contract: the model (items with their state and URL, the edges of what waits on
  what, each source's freshness), the Watch (tacplus's WATCH collection: the snapshot, then the changes) and Get (one
  item and its chain of waits), for the allowed principals only;
- `core/` (onscreen-core): the model, deterministic over recorded fixtures of GitHub, GitLab and Kubernetes;
- `poll/` (onscreen-poll): the read-only pollers and the platform's credentials;
- `src/`: the service on the code tacplus generates (`target/generated-sources`, never committed): each poll's model goes
  into kernel state, and the Watch and Get serve it from there.

**Builds:** `tacplus.lock` pins the tacplus release and its build image by digest, and `gates.yaml` names the gates the
build pipeline runs in it: the planning files and the pin (`checks/`), the code generated from `proto/`
(`checks/generate.sh`) and `cargo test --locked --workspace`; a land runs them as a build job.
