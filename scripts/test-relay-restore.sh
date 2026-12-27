#!/usr/bin/env bash
# A relay's backup restored on an empty machine accepts an existing host (server/backup.sh, then
# server/install.sh), on localhost with the binaries from scripts/build-relay.sh:
#   scripts/test-relay-restore.sh [build-dir]
# No root (Linux/WSL): both machines are empty folders mounted over /etc, /var/lib and so on in a
# private namespace; systemd and the user accounts are stand-ins.
set -euo pipefail
if [ "${2:-}" != inside ]; then exec unshare -rm bash "$0" "${1:-$HOME/ha-build}" inside; fi
SRC="$(cd "$(dirname "$0")/.." && pwd)"
W=$(mktemp -d)
pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$W"' EXIT
export W PATH="$W/fake:$PATH"
mkdir -p "$W"/{fake,out} "$W/bundle"
cp -r "$1/bin" "$W/bundle/"
cp -r "$SRC"/server/{install.sh,backup.sh,systemd,caddy,sysctl} "$W/bundle/"
fail() { echo "FAIL: $1"; exit 1; }

fake() { printf '#!/bin/bash\n%s\n' "$2" > "$W/fake/$1"; chmod +x "$W/fake/$1"; }
# Active: what was restarted last. Units of the machine before are gone with its folder.
# /var/lib/stuck: hbbr does not stop.
fake systemctl 'case $1 in is-active) grep -qw -- "${@: -1}" /var/lib/running 2>/dev/null;; restart | start) shift; echo "$*" >> /var/lib/running;; stop) rm -f /var/lib/running; [ ! -e /var/lib/stuck ] || echo tether-hbbr > /var/lib/running;; *) echo "$*" >> /var/lib/calls;; esac'
# /var/lib/nouser: install.sh never ran here, so there is no user tether.
fake runuser '[ ! -e /var/lib/nouser ] || exit 1; shift 3; exec "$@"'
fake chown 'echo "$*" >> /var/lib/calls'
fake install 'args=(); while [ $# -gt 0 ]; do case $1 in -o | -g) [ ! -e /var/lib/nouser ] || exit 1; shift 2;; *) args+=("$1"); shift;; esac; done; exec /usr/bin/install "${args[@]}"'
for c in useradd usermod sysctl modprobe restorecon firewall-cmd ufw iptables; do fake $c :; done

