#!/usr/bin/env bash
# Tests refs.sh with small repositories, as the runner has them: one commit deep.
set -euo pipefail

refs="$(cd "$(dirname "$0")" && pwd)/refs.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export GIT_CONFIG_GLOBAL="$work/config" GIT_CONFIG_NOSYSTEM=1
git config --global user.name test
git config --global user.email test@example.com
git config --global init.defaultBranch main
git config --global uploadpack.allowAnySHA1InWant true
git config --global advice.detachedHead false

# main: A - B - C, and a branch from A: A - x - y. GitHub's try of the merge into C is M.
git init -q "$work/server"
cd "$work/server"
add() { echo "$1" >"$1"; git add -A; git commit -qm "$1"; git rev-parse HEAD; }
A="$(add a)"
git checkout -qb work
X="$(add x)"
Y="$(add y)"
git checkout -q main
B="$(add b)"
C="$(add c)"
git tag v1 "$B"
git checkout -q --detach main
git merge -q --no-ff -m merge work
M="$(git rev-parse HEAD)"
git update-ref refs/pull/1/merge "$M"
git checkout -q main

# Stands for the GitHub command line, which knows the whole history.
mkdir "$work/bin"
cat >"$work/bin/gh" <<GH
#!/usr/bin/env bash
range="\${2##*/compare/}"
git -C "$work/server" merge-base "\${range%...*}" "\${range#*...}"
GH
chmod +x "$work/bin/gh"
export PATH="$work/bin:$PATH" GITHUB_REPOSITORY=some/repo DEFAULT_BRANCH=main

failed=0
# want <name> <depth> <checked out> <old> <new> [NAME=value...]; old "error" is exit 2
want() {
  local name="$1" depth="$2" at="$3" old="$4" new="$5" got code=0
  shift 5
  rm -rf "$work/runner"
  git init -q "$work/runner"
  cd "$work/runner"
  git remote add origin "file://$work/server"
  if [ "$depth" = all ]; then
    git fetch -q origin '+refs/heads/*:refs/remotes/origin/*' "$at"
  else
    git fetch -q --no-tags --depth=1 origin "$at"
  fi
  git checkout -q "$at"
  got="$(env OLD= NEW= PR_HEAD= PR_BASE= BEFORE= "$@" bash "$refs" 2>"$work/said")" || code=$?
  if [ "$old" = error ]; then
    [ "$code" = 2 ] && grep -q '::error::etchy:' "$work/said" && return
  elif [ "$code" = 0 ] && [ "$got" = "$old"$'\n'"$new" ]; then
    return
  fi
  echo "FAILED: $name ($depth): exit $code, $(tr '\n' ' ' <<<"$got") $(cat "$work/said")"
  failed=1
}

zeros=0000000000000000000000000000000000000000
for depth in one all; do
  # GitHub's PR_BASE can be older than what the merge is based on.
  want "pull request" "$depth" "$M" "$C" "$M" PR_HEAD="$Y" PR_BASE="$A"
  want "pull request, its own commit" "$depth" "$Y" "$A" "$Y" PR_HEAD="$Y" PR_BASE="$C"
  want "pull_request_target" "$depth" "$C" error "" PR_HEAD="$Y" PR_BASE="$C"
  want "push" "$depth" "$C" "$A" "$C" BEFORE="$A"
  want "push of a new branch" "$depth" "$Y" "$A" "$Y" BEFORE="$zeros"
  want "first push" "$depth" "$C" error "" BEFORE="$zeros"
  want "by hand" "$depth" "$C" "$B" "$C"
  want "by hand, on the first commit" "$depth" "$A" error ""
  want "a branch as old" "$depth" "$Y" "$C" "$Y" OLD=main PR_HEAD="$Y" PR_BASE="$A"
  want "a tag as old" "$depth" "$Y" "$B" "$Y" OLD=v1
  want "a commit as old" "$depth" "$Y" "$X" "$Y" OLD="$X"
  want "both given" "$depth" "$C" "$A" "$X" OLD="$A" NEW="$X"
  want "a commit that is not there" "$depth" "$C" error "" OLD=nothing
  want "an option" "$depth" "$C" error "" OLD=--upload-pack=x
done
[ "$failed" = 0 ] && echo "refs.sh: all cases right"
exit "$failed"
