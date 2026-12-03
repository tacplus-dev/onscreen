# Proposals: onscreen

Written by loopers. Each proposal: what, why, links. Jody promotes accepted ones into ROADMAP.md (via an agent);
the looper then marks it `promoted` or `declined` here with the date.

## Open
- **<title>** (<date>, <issue/run link>): <what and why>
- **The planning files check from the build image, not a copy** (2026-11-20, #4): `checks/planning-files-check` and
  its test are copies of tacplus-dev/looper's (at 3f47c48), because the tacplus build image that `build.lock` pins
  does not carry it; a fix to looper's check does not reach this one. If the build image (tacplus-dev/tacplus
  images/build.Dockerfile) or the build pipeline's gates job carried `planning-files-check`, every pinned
  repository's gates could run the same one, and these copies go.
- **One crate for the platform's GCP credentials** (2026-11-30, #1): `poll/src/credentials.rs` (workload identity
  federation to a service account, a GitHub App's JWT signed by Cloud KMS, a token from Secret Manager) is
  tacplus-dev/admiral's `src/filing/credentials.rs` for a reader. Two copies drift; a small shared crate (or a
  generated chassis helper beside `token_for_external`) would serve both and the next service that reads a forge.
- **Re-record the GitLab fixtures from the live API** (2026-11-30, #1): `core/tests/fixtures/today/gitlab` is in the
  API's shape with that day's job names, but the run had no GitLab token to record it (fixtures/README.md). Once the
  service's read-only token exists, record them as GitHub's were.
- **Nodes need a read-only ClusterRole** (2026-11-30, #1): nodes are cluster-scoped, so the "read-only Role" #1 names
  covers pods and deployments in the namespaces Config lists, and the nodes need a ClusterRole with `get`/`list` on
  `nodes` alone. For the deployment issue (fleet-seatrials, on the seabeam.net cluster).
- **Retire build.lock now that tacplus.lock pins the builds** (2026-11-30, #1): with `tacplus.lock` in the repository,
  the builds run its image (build:2.6.17, by digest), and `build.lock` (with `checks/build-lock*.test.sh`) pins one no
  build reads, as its own comment foresaw. Retiring it means the nightly relock moving `tacplus.lock` (`tacplus pin`)
  instead, and the gates dropping its checks; the looper's relock is the part to confirm first.
- **One poller when the backend runs more than one instance** (2026-11-30, #1): every instance polls and writes the
  model to kernel state (last writer wins, so the Watch stays coherent), which multiplies the GitHub and GitLab
  requests by the instances. One instance is the plan (fleet-seatrials); a second would want the poll behind a
  `(spec.leader)` boundary.
- **Prove the email claim reaches the service's token** (2026-11-30, #1): the allowed principals are read from the
  verified token's `email` claim, which oauth forwards from the IdP only when it is verified; the service token the
  gateway exchanges for `aud: onscreen` must keep it. The tests sign tokens that carry it; the deployment issue should
  check a real sign-in as jody@seabeam.net reads and another account is refused.
- **tacplus floor 2.8, and drop deny.toml's clarifications** (2026-12-02, #1): tacplus 2.6.17 writes no `license`
  into the crates it generates, so `deny.toml` clarifies each as Apache-2.0 for the security gate's cargo-deny
  (tacplus-dev/tacplus#368, fixed in 2.7.1). admiral and skipper are on 2.8.0 with no clarifications
  (admiral 720dee6); moving here too (`tacplus pin`, the generated chassis's changes in `src/`) deletes them.

## Promoted / declined
- **The pin check accepts a dated build tag** (2026-11-23, #6; promoted 2026-11-26, ROADMAP.md): `checks/build-lock.test.sh`
  accepts only `build:X.Y.Z@sha256:…`; it would also take a tacplus line's dated build, `build:<yyyymmdd>-<sha7>@sha256:…`
  (tacplus#966), and still refuse a floating `build:X.Y`, a tag with no digest, and `latest`, with a fixture test of the
  check. The nightly relock (looper#226; roadmap `decisions/security-gates-ship-only-2026-11-23.md`: pin dated or patch
  tags only) moves `build.lock` to that tag, and while this check refuses it, every relock land here is red.
