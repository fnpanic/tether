#!/usr/bin/env bash
# server/manage/install.sh and backup.sh without root and without installing anything (Linux/WSL), with a real
# Caddy, empty folders over /etc and so on, and stand-ins for systemd and the user accounts:
#   scripts/test-manage-service-install.sh [tools-dir] [tether-manage-server]
#                                          (scripts/fetch-monitoring-tools.sh <dir> files)
# Without the second argument the service is a stand-in, too, and three checks look at what it was sent.
# Clean install, who gets in, settings kept, update and way back, backup and restore, beside a relay.
set -euo pipefail
if [ "${3:-}" != inside ]; then exec unshare -rmn bash "$0" "${1:-$HOME/mon-tools}" "${2:-}" inside; fi
SRC="$(cd "$(dirname "$0")/.." && pwd)"
W=$(mktemp -d)
trap 'kill $(cat "$W"/pid.* 2>/dev/null) 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$W"' EXIT
ip link set lo up
# The server, somebody in the office, somebody elsewhere.
for a in 10.9.0.1 10.20.1.5 192.0.2.7; do ip addr add $a/32 dev lo; done
fail() { echo "FAIL: $1"; tail -n 5 "$W"/log.* 2>/dev/null; exit 1; }
has() { grep -qF -- "$1" <<<"$2"; }
export W REAL="${2:-}"
mkdir -p "$W"/{fake,bin}
cp "$(find "$1" -name caddy -type f | head -n1)" "$W/caddy" || fail "no caddy under $1"

# The bundle as scripts/build-manage-service.sh packs it, with a certificate of Caddy's own for the relay.
bundle() { # version
  B=$W/bundle-$1; mkdir -p "$B"; cp -R "$SRC/server/manage" "$SRC/server/caddy" "$B/"; mkdir -p "$B/manage/bin"
  if [ -n "$REAL" ]; then cp "$REAL" "$B/manage/bin/tether-manage-server"; echo "$1" >>"$B/manage/bin/tether-manage-server"
  else sed "s/@V@/$1/" "$W/stand-in" >"$B/manage/bin/tether-manage-server"; fi
  chmod +x "$B/manage/bin/tether-manage-server"
}
cat >"$W/stand-in" <<'PY'
#!/usr/bin/env python3
import http.server, os, sys
if sys.argv[1] == "--version":
    print("tether-manage-server @V@")
elif sys.argv[1] == "log-key":
    print("LOGKEY")
elif sys.argv[1] == "run":
    for k in ("PUBLIC_URL", "RELAYS", "ADMIN_PUB_KEY"):
        if not os.environ.get(k):
            sys.exit(k + " is missing")
    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(s):
            body = {"/healthz": "ok", "/seen": "%s %s %s" % (s.headers["X-Forwarded-For"], s.headers["X-Real-IP"], s.headers["Host"]), "/": "page @V@"}.get(s.path)
            s.send_response(200 if body else 404); s.end_headers(); s.wfile.write((body or "").encode())
        def log_message(s, *a): pass
    host, port = os.environ.get("LISTEN", "127.0.0.1:21130").rsplit(":", 1)
    http.server.ThreadingHTTPServer((host, int(port)), H).serve_forever()
PY
bundle 1.0.0; bundle 2.0.0; bundle 3.0.0
printf '#!/bin/sh\n[ "$1" = run ] && exit 1\necho tether-manage-server 3.0.0\n' >"$W/bundle-3.0.0/manage/bin/tether-manage-server"

