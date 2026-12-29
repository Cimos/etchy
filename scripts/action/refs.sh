#!/usr/bin/env bash
# Finds the two commits that the GitHub Action compares when it is given `path`, and prints them,
# the old one first. It never guesses: if it can't tell, it stops and says what to do.
#
# Environment (set by action.yml):
#   OLD, NEW          the inputs, empty if they are not given
#   PR_HEAD, PR_BASE  the last commit of the pull request and the one its branch goes into, as
#                     GitHub knew them when the run started; empty for other events
#   BEFORE            for a push, the commit before it; zeros for a new branch
#   DEFAULT_BRANCH    such as main
#   GH_TOKEN, GITHUB_REPOSITORY   from the runner
set -euo pipefail

fail() {
  echo "::error::etchy: $1" >&2
  exit 2
}

# The commit of a branch, tag or commit. The usual checkout has one commit only, so get it if it
# is not here.
commit() {
  case "$1" in -*) fail "'$1' is not a git ref" ;; esac
  git rev-parse -q --verify "$1^{commit}" && return
  git rev-parse -q --verify "refs/remotes/origin/$1^{commit}" && return
  git fetch --quiet --no-tags --depth=1 origin "$1" >&2 \
    || fail "commit '$1' can't be fetched; use fetch-depth: 0 for actions/checkout"
  git rev-parse -q --verify 'FETCH_HEAD^{commit}'
}

# Where two lines of work parted.
merge_base() {
  if [ "$(git rev-parse --is-shallow-repository)" = false ] \
    && git cat-file -e "$1^{commit}" 2>/dev/null && git merge-base "$1" "$2"; then
    return
  fi
  local found
  found="$(gh api "repos/$GITHUB_REPOSITORY/compare/$1...$2" --jq .merge_base_commit.sha 2>/dev/null)" \
    || fail "can't find where this branch started; use fetch-depth: 0 for actions/checkout"
  commit "$found"
}

parents() { git cat-file -p "$1" | sed -n '/^$/q; s/^parent //p'; }

new="$(commit "${NEW:-HEAD}")"
# One by one, as the bash of macOS has no mapfile.
first="$(parents "$new" | sed -n 1p)"
second="$(parents "$new" | sed -n 2p)"

if [ -n "${OLD:-}" ]; then
  old="$(commit "$OLD")"
elif [ -n "${PR_HEAD:-}" ]; then
  if [ "$second" = "$PR_HEAD" ]; then
    # The usual checkout: GitHub has merged the pull request into its branch to try it out. What is
    # on that branch by now is the first parent.
    old="$(commit "$first")"
  elif [ "$new" = "$PR_HEAD" ]; then
    old="$(merge_base "$PR_BASE" "$new")"
  else
    # With pull_request_target the branch that it goes into is checked out.
    fail "the pull request is not checked out; give actions/checkout 'ref: \${{ github.event.pull_request.head.sha }}', or give etchy the commit to compare with as 'old'"
  fi
elif [ -n "${BEFORE:-}" ]; then
  if [ -n "${BEFORE//0/}" ]; then
    old="$(commit "$BEFORE")"
  else
    # A new branch: all of it is new.
    main="$(commit "$DEFAULT_BRANCH")"
    [ "$main" != "$new" ] || fail "there is nothing before this push; give the commit to compare with as 'old'"
    old="$(merge_base "$main" "$new")"
  fi
else
  # Started by hand or on a schedule.
  [ -n "$first" ] || fail "there is no commit before this one; give the one to compare with as 'old'"
  old="$(commit "$first")"
fi

printf '%s\n%s\n' "$old" "$new"