machine() { # name: an empty machine
  local d m
  for d in /usr/local/bin /var/backups /var/lib /etc; do
    m=$W/$1${d//\//_}; mkdir -p "$m"
    [ $d != /etc ] || cp -dR /etc/passwd /etc/group /etc/alternatives "$m/"
    umount $d 2>/dev/null || true   # the machine before
    mount --bind "$m" $d
  done
  mkdir -p /etc/systemd/system /etc/sysctl.d
  printf '#!/bin/sh\necho v%s x\n' "$(sed -n 's/^CADDY_VERSION=.*:-\(.*\)}"$/\1/p' "$SRC/server/caddy/get-caddy.sh")" > /usr/local/bin/caddy
  chmod +x /usr/local/bin/caddy
}
relay_up() { # hbbs and tether-api of this machine, with its own settings
  (cd /var/lib/tether && HEALTH_PORT=28422 exec /usr/local/bin/hbbs -p 28416 -k _ -r "ws://127.0.0.1:28419") >>"$W/hbbs.log" 2>&1 &
  pids+=($!)
  (set -a; . /etc/tether/api.env; RELAY_HOST=relay.test exec /usr/local/bin/tether-api --data /var/lib/tether-api --listen 127.0.0.1:28420) >>"$W/api.log" 2>&1 &
  pids+=($!)
  for _ in $(seq 50); do curl -fs 127.0.0.1:28422/readyz >/dev/null && curl -s 127.0.0.1:28420/api/policy >/dev/null && return; sleep 0.1; done
  tail "$W/hbbs.log" "$W/api.log"; fail "the relay does not start"
}
relay_down() { kill "${pids[@]}" 2>/dev/null || true; wait "${pids[@]}" 2>/dev/null || true; pids=(); }
# RegisterPk of a host (ID, machine, public key) as a datagram: hbbs's answer (0: accepted, 2: refused).
register() {
  python3 - "$@" <<'PY'
import socket, sys
field = lambda n, b: bytes([n << 3 | 2, len(b)]) + b
ident, uuid, pk = sys.argv[1].encode(), sys.argv[2].encode(), sys.argv[3].encode().ljust(32, b"k")
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(5)
s.sendto(field(15, field(1, ident) + field(2, uuid) + field(3, pk)), ("127.0.0.1", 28416))
b = s.recv(200)  # RendezvousMessage, field 16 (two tag bytes), RegisterPkResponse { result = 1 }
assert b[:2] == b"\x82\x01", b
print(b[4] if len(b) > 4 and b[3] == 8 else 0)
PY
}
install_sh() { (cd "$W/bundle" && bash install.sh relay.test) >"$W/install.log" 2>&1 || { cat "$W/install.log"; fail "install.sh"; }; }
backup() { bash "$W/bundle/backup.sh" "$@" 2>&1; }

machine one
out=$(backup backup) && fail "made a backup of a machine without a relay"
mkdir -p /var/lib/tether
(cd "$W/out" && timeout 3 "$1/bin/hbbs" -p 28416 -k _ >/dev/null 2>&1 || true)   # makes a key pair
cp "$W"/out/id_ed25519* /var/lib/tether/
install_sh
echo TURN=0 >> /etc/tether/server.env
echo TETHER_SIG_V1=off >> /etc/tether/api.env
(umask 077; echo DUCKDNS_TOKEN=x > /etc/tether/duckdns.env)
mkdir /etc/tether/tls   # Tether Manage as a service stands beside this relay
relay_up
[ "$(register 123456789 machine-a key-a)" = 0 ] || fail "the first relay refuses a new host"
mkdir -p -m 0750 /var/lib/tether-api/download/stable/technician
echo '{}' | tee /var/lib/tether-api/download/{stable/releases.json,stable/technician/latest.json,index.html} >/dev/null
echo program > /var/lib/tether-api/download/stable/Tether.exe
echo '{"policy":1}' > /var/lib/tether-api/kept.json
echo '[]' > /var/lib/tether-api/invites.json
sleep 1   # hbbs writes the peer after its answer
key=$(cat /var/lib/tether/id_ed25519.pub)
# Written to all the time while it is copied, 500 rows at once: the copy may not hold half of them.
python3 -c '
import sqlite3, time
c = sqlite3.connect("/var/lib/tether/db_v2.sqlite3", timeout=30)
c.execute("CREATE TABLE busy (a)")
while True:
    with c: c.executemany("INSERT INTO busy VALUES (?)", [("x" * 200,)] * 500)
    time.sleep(0.01)' & writer=$!
pids+=($writer)
sleep 0.5
archive=$(backup backup | tail -n 1)
kill $writer
[ "$(stat -c %a "$archive")" = 600 ] && [ "$(stat -c %a "$(dirname "$archive")")" = 700 ] || fail "others can read the backup"
[ -z "$(ls -d /var/tmp/tether-backup.* 2>/dev/null)" ] || fail "a copy of the database was left behind"
! tar -tzf "$archive" | grep -q 'Tether.exe' || fail "release files in the backup"
! tar -tzf "$archive" | grep -q 'invites.json' || fail "invitation links in the backup"
cp "$archive" "$W/offsite.tar.gz"
out=$(backup restore "$W/offsite.tar.gz") && fail "replaced a relay without --replace-live"
grep -q "Nothing was changed" <<<"$out" || fail "no explanation: $out"
[ "$(register 123456789 machine-a key-a)" = 0 ] || fail "the refused restore touched the relay"
relay_down

machine two
[ -z "$(ls -A /var/lib)" ] && [ ! -e /etc/tether ] || fail "machine two is not empty"
head -c 300 "$W/offsite.tar.gz" > "$W/cut.tar.gz"
out=$(backup restore "$W/cut.tar.gz") && fail "restored a damaged archive"
[ ! -e /etc/tether ] || fail "a damaged archive changed the machine"
out=$(backup restore - < "$W/offsite.tar.gz") || fail "restore: $out"
[ -z "$(ls -d /var/lib/tether-restore.* 2>/dev/null)" ] || fail "the unpacked archive was left behind"
grep -q "install.sh relay.test" <<<"$out" || fail "no next step: $out"
install_sh
[ "$(cat /var/lib/tether/id_ed25519.pub)" = "$key" ] || fail "another server key"
[ "$(stat -c %a /var/lib/tether/id_ed25519)" = 600 ] && [ "$(stat -c %a /etc/tether/duckdns.env)" = 600 ] || fail "private files readable by others"
[ -z "$(find /var/lib/tether-api/download -type f 2>/dev/null)" ] || fail "the relay announces releases it does not have"
python3 -c '
import sqlite3
c = sqlite3.connect("/var/lib/tether/db_v2.sqlite3")
n = c.execute("SELECT count(*) FROM busy").fetchone()[0]
assert n and n % 500 == 0 and c.execute("PRAGMA integrity_check").fetchone()[0] == "ok", n' || fail "the peer database is not a consistent copy"
grep -qx TURN=0 /etc/tether/server.env && grep -qx TETHER_SIG_V1=off /etc/tether/api.env || fail "settings lost"
[ -e /etc/systemd/system/tether-ddns.timer ] && grep -q "enable --now tether-backup.timer" /var/lib/calls || fail "timers not installed"
grep -qx -- "-R tether:tether /var/lib/tether" /var/lib/calls && grep -qx -- "-R tether-api:tether-api /var/lib/tether-api" /var/lib/calls || fail "files stay with root"
grep -qx -- "-R root:tether-https /etc/tether/tls" /var/lib/calls || fail "the front end cannot read the key of Tether Manage's page"
grep -q policy /var/lib/tether-api/kept.json || fail "data of tether-api lost"
relay_up
[ "$(curl -s 127.0.0.1:28422/peer-pk/123456789 | base64 -d | cut -c 1-5)" = key-a ] || fail "the relay does not know the host"
[ "$(register 123456789 machine-b key-b)" = 2 ] || fail "another computer got the ID of the host"
[ "$(register 123456789 machine-a key-a)" = 0 ] || fail "the existing host is refused"
echo "ok: the restored relay accepts the existing host and nobody else under its ID"
relay_down
ADMIN_PUB_KEY=key-1,key-2 install_sh
[ "$(sort /etc/tether/api.env)" = "$(printf 'ADMIN_PUB_KEY=key-1,key-2\nTETHER_SIG_V1=off')" ] || fail "install.sh with ADMIN_PUB_KEY: $(cat /etc/tether/api.env)"
grep -qx tether-hbbr /var/lib/running || fail "install.sh restarts hbbr together with the front end"
grep -qx nf_conntrack /etc/modules-load.d/tether.conf || fail "the connection-tracking limit is lost at a restart"

# TLS on port 80: only when asked, kept by a later run, and gone when switched off.
port80() { echo "$(grep -c '^TLS_PORT_80=on$' /etc/tether/server.env) $(ls /etc/tether/caddy.d/port80.* 2>/dev/null | wc -l)"; }
[ "$(port80)" = "0 0" ] || fail "TLS on port 80 without being asked: $(port80)"
TLS_PORT_80=on install_sh; install_sh
[ "$(port80)" = "1 2" ] || fail "a later run dropped TLS on port 80: $(port80)"
TLS_PORT_80=off install_sh
[ "$(port80)" = "0 0" ] && grep -qx TURN=0 /etc/tether/server.env || fail "TLS on port 80 stays, or other settings are gone: $(port80)"

# The only relay takes the indexes from the archive (docs/deployment.md, step 8).
tar -xzp --no-same-owner -C / --wildcards 'var/lib/tether-api/download/*.json' --exclude=latest.json < "$W/offsite.tar.gz" || fail "no release indexes in the archive"
[ "$(cat /var/lib/tether-api/download/stable/releases.json)" = '{}' ] && [ "$(find /var/lib/tether-api/download -type f | wc -l)" = 1 ] || fail "the indexes from the archive"

echo program > /var/lib/tether-api/download/stable/Tether.exe
echo newer > /var/lib/tether-api/download/stable/releases.json
echo other > /var/lib/tether-api/kept.json
touch /var/lib/stuck
out=$(backup restore "$W/offsite.tar.gz" --replace-live) && fail "went on with a running service"
rm /var/lib/stuck
grep -q "started again" <<<"$out" || fail "no word about the services: $out"
for s in tether-https tether-api tether-hbbs tether-hbbr; do systemctl is-active -q $s || fail "$s stays off after a refused restore"; done
grep -q other /var/lib/tether-api/kept.json || fail "the refused restore changed the data"
rm /var/backups/tether-relay/*.tar.gz
out=$(backup restore "$W/offsite.tar.gz" --replace-live) || fail "restore over a live relay: $out"
grep -q policy /var/lib/tether-api/kept.json || fail "the data was not replaced"
[ -e /var/lib/tether-api/download/stable/Tether.exe ] && grep -q newer /var/lib/tether-api/download/stable/releases.json || fail "the releases of the live relay were changed"
saved=$(ls /var/backups/tether-relay/*.tar.gz)
tar -xzOf "$saved" var/lib/tether-api/kept.json | grep -qx other || fail "the replaced state was not saved"
# Without a server key too: the rest of the data has no other copy.
rm /var/lib/tether/id_ed25519
echo keyless > /var/lib/tether-api/kept.json
sleep 1; out=$(backup restore "$W/offsite.tar.gz" --replace-live) || fail "restore over a relay without a key: $out"
keyless=$(ls -1t /var/backups/tether-relay/*.tar.gz | head -n 1)
[ "$keyless" != "$saved" ] && tar -xzOf "$keyless" var/lib/tether-api/kept.json | grep -qx keyless || fail "the state without a server key was not saved"
[ "$(cat /var/lib/tether/id_ed25519.pub)" = "$key" ] && [ -s /var/lib/tether/id_ed25519 ] || fail "the server key is not back"
rm "$keyless"
# A damaged relay: no download folder, and a peer database SQLite cannot read.
for d in damaged nouser; do
  rm -rf /var/lib/tether-api/download
  if [ $d = damaged ]; then echo damaged > /var/lib/tether/db_v2.sqlite3; else touch /var/lib/nouser; fi
  before=$(md5sum < /var/lib/tether/db_v2.sqlite3)
  if [ $d = damaged ]; then out=$(backup backup) && fail "a daily backup took a damaged database"; fi
  sleep 1; out=$(backup restore "$W/offsite.tar.gz" --replace-live) || fail "restore over a relay ($d): $out"
  raw=$(ls -1t /var/backups/tether-relay/*.tar.gz | head -n 1)
  [ "$raw" != "$saved" ] && [ "$(tar -xzOf "$raw" var/lib/tether/db_v2.sqlite3 | md5sum)" = "$before" ] || fail "the database was not saved as it is ($d)"
  [ "$(stat -c %a /var/lib/tether-api/download)" = 750 ] || fail "the front end cannot read the download folder"
  rm -f "$raw" /var/lib/nouser
done
for i in $(seq 20); do touch -d "-$i days" "/var/backups/tether-relay/old-$i.tar.gz"; done
sleep 1; new=$(backup backup | tail -n 1)
[ "$(ls /var/backups/tether-relay/*.tar.gz | wc -l)" = 14 ] && [ -s "$new" ] && [ -s "$saved" ] || fail "retention"
# Room only once 5 archives or fewer are left: the oldest go, then the backup is made.
fake df 'n=$(ls /var/backups/tether-relay/*.tar.gz | wc -l); echo; echo "x 1 1 $(cat /var/lib/room.$n 2>/dev/null || echo 1000)"'
for n in 2 3 4 5; do echo 90000000 > /var/lib/room.$n; done
sleep 1; new=$(backup backup | tail -n 1) || fail "no old archive deleted to make room"
[ "$(ls /var/backups/tether-relay/*.tar.gz | wc -l)" = 6 ] && [ -s "$new" ] && [ -s "$saved" ] || fail "no backup although old archives could go"
rm /var/lib/room.*
out=$(backup backup) && fail "made a backup without room"
[ "$(ls /var/backups/tether-relay/*.tar.gz | wc -l)" = 2 ] && [ -s "$new" ] || fail "the newest two archives do not stay"
rm /var/lib/tether/id_ed25519
echo unsaved > /var/lib/tether-api/kept.json
out=$(backup restore "$W/offsite.tar.gz" --replace-live) && fail "replaced a relay it could not save"
grep -qx unsaved /var/lib/tether-api/kept.json || fail "data lost although it could not be saved"
echo "relay backup and restore: all passed"
