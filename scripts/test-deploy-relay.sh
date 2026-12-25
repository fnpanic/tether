#!/usr/bin/env bash
# scripts/deploy-relay-update.sh against a fake relay (Linux/WSL, no root): the real script, with
# ssh, scp, sudo and systemctl replaced and the target folders mounted over in a private namespace.
# Two rollouts, then the first one's state comes back with the printed rollback command.
set -euo pipefail
if [ "${1:-}" != inside ]; then exec unshare -rm bash "$0" inside; fi
SRC="$(cd "$(dirname "$0")" && pwd)"
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT
export HOME=$W/home PATH="$W/fake:$PATH" LOG=$W/log
mkdir -p "$HOME" "$W"/{fake,repo/scripts,dirs}; cp "$SRC/deploy-relay-update.sh" "$W/repo/scripts/"
for d in /usr/local/bin /etc/systemd /var/backups /var/lib /etc; do   # /etc last: it hides the others
  m=$W/dirs/${d//\//_}; mkdir -p "$m"; [ $d = /etc ] && cp -dR /etc/passwd /etc/group /etc/alternatives "$m/"
  [ $d = /etc/systemd ] || mount --bind "$m" $d
done
mkdir -p /etc/tether /etc/systemd/system /var/lib/tether /var/lib/tether-api/download
echo key > /var/lib/tether/id_ed25519; echo RELAY_HOST=relay.test > /etc/tether/server.env

fake() { printf '#!/bin/bash\n%s\n' "$2" > "$W/fake/$1"; chmod +x "$W/fake/$1"; }
fake ssh 'shift 3; cd; exec bash -c "$*"'
fake scp 'shift 3; t=${@: -1}; cp "${@:1:$#-1}" "$HOME/${t#*:}"'
fake sudo '[ "$1" = -u ] && shift 2; exec env "$@"'
fake systemctl 'case $1 in show) echo "$FAKE_PID";; cat) [ -e "$HOME/ddns" ];; restart | enable) echo "$*" >> "$LOG";; esac'
fake journalctl :
fake curl 'case "$*" in *http_code*) printf 200;; esac'
fake restorecon :
fake install 'args=(); while [ $# -gt 0 ]; do case $1 in -o | -g) shift 2;; *) args+=("$1"); shift;; esac; done; exec /usr/bin/install "${args[@]}"'   # one user in this namespace
fake sha256sum 'case "$1" in /proc/*) exec /usr/bin/sha256sum "/usr/local/bin/$(cat "$HOME/running" 2>/dev/null || echo hbbs)";; esac; exec /usr/bin/sha256sum "$@"'
export FAKE_PID=1
printf '#!/bin/sh\n' > /usr/local/bin/caddy; chmod +x /usr/local/bin/caddy

bundle() { # content of every file
  local b=$W/repo/dist/linux-relay; mkdir -p "$b"/{bin,systemd,caddy}
  # One content for the three programs, so the fake "running" file matches each of them.
  for f in hbbs hbbr tether-api; do printf '#!/bin/sh\necho %s\n' "$1" > "$b/bin/$f"; done
  for f in hbbs hbbr api ddns; do echo "$1" > "$b/systemd/tether-$f.service"; done
  echo "$1" > "$b/caddy/Caddyfile"
  cp "$SRC/../server/backup.sh" "$b/"; cp "$SRC"/../server/systemd/tether-backup.* "$b/systemd/"
  (cd "$W/repo/dist" && find ./linux-relay -type f -exec /usr/bin/sha256sum -b {} + > SHA256SUMS)
}
state() { cat /usr/local/bin/{hbbs,hbbr,tether-api} /etc/tether/Caddyfile /etc/systemd/system/*.service; }
run() { bash "$W/repo/scripts/deploy-relay-update.sh" u@relay key 2>&1; }
fail() { echo "FAIL: $1"; exit 1; }

bundle one
out=$(run) && fail "replaced a missing or different hbbr without HBBR=1"
grep -q "HBBR=1" <<<"$out" || fail "no hint at HBBR=1: $out"
[ ! -e /usr/local/bin/hbbs ] || fail "changed something before the hbbr check"
out=$(HBBR=1 run) || fail "first rollout: $out"
one=$(state)
backups() { ls /var/backups/tether-relay/*.tar.gz | wc -l; }
[ "$(backups)" = 1 ] || fail "no backup of the data before the rollout"
[ -e /usr/local/bin/tether-backup ] && grep -q "enable --now tether-backup.timer" "$LOG" || fail "daily backup not installed"
mv /var/lib/tether/id_ed25519 /tmp/key.$$; touch /var/lib/tether/id_ed25519
sleep 1; bundle two
out=$(HBBR=1 run) && fail "went on without a backup"
[ "$(state)" = "$one" ] || fail "changed something without a backup"
mv /tmp/key.$$ /var/lib/tether/id_ed25519
printf '#!/bin/sh\n# new caddy\n' > "$W/repo/dist/linux-relay/bin/caddy"
(cd "$W/repo/dist" && find ./linux-relay -type f -exec /usr/bin/sha256sum -b {} + > SHA256SUMS)
out=$(HBBR=1 run) || fail "second rollout: $out"
[ "$(state)" != "$one" ] || fail "second rollout changed nothing"
grep -q "restart tether-api tether-hbbs tether-hbbr" "$LOG" || fail "services not restarted"
back=$(sed -n 's/^Rollback: //p' <<<"$out")
grep -q "new caddy" /usr/local/bin/caddy || fail "caddy of the bundle not installed"
out=$(HBBR=1 run) || fail "repeated rollout: $out"
grep -q "replaced no file" <<<"$out" && ! grep -q "^Rollback" <<<"$out" || fail "a repeated run offers a rollback to itself: $out"
eval "$back"
[ "$(state)" = "$one" ] || fail "rollback did not restore the first rollout"
! grep -q "new caddy" /usr/local/bin/caddy || fail "rollback left the new caddy"
echo one > /etc/systemd/system/tether-ddns.service; touch "$HOME/ddns"   # a ddns unit exists and its update fails (the fake journal is empty)
out=$(HBBR=1 run) || fail "rollout with failing ddns: $out"
grep -q "old unit restored" <<<"$out" && grep -qx one /etc/systemd/system/tether-ddns.service || fail "ddns unit not restored: $out"
cp "$W/repo/dist/linux-relay/systemd/tether-ddns.service" /etc/systemd/system/
out=$(HBBR=1 run) || fail "failing ddns with an unchanged unit stopped the checks: $out"
grep -q "^ok: " <<<"$out" || fail "no final ok: $out"
one=$(state)
echo PROXY=nginx >> /etc/tether/server.env
out=$(HBBR=1 run) && fail "ran on an nginx relay"
[ "$(state)" = "$one" ] || fail "changed an nginx relay"
echo "deploy-relay-update: all passed"
