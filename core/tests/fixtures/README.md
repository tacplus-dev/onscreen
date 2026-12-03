# Recorded fixtures (#1)

`today/` is the three sources as they stood on 2026-11-30, one file per API response, trimmed to the fields the model
reads; `later/` overlays it a minute on (its files replace `today/`'s at the same path).

- **GitHub** (`github/<repo>/{issues,pulls,releases,comments}.json`): recorded from the REST API on 2026-11-30 with
  `gh api`: tacplus#950 queued for its manager (`looper:landing`), looper#310 (`needs-decision`), tacplus#997 (the
  backport of #830, still open) and #1034 (of #1033, closed), registry#21 (a land with no manager job), onscreen#1
  and its comments (`Blocked-by: tacplus-dev/cloud#15`), cloud#15 and tacplus's release v2.6.17. In `today/`,
  cloud#15 is open, as it was that morning; `later/` has it as recorded, closed at 19:11Z.
- **GitLab** (`gitlab/<group>_<project>/{pipelines,jobs}.json`): in the jobs and pipelines APIs' shape (the fields of
  tacplus-dev/looper's recorded `tests/recap/gitlab` and GitLab's `tag_list`), with that day's job names: the
  tacplus manager pending on the `control` runner behind two tacplus reports, and a tacplus-dev/build job. The run
  that recorded the rest had no GitLab token: re-record them from the live API once the service's token exists.
- **Kubernetes** (`cluster/{nodes,pods,deployments}.json`): in the list APIs' shape, the GitLab runner's job pods
  annotated `job.runner.gitlab.com/id` as its Kubernetes executor does; the build job's pod unschedulable.
