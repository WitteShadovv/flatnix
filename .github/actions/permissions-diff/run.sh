#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The permissions-diff action (action.yml, docs/updates.md 2.4): build the
# flatnix permissions manifest of each configuration at the base and at the
# head of a pull request, compare them with flatnix-permissions-diff, and
# write a report, a job summary and the action's outputs.
#
# Environment (set by action.yml; the test sets them directly):
#   CONFIGURATIONS  flake attributes, one per line, relative to FLAKE
#   FLAKE           the flake's directory inside the repository ("." by default)
#   REPO            the checked-out repository
#   BASE            the base commit (the base-ref input); BASELINE instead
#                   compares with a file
#   DEFAULT_BASE    the base when BASE is empty: the pull request's base, or
#                   the commit before a push. When the checkout is GitHub's
#                   merge of the pull request (REPORT_SHA) into its base
#                   branch, that merge's first parent is used instead: the
#                   base branch may have moved on since the event's base.
#   BASELINE        a manifest file in the repository, read at BASE
#   HEAD_REF        the commit to build as the head (HEAD by default)
#   REPORT_SHA      the commit the report names (the pull request's head;
#                   HEAD_REF by default)
#   TOOL            a flake attribute (of FLAKE at the head) whose output has
#                   bin/flatnix-permissions-diff; empty: build flatnix-run
#                   from this action's own source
#   FAIL_ON_WIDEN   "true": fail when an app was added, widened or unsandboxed
#   PULL_REQUEST    the pull request's number (for the report), or empty
#   OUT             where the report goes
#   ACTION_ROOT     the flatnix source this action came with
set -euo pipefail

die() {
  echo "::error title=permissions-diff::$*" >&2
  exit 2
}

: "${CONFIGURATIONS:?no configurations given}"
FLAKE=${FLAKE:-.}
REPO=${REPO:-.}
HEAD_REF=${HEAD_REF:-HEAD}
FAIL_ON_WIDEN=${FAIL_ON_WIDEN:-false}
OUT=${OUT:?}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ACTION_ROOT=${ACTION_ROOT:-$here/../../..}

# the report holds at most 100 (render.py MAX_CONFIGURATIONS); say so before
# building anything
count=$(grep -c '[^[:space:]]' <<<"$CONFIGURATIONS" || true)
[ "$count" -le 100 ] || die "$count configurations given; at most 100 per run"

