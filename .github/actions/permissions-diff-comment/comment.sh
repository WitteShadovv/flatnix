#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Post the report of the permissions-diff action as one pull request comment
# (action.yml, docs/updates.md 2.4). The report is untrusted data.
#
# Environment: REPORT (the downloaded report.json), REPO (owner/name),
# HEAD_SHA (the commit the pull request's run tested, from the
# workflow_run event), GH_TOKEN; GH (the gh binary, for the test).
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
render() { python3 -I "$here/../permissions-diff/render.py" "$@"; }
gh=${GH:-gh}
die() {
  echo "::error title=permissions-diff-comment::$*" >&2
  exit 1
}

: "${REPORT:?}" "${REPO:?}" "${HEAD_SHA:?}"
[[ "$HEAD_SHA" =~ ^[0-9a-f]{40}([0-9a-f]{24})?$ ]] || die "not a commit hash: $HEAD_SHA"

# valid, for the commit that run tested, and naming a pull request
pr=$(render check "$REPORT" --head-sha "$HEAD_SHA") || die "the report is not valid"
[[ "$pr" =~ ^[1-9][0-9]*$ ]] || die "the report names no pull request"

# The number comes from the pull request's own code: it must name an open
# pull request of this repository whose head is that commit, or the report
# could be posted on someone else's pull request.
pr_info=$("$gh" api "repos/$REPO/pulls/$pr" --jq '[.state, .head.sha] | @tsv') ||
  die "no pull request #$pr"
IFS=$'\t' read -r state sha <<<"$pr_info"
[ "$state" = open ] || die "pull request #$pr is $state"
[ "$sha" = "$HEAD_SHA" ] || die "pull request #$pr has moved on from $HEAD_SHA; the newer run comments"

body=$(mktemp)
trap 'rm -f "$body"' EXIT
render markdown "$REPORT" >"$body"

# One comment per pull request, updated in place: the newest one of ours
# that carries the marker. Comments by others that copy the marker do not count.
# GITHUB_TOKEN may not read /user, and gh prints the error to stdout.
if ! me=$("$gh" api user --jq .login 2>/dev/null); then
  me="github-actions[bot]"
fi
id=$(ME=$me "$gh" api --paginate "repos/$REPO/issues/$pr/comments" \
  --jq '.[] | select(.user.login == env.ME and (.body | startswith("<!-- flatnix-permissions-diff -->"))) | .id' |
  tail -n 1)
if [ -n "$id" ]; then
  "$gh" api --method PATCH "repos/$REPO/issues/comments/$id" -F "body=@$body" >/dev/null
  echo "updated the comment on #$pr"
else
  "$gh" api --method POST "repos/$REPO/issues/$pr/comments" -F "body=@$body" >/dev/null
  echo "commented on #$pr"
fi