fake() { printf '#!/bin/bash\n%s\n' "$2" >"$W/fake/$1"; chmod +x "$W/fake/$1"; }
# Starts the two services as their units say; everything else only counts as started.
fake systemctl 'unit() { echo "/etc/systemd/system/$1.service"; }
stop() { [ ! -e "$W/pid.$1" ] || { kill "$(cat "$W/pid.$1")" 2>/dev/null; while kill -0 "$(cat "$W/pid.$1")" 2>/dev/null; do /bin/sleep 0.05; done; rm "$W/pid.$1"; }; }
start() {
  stop "$1"; echo "$1" >>"$W/calls"
  case $1 in tether-manage | tether-https) ;; *) echo $$ >"$W/on.$1"; return ;; esac
  mapfile -t e < <(for f in $(sed -n "s/^EnvironmentFile=-\{0,1\}//p" "$(unit "$1")"); do grep -v "^ *\(#\|$\)" "$f"; done; sed -n "s/^Environment=//p" "$(unit "$1")" | tr " " "\n")
  mkdir -p /run/tether-manage
  env -i PATH="$PATH" "${e[@]}" $(sed -n "s/^ExecStart=//p" "$(unit "$1")") >"$W/log.$1" 2>&1 9>&- &
  echo $! >"$W/pid.$1"
}
active() { [ -e "$W/on.$1" ] || { [ -e "$W/pid.$1" ] && kill -0 "$(cat "$W/pid.$1")" 2>/dev/null; }; }
cmd=$1; shift; [ "$1" != -q ] && [ "$1" != --quiet ] && [ "$1" != --now ] || shift
case $cmd in is-active) active "${1%.service}" ;; restart) for u; do start "$u"; done ;; stop) for u; do stop "$u"; done ;; esac'
fake install 'args=(); while [ $# -gt 0 ]; do case $1 in -o | -g) shift 2;; *) args+=("$1"); shift;; esac; done; exec /usr/bin/install "${args[@]}"'
fake runuser 'shift 3; exec "$@"'
fake journalctl 'cat "$W/log.$2"'
fake sleep 'exec /bin/sleep 0.05'
for c in useradd usermod chown sysctl modprobe restorecon ufw iptables; do fake $c :; done
# $W/cut: a run stops here, after the files were replaced and before anything is started.
fake firewall-cmd '[ ! -e "$W/cut" ] || [ "${@: -1}" != --reload ]'
export PATH="$W/fake:$PATH"

machine() { # name: an empty computer
  local d m
  kill $(cat "$W"/pid.* 2>/dev/null) 2>/dev/null || true
  rm -f "$W"/pid.* "$W"/on.* "$W"/calls; : >"$W/calls"
  for d in /usr/local/bin /var/backups /var/lib /etc; do
    m=$W/$1${d//\//_}; mkdir -p "$m"
    [ $d != /etc ] || cp -dR /etc/passwd /etc/group /etc/alternatives /etc/ssl "$m/" 2>/dev/null || true
    umount $d 2>/dev/null || true
    mount --bind "$m" $d
  done
  mount -t tmpfs none /run
  mkdir -p /etc/systemd/system /etc/sysctl.d
  cp "$W/caddy" /usr/local/bin/
}
M=/usr/local/bin/tether-manage-server
E=/etc/tether/manage.env
run() { local v=$1; shift; out="$(env "$@" bash "$W/bundle-$v/manage/install.sh" 2>&1)"; }
from() { # address path: what somebody there gets
  curl -sk --noproxy '*' --max-time 5 --interface "$1" --resolve manage.test:443:10.9.0.1 -H "X-Forwarded-For: 1.2.3.4" -H "X-Real-IP: 1.2.3.4" -w ' %{http_code}' "https://manage.test$2"
}
cert() { # name for file
  openssl req -x509 -newkey rsa:2048 -nodes -days "${3:-90}" -subj "/CN=$1" -addext "subjectAltName=DNS:$1" -keyout "$W/$2.key" -out "$W/$2.crt" 2>/dev/null
}
v=$(sed -n 's/^CADDY_VERSION=.*:-\(.*\)}"$/\1/p' "$SRC/server/caddy/get-caddy.sh")
case "$("$W/caddy" version)" in "v$v "*) ;; *) fail "the tools have $("$W/caddy" version), server/caddy/get-caddy.sh installs $v" ;; esac
cert manage.test ok; cert other.test other; cert manage.test soon 5
OK=(PUBLIC_URL=https://manage.test RELAYS=https://relay.test,https://relay2.test ADMIN_PUB_KEY=11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo= MANAGE_ALLOW=10.20.0.0/16
  MANAGE_TLS_CERT="$W/ok.crt" MANAGE_TLS_KEY="$W/ok.key")

