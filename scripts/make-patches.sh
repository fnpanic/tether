#!/usr/bin/env bash
# Regenerate patches/ from the working trees in vendor/ (run after changing vendored code).
set -euo pipefail
cd "$(dirname "$0")/.."
git -C vendor/rustdesk add -N src/tauri_ui src/server/own_ui_guard.rs src/server/console_text.rs libs/scrap/src/dxgi/wgc.rs libs/scrap/examples/tearprobe.rs libs/enigo/src/macos/hid_post.rs src/server/video_service/exact_still.rs src/ipc/portable.rs src/ipc/gate.rs src/server/portable_service/mapping.rs src/platform/windows/own_exe.rs
git -C vendor/rustdesk diff --ignore-submodules -- . > patches/rustdesk.patch
git -C vendor/rustdesk/libs/hbb_common diff > patches/hbb_common.patch
git -C vendor/rustdesk-server add -N -f src/bin src/turn.rs src/metrics.rs src/host_keys.rs src/relay_stream.rs  # src/bin matches its .gitignore (bin)
git -C vendor/rustdesk-server diff -- src Cargo.toml Cargo.lock > patches/rustdesk-server.patch
git -C vendor/rustdesk-server/libs/hbb_common diff > patches/rustdesk-server-hbb_common.patch
# Each must apply to the pinned sources (an index entry of a deleted file once made one that does not).
root=$PWD index=$(mktemp -u)
trap 'rm -f "$index"' EXIT
for p in rustdesk:vendor/rustdesk hbb_common:vendor/rustdesk/libs/hbb_common \
  rustdesk-server:vendor/rustdesk-server rustdesk-server-hbb_common:vendor/rustdesk-server/libs/hbb_common; do
  git -C "${p#*:}" read-tree --index-output="$index" HEAD
  GIT_INDEX_FILE=$index git -C "${p#*:}" apply --cached --check "$root/patches/${p%%:*}.patch"
done
wc -l patches/*.patch
