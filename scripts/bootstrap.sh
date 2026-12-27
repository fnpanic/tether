#!/usr/bin/env bash
# Fetch pinned upstream sources into vendor/, apply Tether's patches and add its own files.
set -euo pipefail
cd "$(dirname "$0")/.."
# A tag can be moved upstream; the commit cannot. When updating a tag, update its commit too.
RUSTDESK_TAG=1.5.3 RUSTDESK_COMMIT=95cca3f661f635b3cc85c04935fe8d96d8f432ef
SERVER_TAG=1.1.16 SERVER_COMMIT=73523b31cfd25d77dee862e6fc9f5e1fb5e485ef

fetch() { # url tag dir commit
  if [ ! -d "$3/.git" ]; then
    # Plain LF checkouts: Windows runners convert to CRLF by default, which makes the patches
    # (stored with LF) no longer match.
    git -c core.autocrlf=false clone -q --depth 1 --branch "$2" --recurse-submodules --shallow-submodules "$1" "$3"
  fi
  # Fresh clone or existing tree: build only the reviewed commit.
  local head; head=$(git -C "$3" rev-parse HEAD)
  if [ "$head" != "$4" ]; then
    echo "$3 is at $head, expected $4 (tag $2): remove $3 and run again, or update the pinned commit in $0" >&2
    exit 1
  fi
}
fetch https://github.com/rustdesk/rustdesk.git "$RUSTDESK_TAG" vendor/rustdesk "$RUSTDESK_COMMIT"
fetch https://github.com/rustdesk/rustdesk-server.git "$SERVER_TAG" vendor/rustdesk-server "$SERVER_COMMIT"

apply() { # dir patch
  local p="$PWD/$2"
  if git -C "$1" apply --check "$p" 2>/dev/null; then
    git -C "$1" apply "$p" && echo "applied $2"
  elif git -C "$1" apply --check --ignore-whitespace "$p" 2>/dev/null; then
    # Line-ending differences only (e.g. a CRLF checkout of the patch itself).
    git -C "$1" apply --ignore-whitespace "$p" && echo "applied $2 (ignoring whitespace)"
  elif git -C "$1" apply --reverse --check "$p" 2>/dev/null \
    || git -C "$1" apply --reverse --check --ignore-whitespace "$p" 2>/dev/null; then
    # The second form: a tree patched on Windows and copied with CRLF line endings.
    echo "already applied $2"
  else
    echo "cannot apply $2 cleanly:" >&2
    git -C "$1" apply --check -v "$p" >&2 || true
    exit 1
  fi
}
apply vendor/rustdesk patches/rustdesk.patch
apply vendor/rustdesk/libs/hbb_common patches/hbb_common.patch
apply vendor/rustdesk-server patches/rustdesk-server.patch
apply vendor/rustdesk-server/libs/hbb_common patches/rustdesk-server-hbb_common.patch
# The files Tether adds: normal source in patches/<name>/, copied after the patches.
core_files() { # dir name
  local f path blob
  [ -d "patches/$2" ] || return 0
  while IFS= read -r -d '' f; do
    path=${f#"patches/$2/"}
    if git -C "$1" cat-file -e "HEAD:$path" 2>/dev/null; then
      echo "$1/$path is part of upstream now. Merge it: docs/upstream.md, \"Resolve\"." >&2
      exit 1
    elif [ ! -e "$1/$path" ]; then
      # Written by Git, so the line endings are those of the files the patches touch.
      blob=$(git -C "$1" hash-object -w --no-filters "$PWD/$f")
      mkdir -p "$(dirname "$1/$path")"
      git -C "$1" cat-file --filters --path="$path" "$blob" >"$1/$path.new"
      mv "$1/$path.new" "$1/$path"
      echo "added $1/$path"
    elif ! cmp -s <(tr -d '\r' <"$f") <(tr -d '\r' <"$1/$path"); then
      echo "$1/$path differs from $f: nothing is overwritten. Run scripts/make-patches.sh to keep the one in vendor/, or remove it there and run $0 again to take the other." >&2
      exit 1
    fi
  done < <(find "patches/$2" -type f ! -name .DS_Store -print0)
}
core_files vendor/rustdesk rustdesk
core_files vendor/rustdesk/libs/hbb_common hbb_common
core_files vendor/rustdesk-server rustdesk-server
core_files vendor/rustdesk-server/libs/hbb_common rustdesk-server-hbb_common
# rustdesk-server's Cargo.toml patches the turn crate from patched/turn (build-relay.sh copies it too).
rm -rf vendor/rustdesk-server/patched && cp -r server/patched vendor/rustdesk-server/patched
