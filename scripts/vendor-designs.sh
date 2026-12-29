#!/usr/bin/env bash
# Vendors engineer-cli-ds's token set into design/tokens.toml, stamped with
# the revision it came from and the SHA-256 of the bytes after the stamp,
# then regenerates src/ui/tokens.rs from it. This is the only writer of
# design/tokens.toml.
#
# It refuses, writing nothing, a path that is not an engineer-cli-ds
# checkout, a checkout whose dist/ has uncommitted changes, and a HEAD that
# is not on origin yet, since a revision no one else can fetch pins nothing.
#
# Usage: scripts/vendor-designs.sh [engineer-cli-ds checkout]
#        defaults to $ENGINEER_CLI_DS, then engineer-cli-ds beside this
#        repository's main checkout.
set -euo pipefail

# A hook exports GIT_DIR and its siblings, which win over `git -C`: left in
# place, every call below would read the repository being committed.
while IFS= read -r name; do
  unset "$name"
done < <(compgen -e | grep '^GIT_' || true)

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
DESIGN_REPOSITORY="engineer-cli-ds"
SOURCE="dist/tokens.toml"
VENDORED="design/tokens.toml"
COMMAND="scripts/vendor-designs.sh"

beside_main_checkout() {
  local common
  common="$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
  if [ -n "$common" ]; then
    echo "$(dirname "$(dirname "$common")")/$DESIGN_REPOSITORY"
  else
    echo "$(dirname "$ROOT")/$DESIGN_REPOSITORY"
  fi
}

CHECKOUT="${1:-${ENGINEER_CLI_DS:-$(beside_main_checkout)}}"

refuse() {
  echo "vendor refused: $1" >&2
  exit 1
}

# Only stdout is an answer. A git whose file-system monitor does not respond
# warns on stderr and still answers, so stderr is shown only when the call
# fails, and a failed call is a refusal.
design_git() {
  local err
  err="$(mktemp)"
  if ! git -C "$CHECKOUT" -c core.fsmonitor=false "$@" 2>"$err"; then
    echo "vendor refused: git $* failed in $CHECKOUT: $(cat "$err")" >&2
    rm -f "$err"
    exit 1
  fi
  rm -f "$err"
}

[ -d "$CHECKOUT" ] || refuse "$CHECKOUT is not a directory; pass the $DESIGN_REPOSITORY checkout"
git -C "$CHECKOUT" rev-parse --git-dir >/dev/null 2>&1 \
  || refuse "$CHECKOUT is not a git checkout; pass the $DESIGN_REPOSITORY checkout"

origin="$(git -C "$CHECKOUT" remote get-url origin 2>/dev/null || true)"
name="${origin##*/}"
name="${name%.git}"
[ "$name" = "$DESIGN_REPOSITORY" ] \
  || refuse "origin of $CHECKOUT is ${origin:-absent}, which does not name $DESIGN_REPOSITORY; pass the $DESIGN_REPOSITORY checkout"
[ -f "$CHECKOUT/$SOURCE" ] \
  || refuse "$CHECKOUT has no $SOURCE; pass the $DESIGN_REPOSITORY checkout"

changes="$(design_git status --porcelain -- dist)"
[ -z "$changes" ] \
  || refuse "dist/ has uncommitted changes in $CHECKOUT; commit them there, since a revision is a pin only if it holds the bytes copied"

head="$(design_git rev-parse HEAD)"
on_origin="$(design_git branch --remotes --contains "$head" --list 'origin/*')"
[ -n "$on_origin" ] \
  || refuse "HEAD $head of $CHECKOUT is not on origin; push it, since a revision no one else can fetch pins nothing"

body="$(mktemp)"
staged="$(mktemp)"
trap 'rm -f "$body" "$staged"' EXIT
design_git show "HEAD:$SOURCE" >"$body"
digest="$(shasum -a 256 <"$body")"
digest="${digest%% *}"

previous="none"
if [ -f "$ROOT/$VENDORED" ]; then
  first="$(head -n 1 "$ROOT/$VENDORED")"
  if [[ "$first" =~ ^\#\ vendored\ from\ $DESIGN_REPOSITORY@([0-9a-f]{40})\  ]]; then
    previous="${BASH_REMATCH[1]}"
  fi
fi

{
  printf '# vendored from %s@%s sha256:%s — re-vendor with %s, never edit by hand\n' \
    "$DESIGN_REPOSITORY" "$head" "$digest" "$COMMAND"
  cat "$body"
} >"$staged"
chmod 0644 "$staged"
mkdir -p "$ROOT/$(dirname "$VENDORED")"
mv "$staged" "$ROOT/$VENDORED"

echo "$VENDORED: $previous -> $head"
(cd "$ROOT" && UPDATE_TOKENS=1 cargo test --quiet --test tokens >/dev/null)
echo "src/ui/tokens.rs regenerated; review what the new pin moved: git diff -- $VENDORED src/ui/tokens.rs"
