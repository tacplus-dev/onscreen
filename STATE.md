# State: onscreen

Overwritten to stay current (loopers and agents). Last updated: 2026-12-02 by looper (#1).

- **Version / line:** none released; tacplus floor 2.6 (`tacplus.yaml`), pinned at 2.6.17 (`tacplus.lock`)
- **Works:** the backend (#1), built and tested, not deployed: the contract (`proto/services/onscreen.proto`: the model,
  the Watch as tacplus's WATCH collection, Get), the model (`core/`, deterministic over recorded fixtures, its edges on
  today's shapes), the read-only pollers and the platform's credentials (`poll/`), and the service (`src/`): each poll's
  model into kernel state, the Watch and Get served from it to the allowed principals, a source that fails or ages
  shown stale. The gates (`gates.yaml`): the planning files check, the pins' checks, the code generated from `proto/`
  (`checks/generate.sh`) and `cargo test --locked --workspace`, which run as build jobs (#4)
- **Released / deployed:** nothing
- **Known gaps:** the backend's deployment (fleet-seatrials, on the seabeam.net cluster: a separate issue, with its
  credentials, Config and a ClusterRole for nodes); the GitLab fixtures not yet re-recorded live; `build.lock` pins an
  image no build reads since `tacplus.lock`; the Mac app (#2); the planning files check is a copy of looper's
  (PROPOSALS.md)
- **Blocked on:** nothing
