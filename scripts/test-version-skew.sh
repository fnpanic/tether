#!/usr/bin/env bash
# The new relay against the code of the last release and the other way round, on localhost (Linux),
# after scripts/build-relay.sh and scripts/test-relay.sh in <build-dir>:
#   scripts/test-version-skew.sh <build-dir> <old-build-dir>
# 1. tether-api: the released version's own end-to-end tests (the requests and signatures its apps
#    send) against the new binary, and the new tests that existed then against the released binary.
# 2. hbbs/hbbr: the backup failover of scripts/test-relay-backup.sh with the released version's peers
#    (relay-harness) on the new relay, and new peers on the released relay.
# The released version is built from its tag on the first run; <old-build-dir> can be kept (CI caches it).
set -euo pipefail
OLD_TAG=v0.7.0 # raise it with each release (docs/updates.md)

HERE="$(cd "$(dirname "$0")" && pwd)"
[ $# = 2 ] || { sed -n '2,12s/^# \{0,1\}//p' "$0"; exit 2; }
mkdir -p "$2"
NEW="$(cd "$1" && pwd)" OLD="$(cd "$2" && pwd)"
T=x86_64-unknown-linux-musl
API=server/api/target/$T/release/tether-api

# Changed on purpose since the release, so these tests hold for their own version only.
SKIP=(
  admin_auth                                # the version tether-api reports
  audit_log                                 # a session or file record may be 32 KiB, was 8 KiB
  slow_uploads_leave_workers_for_heartbeats # uploads without Tether-Body-Sha256 share one slot, were 4
  release_upload_nonce_outlives_a_slow_replay # looks into nonces.json, now also nonces.log
  custom_apps                               # a private link without a release to serve: 503, was 404
  file_work_runs_without_the_state_lock     # the same
  # Need the small TETHER_TEST_* limits, which only builds with the feature test-hooks read; scripts/test-relay.sh runs them.
  a_flood_of_reads_is_folded_in_the_team_audit_log
  a_flood_of_refused_writes_is_folded_in_the_team_audit_log
  one_address_holds_at_most_its_share_of_nonces
  one_proposal_list_and_one_team_audit_read_at_a_time
  the_nonce_log_is_compacted_into_nonces_json
  the_nonce_map_is_bounded
)

# test_programs <build-dir>: builds the api, prune and team tests of tether-api into <build-dir>/tests.
test_programs() (
  cd "$1/server/api"
  # shellcheck source=/dev/null
  source "$HOME/.cargo/env"
  export CC_x86_64_unknown_linux_musl=musl-gcc
  mkdir -p "$1/tests"
  cargo test --locked --release --target $T --no-run --message-format=json --test api --test prune --test team |
    jq -r 'select(.reason == "compiler-artifact" and .executable != null and .target.kind == ["test"]) | "\(.target.name) \(.executable)"' |
    while read -r name exe; do install -m 0755 "$exe" "$1/tests/$name"; done
)

if [ "$(cat "$OLD/built" 2>/dev/null)" != "$OLD_TAG" ]; then
  src="$(mktemp -d)"
  trap 'git -C "$HERE/.." worktree remove --force "$src/tether" 2>/dev/null || true; rm -rf "$src"' EXIT
  # A fork made with GitHub's default settings has no tags: then the release comes from the original repository.
  git -C "$HERE/.." rev-parse -q --verify "$OLD_TAG^{commit}" >/dev/null ||
    git -C "$HERE/.." fetch -q --depth 1 origin tag "$OLD_TAG" 2>/dev/null ||
    git -C "$HERE/.." fetch -q --depth 1 https://github.com/fnpanic/tether tag "$OLD_TAG"
  git -C "$HERE/.." worktree add -q --detach "$src/tether" "$OLD_TAG"
  bash "$src/tether/scripts/bootstrap.sh"
  bash "$src/tether/scripts/build-relay.sh" "$OLD"
  test_programs "$OLD"
  rm -rf "$OLD/rustdesk-server" "$OLD/server/api/target" # only the programs and the tests' fixtures are needed again
  echo "$OLD_TAG" >"$OLD/built"
fi
test_programs "$NEW"

# api_tests <tests of> <relay of>: the tests start the binary at the path they were built with.
api_tests() {
  local bin="$1/$API" t names skip=()
  mkdir -p "$(dirname "$bin")"
  install -m 0755 "$2/bin/tether-api" "$bin"
  for t in "${SKIP[@]}"; do skip+=(--skip "$t"); done
  for t in api prune team; do
    grep -qF "$bin" "$1/tests/$t" || { echo "error: the $t tests do not start $bin" >&2; exit 1; }
    # Only what the released version knows: its own list of tests.
    mapfile -t names < <("$OLD/tests/$t" --list | sed -n 's/: test$//p')
    [ ${#names[@]} -gt 0 ] || { echo "error: no $t tests" >&2; exit 1; }
    "$1/tests/$t" --exact "${names[@]}" "${skip[@]}"
  done
}
# failover <relay of> <peers of>
failover() {
  local mix; mix="$(mktemp -d)"
  mkdir "$mix/bin"
  cp "$1"/bin/{hbbs,hbbr} "$2/bin/relay-harness" "$mix/bin/"
  bash "$HERE/test-relay-backup.sh" "$mix"
  rm -rf "$mix"
}
echo "== $OLD_TAG tests against the new tether-api"; api_tests "$OLD" "$NEW"
echo "== new tests against the $OLD_TAG tether-api"; api_tests "$NEW" "$OLD"
install -m 0755 "$NEW/bin/tether-api" "$NEW/$API"
echo "== $OLD_TAG peers on the new hbbs and hbbr"; failover "$NEW" "$OLD"
echo "== new peers on the $OLD_TAG hbbs and hbbr"; failover "$OLD" "$NEW"
echo "version skew: all passed"