machine one
run 1.0.0 && fail "installed without any setting"
for k in PUBLIC_URL RELAYS ADMIN_PUB_KEY MANAGE_ALLOW "networks of your office and VPN" "Nothing was changed"; do has "$k" "$out" || fail "does not explain $k: $out"; done
refused() { # what is wrong, word of the message
  run 1.0.0 "${OK[@]}" "$1" && fail "took $1"
  has "$2" "$out" && has "Nothing was changed" "$out" || fail "$1: $out"
  [ ! -e /etc/tether ] && [ ! -e $M ] && [ ! -s "$W/calls" ] || fail "$1 changed the machine"
}
for u in http://manage.test https://manage.test/x https://manage.test:8443 https://10.9.0.1 https://localhost; do refused "PUBLIC_URL=$u" "PUBLIC_URL must be"; done
refused MANAGE_ALLOW=0.0.0.0/0 "is everybody"
refused MANAGE_ALLOW=office "not an address"
refused MANAGE_ALLOW=10.300.0.0/16 "does not accept"
refused MANAGE_TLS_KEY= "belong together"
refused MANAGE_TLS_CERT="$W/other.crt" "is not for manage.test"
refused MANAGE_TLS_KEY="$W/other.key" "is not the key of"
for r in relay.test http://relay.test https://relay.test,relay2.test https://relay.test/x https://relay.test,https://relay2.test,ftp://x; do refused "RELAYS=$r" "is not the address of a relay"; done
refused RELAYS=, "names no relay"
for k in x 11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHUR 11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=,x; do refused "ADMIN_PUB_KEY=$k" "is not a public key"; done
refused LISTEN=0.0.0.0:21130 "in TRUSTED_PROXY"
for l in 21130 localhost:21130; do refused "LISTEN=$l" "LISTEN must be"; done
refused TRUSTED_PROXY=proxy "is not an IP address"
for n in 0 x -1; do refused "AUDIT_DAYS=$n" "AUDIT_DAYS must be"; refused "AUDIT_MB=$n" "AUDIT_MB must be"; done

run 1.0.0 "${OK[@]}" HTTPS_PROXY=http://user:SECRET@127.0.0.1:9 || fail "clean install: $out"
[ "$(from 10.20.1.5 /healthz)" = "ok 200" ] || fail "the office cannot open the page: $(from 10.20.1.5 /healthz)"
case "$(from 192.0.2.7 /healthz)" in "This page can only"*" 403") ;; *) fail "somebody elsewhere gets: $(from 192.0.2.7 /healthz)" ;; esac
[ -n "$REAL" ] || [ "$(from 10.20.1.5 /seen)" = "10.20.1.5 10.20.1.5 manage.test 200" ] || fail "the service sees another address: $(from 10.20.1.5 /seen)"
has "answers on https://manage.test" "$out" && has "Only these addresses can open it: 10.20.0.0/16" "$out" && has "user add" "$out" || fail "last words: $out"
[ -n "$REAL" ] || has LOGKEY "$out" || fail "the log key is not shown: $out"
! has SECRET "$out" && ! has WARNING "$out" || fail "warns, or shows the proxy password: $out"
[ "$(stat -c %a $E) $(stat -c %a /var/lib/tether-manage) $(stat -c %a /etc/tether/tls/manage.key)" = "600 700 640" ] || fail "modes: $(stat -c '%a %n' $E /var/lib/tether-manage /etc/tether/tls/manage.key)"
! find /etc/tether /etc/systemd /usr/local/bin -type f -perm -004 -exec grep -l 'SECRET\|PRIVATE KEY' {} + | grep -v 'manage-server\|caddy$' || fail "secrets everybody can read"
grep -qx 'tether-manage' "$W/calls" || fail "the service was not started by its unit"

