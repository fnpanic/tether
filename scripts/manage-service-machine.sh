# shellcheck shell=bash
# Sourced by test-manage-service-install.sh and test-manage-service.sh: a computer to install Tether Manage as a
# service on, without root and without installing anything (Linux/WSL). Network, folders over /etc and so on, and a
# user namespace of its own, a real Caddy, and stand-ins for systemd and the user accounts.
#   . manage-service-machine.sh <tools-dir> [tether-manage-server] [...]
# Runs the calling script again inside; `machine <name>` makes the computer.
set -euo pipefail
if [ -z "${INSIDE:-}" ]; then INSIDE=1 exec unshare -rmn bash "$0" "$@"; fi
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
cp "$(find "${1:-$HOME/mon-tools}" -name caddy -type f | head -n1)" "$W/caddy" || fail "no caddy under $1"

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
bundle 1.0.0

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
  local d m i
  kill $(cat "$W"/pid.* 2>/dev/null) 2>/dev/null || true
  rm -f "$W"/pid.* "$W"/on.* "$W"/calls; : >"$W/calls"
  for d in /usr/local/bin /var/backups /var/lib /etc; do
    m=$W/$1${d//\//_}; mkdir -p "$m"
    [ $d != /etc ] || cp -dR /etc/passwd /etc/group /etc/alternatives /etc/ssl "$m/" 2>/dev/null || true
    # The last computer's service may still be ending; a folder mounted over it could not be deleted later.
    [ -z "${LAST:-}" ] || for i in $(seq 200); do umount $d 2>/dev/null && break; [ $i != 200 ] || fail "$d of $LAST stays in use"; sleep 1; done
    mount --bind "$m" $d
  done
  LAST=$1
  mount -t tmpfs none /run
  mkdir -p /etc/systemd/system /etc/sysctl.d
  cp "$W/caddy" /usr/local/bin/
}
M=/usr/local/bin/tether-manage-server
E=/etc/tether/manage.env
run() { local v=$1; shift; out="$(env "$@" bash "$W/bundle-$v/manage/install.sh" 2>&1)"; }
from() { # address path [curl's options]: what somebody there gets
  local a=$1 p=$2; shift 2
  curl -sk --noproxy '*' --max-time 5 --interface "$a" --resolve manage.test:443:10.9.0.1 -H "X-Forwarded-For: 1.2.3.4" -H "X-Real-IP: 1.2.3.4" -w ' %{http_code}' "$@" "https://manage.test$p"
}
cert() { # name for file
  openssl req -x509 -newkey rsa:2048 -nodes -days "${3:-90}" -subj "/CN=$1" -addext "subjectAltName=DNS:$1" -keyout "$W/$2.key" -out "$W/$2.crt" 2>/dev/null
}