case "$FLAKE" in
  /* | *..*) die "flake must be a relative path inside the repository: $FLAKE" ;;
esac

python=(python3)
if ! command -v python3 >/dev/null; then
  # flatnix's own nixpkgs, so that no registry lookup is needed
  python=(nix run --inputs-from "$(cd "$ACTION_ROOT" && pwd)" nixpkgs#python3 --)
fi
render() { "${python[@]}" -I "$here/render.py" "$@"; }

cd "$REPO"
git rev-parse --git-dir >/dev/null 2>&1 || die "$REPO is not a git checkout (actions/checkout first)"

# the merge commit's parents, read from the commit object itself (in a
# checkout of depth 1 `HEAD^1` is not there)
parents() { git cat-file commit "$1" | sed -n '/^$/q; s/^parent //p'; }
if [ -z "${BASE:-}" ] && [ -n "${REPORT_SHA:-}" ]; then
  mapfile -t p < <(parents "$(git rev-parse "$HEAD_REF^{commit}")")
  if [ "${#p[@]}" -eq 2 ] && [ "${p[1]}" = "$REPORT_SHA" ]; then
    BASE=${p[0]}
  fi
fi
BASE=${BASE:-${DEFAULT_BASE:-}}
if [ -z "$BASE" ]; then
  die "no base commit: run on pull_request, or set base-ref"
fi
# actions/checkout fetches one commit by default
if ! git cat-file -e "$BASE^{commit}" 2>/dev/null; then
  git fetch --no-tags --depth=1 origin "$BASE" || die "cannot fetch the base commit $BASE"
fi
head_sha=$(git rev-parse "$HEAD_REF^{commit}")
base_sha=$(git rev-parse "$BASE^{commit}")

mkdir -p "$OUT"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# A tree of the committed files only, at one commit: base and head are built
# the same way, untracked files never count, and the base checkout cannot run
# any of the repository's hooks.
tree() {
  mkdir -p "$work/$1"
  git archive --format=tar "$2" | tar -x -C "$work/$1"
}
tree head "$head_sha"
if [ -z "${BASELINE:-}" ]; then
  tree base "$base_sha"
fi

build() { # DIR ATTR -> the output path
  nix build --no-link --print-out-paths "path:$work/$1/$FLAKE#$2" | tail -n 1
}

if [ -n "${TOOL:-}" ]; then
  tool_out=$(build head "$TOOL") || die "cannot build the tool $TOOL"
else
  # no "path:": in a git checkout of flatnix only its tracked files count
  # (not a build directory); the copy GitHub downloads is a plain tree
  tool_out=$(nix build --no-link --print-out-paths "$(cd "$ACTION_ROOT" && pwd)#flatnix-run" | tail -n 1) ||
    die "cannot build flatnix-permissions-diff"
fi
tool=$tool_out/bin/flatnix-permissions-diff
[ -x "$tool" ] || die "$TOOL has no bin/flatnix-permissions-diff"

if [ -n "${BASELINE:-}" ]; then
  case "$BASELINE" in
    /* | *..*) die "baseline must be a relative path inside the repository: $BASELINE" ;;
  esac
  # read at the base commit: a pull request that edits the baseline does not
  # change what it is compared with
  git show "$base_sha:$BASELINE" >"$work/baseline.json" ||
    die "no $BASELINE at the base commit $base_sha"
fi

args=()
n=0
errors=0
while IFS= read -r conf; do
  conf=${conf#"${conf%%[![:space:]]*}"}
  conf=${conf%"${conf##*[![:space:]]}"}
  [ -n "$conf" ] || continue
  n=$((n + 1))
  echo "::group::$conf"
  err=""
  new="" old=""
  new=$(build head "$conf" 2>"$work/err") || err="the head does not build: $(tail -n 20 "$work/err")"
  if [ -z "$err" ]; then
    if [ -n "${BASELINE:-}" ]; then
      old=$work/baseline.json
    else
      old=$(build base "$conf" 2>"$work/err") || err="the base does not build: $(tail -n 20 "$work/err")"
    fi
  fi
  if [ -z "$err" ]; then
    rc=0
    "$tool" --json --exit-code "$old" "$new" >"$work/$n.json" 2>"$work/err" || rc=$?
    case $rc in
      0 | 1) ;;
      *) err="flatnix-permissions-diff failed: $(tail -n 20 "$work/err")" ;;
    esac
  fi
  if [ -n "$err" ]; then
    echo "::error title=permissions-diff::$conf: not compared" >&2
    cat "$work/err" >&2 || true
    errors=$((errors + 1))
    args+=("$conf" --error "$err")
  else
    args+=("$conf" "$work/$n.json")
  fi
  echo "::endgroup::"
done <<<"$CONFIGURATIONS"
[ "$n" -gt 0 ] || die "no configurations given"

render collect "$OUT/report.json" "${PULL_REQUEST:-}" "${REPORT_SHA:-$head_sha}" "${args[@]}"
render markdown "$OUT/report.json" >"$OUT/summary.md"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  cat "$OUT/summary.md" >>"$GITHUB_STEP_SUMMARY"
fi

widened=false
if render widened "$OUT/report.json"; then
  widened=true
fi
if [ -n "${GITHUB_OUTPUT:-}" ]; then
  {
    echo "widened=$widened"
    echo "report=$OUT/report.json"
  } >>"$GITHUB_OUTPUT"
fi

if [ "$errors" -gt 0 ]; then
  echo "::error title=permissions-diff::$errors of $n configurations were not compared" >&2
  exit 1
fi
if [ "$widened" = true ] && [ "$FAIL_ON_WIDEN" = true ]; then
  echo "::error title=permissions-diff::an app was added, its sandbox widened or removed (see the job summary)" >&2
  exit 1
fi