echo account >/var/lib/tether-manage/kept
echo "# mine" >>$E
run 1.0.0 || fail "after a line of my own: $out"
state() { cat $E /etc/tether/sites.d/* /etc/tether/tls/* | md5sum; cat "$W"/pid.*; }
before=$(state)
run 1.0.0 || fail "second run: $out"
[ "$(state)" = "$before" ] || fail "a second run changed settings or restarted something"
[ "$(cat /var/lib/tether-manage/kept)" = account ] || fail "data lost"
run 1.0.0 AUDIT_DAYS=30 || fail "one setting: $out"
grep -qx AUDIT_DAYS=30 $E && ! grep -q '^#AUDIT_DAYS' $E && grep -qx "# mine" $E && [ "$(grep -c '^[A-Z]' $E)" = 8 ] || fail "manage.env after one setting: $(grep -v '^#' $E)"
[ "$(state)" != "$before" ] || fail "a new setting without a restart"
! grep -q AUDIT_DAYS=30 $E.previous && grep -qx "# mine" $E.previous && [ "$(stat -c %a $E.previous)" = 600 ] || fail "the settings before are not kept"
pid=$(cat "$W/pid.tether-manage")
sed -i 's/^AUDIT_DAYS=.*/AUDIT_DAYS=31/' $E
run 1.0.0 || fail "a setting changed by hand: $out"
[ "$(cat "$W/pid.tether-manage")" != "$pid" ] && tr '\0' '\n' <"/proc/$(cat "$W/pid.tether-manage")/environ" | grep -qx AUDIT_DAYS=31 || fail "a setting changed by hand does not reach the service"
pid=$(cat "$W/pid.tether-manage"); run 1.0.0 && [ "$(cat "$W/pid.tether-manage")" = "$pid" ] || fail "restarts each time after a change by hand"
sed -i 's/^AUDIT_DAYS=.*/AUDIT_DAYS=0/' $E
run 1.0.0 && fail "took a wrong setting made by hand"
sed -i 's/^AUDIT_DAYS=.*/AUDIT_DAYS=30/' $E; run 1.0.0 || fail "back to a right setting: $out"
web=$(cat "$W/pid.tether-https"); run 1.0.0 MANAGE_ALLOW=192.0.2.0/24,10.20.0.0/16 MANAGE_TLS_CERT="$W/soon.crt" MANAGE_TLS_KEY="$W/soon.key" || fail "two networks: $out"
[ "$(from 192.0.2.7 /healthz)" = "ok 200" ] && [ "$(cat "$W/pid.tether-https")" != "$web" ] || fail "the second network is refused: $out"
has "ends within 30 days" "$out" || fail "no word about the certificate: $out"
run 1.0.0 MANAGE_ALLOW=all || fail "all: $out"
has "open to EVERYBODY" "$out" || fail "open to everybody without a warning: $out"
touch "$W/cut"; run 1.0.0 MANAGE_ALLOW=10.20.0.0/16 && fail "content although the firewall refused"
case "$(from 192.0.2.7 /healthz)" in "ok 200") ;; *) fail "the cut run restarted something" ;; esac
rm "$W/cut"; run 1.0.0 && case "$(from 192.0.2.7 /)" in *" 403") ;; *) fail "stays open" ;; esac
echo "ok: clean install, settings, who gets in"

