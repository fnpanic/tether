#!/bin/bash
# Invitation links the whole way (docs/invitations.md) without a window: the debug tether-api in WSL,
# Tether's part (invites.rs) and TetherQS's part (invite.rs) as their own test programs, each in its own
# process: create, report in with a signed proof, see it, check the key, withdraw. The windows, the
# download and hbbs (a stand-in that knows the key) are not in it.
#
#   scripts/test-invitations.sh        Git Bash on Windows; WSL with Rust; the crates' build
#                                      variables (VCPKG_ROOT, LIBCLANG_PATH, CARGO_TARGET_DIR) set
# LOCK="<command>": put before every build. WSL_TARGET: cargo target folder in WSL.
set -euo pipefail
export MSYS_NO_PATHCONV=1
cd "$(dirname "$0")/.."
ROOT=$PWD
WSL="wsl -d ${WSL_DISTRO:-Ubuntu-22.04} --"
D=$(mktemp -d)
CONFIG="$APPDATA/Tether-invitation-test"
trap 'kill $(jobs -p) 2>/dev/null || true; rm -rf "$D" "$CONFIG"' EXIT
wslpath() { cygpath -m "$1" | sed -E 's|^([A-Za-z]):|/mnt/\L\1|'; }
T="source ~/.cargo/env; cd '$(wslpath "$ROOT")/server/api'; export CARGO_TARGET_DIR=${WSL_TARGET:-\$HOME/invitation-test-target}"

${LOCK:-} $WSL bash -c "$T; cargo test --locked --test invite --no-run"
for app in desktop quick; do (cd "apps/$app/src-tauri" && ${LOCK:-} cargo test --no-run); done

$WSL bash -c "$T; TETHER_E2E_DIR='$(wslpath "$D")' cargo test --locked --test invite relay_for_the_apps -- --ignored --exact" > "$D/relay.log" 2>&1 &
relay=$!
export TETHER_E2E_DIR; TETHER_E2E_DIR=$(cygpath -w "$D")
(cd apps/quick/src-tauri && cargo test invite::tests::whole_way -- --ignored --exact) > "$D/quick.log" 2>&1 &
quick=$!
failed=0
(cd apps/desktop/src-tauri && cargo test invites::tests::whole_way -- --ignored --exact) > "$D/desktop.log" 2>&1 || failed=1
[ $failed = 0 ] || touch "$D/done"
wait $quick || failed=1
wait $relay || failed=1
grep -h "^test .*whole_way\|^test relay_for\|panicked\|^error" -A2 "$D"/{relay,quick,desktop}.log || true
[ $failed = 0 ] && echo "PASS: invitation links the whole way" || { echo FAILED; tail -n 25 "$D"/{relay,quick,desktop}.log; exit 1; }
