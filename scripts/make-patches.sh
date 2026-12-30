#!/usr/bin/env bash
# Regenerate patches/ from the working trees in vendor/ (run after changing vendored code):
# <name>.patch for the files upstream has, <name>/ for the files Tether adds (docs/upstream.md).
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD index=$(mktemp -u) stamp=vendor/.patches-written
trap 'rm -f "$index"' EXIT
trees="rustdesk:vendor/rustdesk hbb_common:vendor/rustdesk/libs/hbb_common
  rustdesk-server:vendor/rustdesk-server rustdesk-server-hbb_common:vendor/rustdesk-server/libs/hbb_common"

# An edit made in patches/<name>/ instead of vendor/ would be lost: uncommitted, newer than the last run here.
for t in $trees; do
  [ -d "patches/${t%%:*}" ] || continue
  while IFS= read -r -d '' f; do
    if [ -f "$f" ] && [ "$f" -nt "$stamp" ] && ! cmp -s <(tr -d '\r' <"$f") <(tr -d '\r' <"${t#*:}/${f#"patches/${t%%:*}/"}"); then
      echo "$f has changes that ${t#*:} lacks: make them there, or commit them first" >&2
      exit 1
    fi
  done < <(git diff --name-only -z HEAD -- "patches/${t%%:*}/" && git ls-files -o -z -- "patches/${t%%:*}/")
done

for t in $trees; do
  name=${t%%:*} dir=${t#*:}
  git -C "$dir" reset -q
  only=.
  [ "$name" != rustdesk-server ] || only="src Cargo.toml Cargo.lock"
  # shellcheck disable=SC2086 # several paths
  git -C "$dir" diff --ignore-submodules -- $only >"patches/$name.patch"
  rm -rf "patches/$name"
  # All of them, also what upstream's .gitignore hides (src/bin). src/version.rs is generated.
  while IFS= read -r -d '' f; do
    mkdir -p "$(dirname "patches/$name/$f")"
    git -C "$dir" cat-file blob "$(git -C "$dir" hash-object -w -- "$f")" >"patches/$name/$f"
  done < <(git -C "$dir" ls-files -o -z -x target -x .DS_Store -- src libs protos ':!src/version.rs')
  # Each must apply to the pinned sources.
  git -C "$dir" read-tree --index-output="$index" HEAD
  [ ! -s "patches/$name.patch" ] || GIT_INDEX_FILE=$index git -C "$dir" apply --cached --check "$root/patches/$name.patch"
done
touch "$stamp"
hidden=$(git ls-files -o -i --exclude-standard -- patches/)
if [ -n "$hidden" ]; then
  echo "our .gitignore hides these, git add -f them: $hidden" >&2
  exit 1
fi
wc -l patches/*.patch