# A new Caddy comes with this download. Refused for want of a backup, and cut short: the next run finishes it all.
{ cat "$W/caddy"; echo; } >"$W/caddy2"; chmod +x "$W/caddy2"
printf 'cmp -s "$W/caddy2" /usr/local/bin/caddy || install -m 0755 "$W/caddy2" "$1"\n' >"$W/bundle-2.0.0/caddy/get-caddy.sh"
pids=$(cat "$W"/pid.*)
fake df 'echo; echo "x 1 1 1000"'
run 2.0.0 && fail "updated without a backup"
has "not enough free space" "$out" && has "Nothing was changed" "$out" || fail "no room for the backup: $out"
cmp -s "$W/caddy" /usr/local/bin/caddy && [ ! -e /usr/local/bin/caddy.new ] && cmp -s $M "$W/bundle-1.0.0/manage/bin/tether-manage-server" || fail "a refused update changed something"
rm "$W/fake/df"
touch "$W/cut"; run 2.0.0 && fail "content although the firewall refused the update"
[ "$(cat "$W"/pid.*)" = "$pids" ] || fail "the cut update restarted something"
rm "$W/cut"; run 2.0.0 || fail "update: $out"
for p in $pids; do ! kill -0 "$p" 2>/dev/null || fail "after a cut update an old program still runs"; done
cmp -s "/proc/$(cat "$W/pid.tether-https")/exe" "$W/caddy2" || fail "the old Caddy still runs"
cmp -s $M "$W/bundle-2.0.0/manage/bin/tether-manage-server" && cmp -s $M.previous "$W/bundle-1.0.0/manage/bin/tether-manage-server" || fail "the update did not keep the version before"
saved=$(ls /var/backups/tether-manage/*.tar.gz) || fail "no backup before the update"
[ "$(stat -c %a "$saved")" = 600 ] && [ "$(stat -c %a /var/backups/tether-manage)" = 700 ] || fail "others can read the backup"
run 2.0.0 && cmp -s $M.previous "$W/bundle-1.0.0/manage/bin/tether-manage-server" || fail "a second run forgot the version before"
run 3.0.0 && fail "content with a service that does not start"
back=$(sed -n 's/^Back to the version before: //p' <<<"$out" | sed 's/sudo //g'); [ -n "$back" ] || fail "no way back named: $out"
eval "$back"; for _ in $(seq 50); do [ "$(from 10.20.1.5 /healthz)" != "ok 200" ] || break; sleep 1; done
[ "$(from 10.20.1.5 /healthz)" = "ok 200" ] && cmp -s $M "$W/bundle-2.0.0/manage/bin/tether-manage-server" || fail "the way back does not work"
echo "ok: update and way back"

backup() { bash "$W/bundle-2.0.0/manage/backup.sh" "$@" 2>&1; }
for i in $(seq 20); do touch -d "-$i days" "/var/backups/tether-manage/old-$i.tar.gz"; done
archive=$(backup backup) || fail "backup: $archive"
[ "$(ls /var/backups/tether-manage/*.tar.gz | wc -l)" = 14 ] && [ -s "$archive" ] || fail "retention"
cp "$archive" "$W/off.tar.gz"
# Room only once 5 archives or fewer are left: the oldest go, then the backup is made.
fake df 'n=$(ls /var/backups/tether-manage/*.tar.gz | wc -l); echo; echo "x 1 1 $((n > 5 ? 1000 : 90000000))"'
new=$(backup backup) || fail "no old archive deleted to make room: $new"
[ "$(ls /var/backups/tether-manage/*.tar.gz | wc -l)" = 6 ] && [ -s "$new" ] || fail "no backup although old archives could go"
# 1 GB free is enough for a server of its own, not beside a relay.
fake df 'echo; echo "x 1 1 1048576"'
out=$(backup backup) || fail "1 GB free: $out"
touch /etc/tether/server.env; out=$(backup backup) && fail "a backup that stops a relay from taking releases"
rm /etc/tether/server.env "$W/fake/df"
[ "$(ls /var/backups/tether-manage/*.tar.gz | wc -l)" = 2 ] || fail "the newest two archives do not stay"
echo other >/var/lib/tether-manage/kept
out=$(backup restore "$W/off.tar.gz") && fail "replaced a service without --replace-live"
has "Nothing was changed" "$out" && [ "$(cat /var/lib/tether-manage/kept)" = other ] || fail "refused restore: $out"
out=$(backup restore "$W/off.tar.gz" --replace-live) || fail "restore: $out"
[ "$(cat /var/lib/tether-manage/kept)" = account ] || fail "the data was not replaced"
[ "$(tar -xzOf "$(ls -1t /var/backups/tether-manage/*.tar.gz | head -n 1)" var/lib/tether-manage/kept)" = other ] || fail "the replaced data was not saved"
run 2.0.0 && [ "$(from 10.20.1.5 /healthz)" = "ok 200" ] || fail "after the restore: $out"

machine two
out=$(backup backup) && fail "a backup of nothing"
head -c 300 "$W/off.tar.gz" >"$W/cut.tar.gz"
out=$(backup restore "$W/cut.tar.gz") && fail "took a damaged archive"
tar -czf "$W/relay.tar.gz" -C / etc/passwd
out=$(backup restore "$W/relay.tar.gz") && fail "took another archive"
[ ! -e $E ] && [ -z "$(ls /var/lib)" ] || fail "a refused restore left something: $(ls /var/lib)"
out=$(backup restore - <"$W/off.tar.gz") || fail "restore on a new machine: $out"
run 2.0.0 || fail "install after the restore: $out"
[ "$(cat /var/lib/tether-manage/kept)" = account ] && grep -qx "# mine" $E && [ "$(stat -c %a $E) $(stat -c %a /var/lib/tether-manage)" = "600 700" ] && [ "$(from 10.20.1.5 /healthz)" = "ok 200" ] || fail "restored: $(ls -la $E /var/lib/tether-manage)"
[ -z "$(ls -d /var/lib/tether-manage-restore.* 2>/dev/null)" ] || fail "the unpacked archive was left behind"
echo "ok: backup and restore"

machine three
# No own certificate, and no internet here: installed, but nobody can open it, and it says why.
run 1.0.0 "${OK[@]}" MANAGE_TLS_CERT= MANAGE_TLS_KEY= && fail "content without a certificate"
has "NOBODY CAN OPEN IT YET" "$out" && has "Let's Encrypt must find manage.test" "$out" && has "MANAGE_TLS_CERT" "$out" || fail "no certificate: $out"
run 1.0.0 MANAGE_TLS_CERT="$W/ok.crt" MANAGE_TLS_KEY="$W/ok.key" || fail "from an automatic to an own certificate: $out"

# A relay on the same machine, installed after the service and with its own installer; then the service again.
cp -R "$SRC"/server/{install.sh,backup.sh,systemd,sysctl} "$W/bundle-1.0.0/"
for b in hbbs hbbr tether-api; do install -D /bin/true "$W/bundle-1.0.0/bin/$b"; done
perl -0pi -e 's/\ttls \{.*?\n\t\}\n/\ttls internal\n/s; s/\tadmin off\n/\tadmin off\n\tskip_install_trust\n/' "$W/bundle-1.0.0/caddy/Caddyfile"
relay() { mkdir -p /var/lib/tether; echo key >/var/lib/tether/id_ed25519.pub; (cd "$W/bundle-1.0.0" && bash install.sh relay.test) >"$W/log.relay" 2>&1 || fail "the relay's installer"; }
page() { curl -sk --noproxy '*' --max-time 5 --resolve relay.test:443:10.9.0.1 https://relay.test/; }
both() {
  for _ in $(seq 100); do [ "$(page)" != "Tether relay" ] || break; sleep 1; done
  [ "$(page)" = "Tether relay" ] || fail "$1: the relay does not answer: $(page)"
  [ "$(from 10.20.1.5 /healthz)" = "ok 200" ] || fail "$1: Tether Manage does not answer"
  case "$(from 192.0.2.7 /)" in *" 403") ;; *) fail "$1: open to everybody" ;; esac
}
relay; both "a relay beside the service"
cp /etc/tether/Caddyfile "$W/Caddyfile"; web=$(cat "$W/pid.tether-https")
run 1.0.0 || fail "again, beside a relay: $out"
cmp -s /etc/tether/Caddyfile "$W/Caddyfile" && [ "$(cat "$W/pid.tether-https")" = "$web" ] || fail "changed or restarted the relay's front end"

machine four
relay; [ -z "$(ls /etc/tether/sites.d)" ] || fail "a relay alone has a site of another program"
cp /etc/systemd/system/tether-https.service "$W/unit"
run 1.0.0 "${OK[@]}" PUBLIC_URL=https://relay.test MANAGE_TLS_CERT= MANAGE_TLS_KEY= && fail "took the relay's name"
run 1.0.0 "${OK[@]}" || fail "beside a relay: $out"
both "beside a relay"
cmp -s /etc/tether/Caddyfile "$W/bundle-1.0.0/caddy/Caddyfile" && cmp -s /etc/systemd/system/tether-https.service "$W/unit" || fail "the relay's web server files were changed"
has "Restarting the front end of the relay" "$out" || fail "no word about the relay: $out"
sed -i '/sites\.d/d' /etc/tether/Caddyfile
run 1.0.0 && fail "took a relay that does not serve the page"
has "update it first" "$out" || fail "old relay: $out"
sed -i 's/^PROXY=.*/PROXY=nginx/' /etc/tether/server.env
rm -r /etc/tether/tls
run 1.0.0 MANAGE_ALLOW=10.20.0.0/16 && fail "content without a page"
has "Set up your web server" "$out" && has "cannot check" "$out" || fail "a relay with nginx: $out"
has "systemctl reload tether-https" "$out" && cmp -s "$W/ok.crt" /etc/tether/tls/manage.crt && cmp -s "$W/ok.key" /etc/tether/tls/manage.key &&
  [ "$(stat -c %a /etc/tether/tls/manage.key)" = 640 ] || fail "no certificate for the relay's nginx: $out"
for f in crt key; do grep -q " /etc/tether/tls/manage.$f;" "$W/bundle-1.0.0/manage/site.nginx.conf" || fail "the nginx sample names another $f"; done
echo "Tether Manage as a service, installer: all passed"
