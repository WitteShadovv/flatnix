- An optional GitHub Action, `.github/actions/permissions-diff`, for
  repositories that hold a NixOS or Home Manager configuration: it builds
  the permissions manifest at a pull request's base and head and writes
  the `flatnix-permissions-diff` result to the job summary, can fail on a
  new or widened app (`fail-on-widen`) and can compare with a reviewed team
  baseline file instead (`baseline`). A companion action,
  `.github/actions/permissions-diff-comment`, posts the report as a pull
  request comment from a separate `workflow_run` job that treats the
  report as untrusted data. Nothing runs unless a repository adds them. See
  [updates.md 2.4](docs/updates.md#24-in-pull-requests-to-your-configuration-github-action-optional)
  and [security trade-off 4.16](docs/security-tradeoffs/04-identity-permissions-and-data.md#416-permission-diffs-in-pull-requests-a-report-not-a-gate).
