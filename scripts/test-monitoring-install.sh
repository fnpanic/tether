#!/usr/bin/env bash
# deploy/monitoring/install.sh without root and without installing anything (Linux/WSL): the real
# script with promtool, amtool, Alertmanager and Caddy from the tools folder, empty folders over
# /etc and so on, and stand-ins for systemd, the package managers and the exporters.
#   scripts/test-monitoring-install.sh [tools-dir]     (scripts/fetch-monitoring-tools.sh <dir> files)
# One relay, two relays, Debian and RPM, settings kept on re-runs; then a real Alertmanager sends an
# alert and the sign of life to a local listener.
set -euo pipefail
if [ "${2:-}" != inside ]; then exec unshare -rmn bash "$0" "${1:-$HOME/mon-tools}" inside; fi
SRC="$(cd "$(dirname "$0")/.." && pwd)"
W=$(mktemp -d); pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$W"' EXIT
ip link set lo up
fail() { echo "FAIL: $1"; exit 1; }
mkdir -p "$W/bin" "$W/fake"
for t in promtool amtool alertmanager caddy; do
  f="$(find "$1" -name $t -type f | head -n1)"; [ -n "$f" ] || fail "no $t under $1"; cp "$f" "$W/bin/"
done
version() { printf '#!/bin/sh\necho "%s, version %s (x)"\n' "$1" "$2" > "$W/bin/$1"; chmod +x "$W/bin/$1"; }
version prometheus "$(sed -n 's/.*fetch prometheus \([0-9.]*\) .*/\1/p' "$SRC/deploy/monitoring/install.sh")"
version node_exporter "$(sed -n 's/.*fetch node_exporter \([0-9.]*\) .*/\1/p' "$SRC/deploy/monitoring/install.sh")"
version blackbox_exporter "$(sed -n 's/.*fetch blackbox_exporter \([0-9.]*\) .*/\1/p' "$SRC/deploy/monitoring/install.sh")"
fake() { printf '#!/bin/bash\n%s\n' "$2" > "$W/fake/$1"; chmod +x "$W/fake/$1"; }
export W PATH="$W/fake:$PATH"
fake install 'args=(); while [ $# -gt 0 ]; do case $1 in -o | -g) shift 2;; *) args+=("$1"); shift;; esac; done; exec /usr/bin/install "${args[@]}"'
for c in systemctl useradd chown chgrp restorecon; do fake $c :; done
for c in apt-get curl; do fake $c "echo \"$c \$*\" >> $W/calls"; done
for c in rpm dpkg; do fake $c 'exit 1'; done

machine() {
  local d m
  umount /etc /var/lib 2>/dev/null || true; rm -rf "$W"/m; : > "$W/calls"
  for d in /var/lib /etc; do
    m=$W/m$d; mkdir -p "$m"
    [ $d != /etc ] || cp -dR /etc/passwd /etc/group /etc/alternatives "$m/"
    mount --bind "$m" $d
  done
  mkdir -p /etc/tether/caddy.d /etc/systemd/system /etc/apt/sources.list.d /etc/yum.repos.d
  echo RELAY_HOST=relay1.test > /etc/tether/server.env
  cp "$SRC/server/caddy/Caddyfile" /etc/tether/
}
mount --bind "$W/bin" /usr/local/bin
E=/etc/tether-monitoring
run() { out="$(env "$@" bash "$SRC/deploy/monitoring/install.sh" monitor 2>&1)"; }
has() { grep -qF -- "$1" "$2"; }

machine
run || fail "one relay: $out"
has 'https://relay1.test/readyz/relay' $E/prometheus.yml && has 'probe_from, replacement: "relay1"' $E/prometheus.yml || fail "one relay: does not probe itself"
! grep -q '@\|_remote$\|/_metrics' <(grep -v '^ *#' $E/prometheus.yml) || fail "one relay: parts for a second one: $(grep '@\|_metrics' $E/prometheus.yml)"
has 'Host: relay1.test' $E/blackbox.yml || fail "one relay: WebSocket probes ask for another host"
! has 'install.sh target' <(echo "$out") || fail "one relay: tells to set up another node"
has 'alerts reach nobody' <(echo "$out") && has 'node itself is down' <(echo "$out") || fail "no warning without a channel: $out"
has 'apt-get install -y grafana' "$W/calls" && has apt.grafana.com /etc/apt/sources.list.d/grafana.list || fail "no Grafana on Debian"
[ ! -e $E/rules/devices.yml ] && has '125000000)) > 0.40' $E/rules/tether.yml || fail "defaults changed"

run LOCAL_NAME=berlin && run || fail "own name: $out"
[ "$(grep -o 'node: "[^"]*"' $E/prometheus.yml | sort -u)" = 'node: "berlin"' ] || fail "one relay under two names: $(grep -o 'node: "[^"]*"' $E/prometheus.yml | sort | uniq -c)"

run PORT_MBIT=200 DEVICE_ALERTS=1 TELEGRAM_CHAT_ID=42 TELEGRAM_BOT_TOKEN=tok || fail "options: $out"
echo "# mine" >> $E/alertmanager.yml; cp "$SRC/deploy/monitoring/prometheus/more-relays.example.yml" $E/scrape.d/third.yml
run || fail "re-run: $out"
has '25000000)) > 0.40' $E/rules/tether.yml && [ -e $E/rules/devices.yml ] && has '# mine' $E/alertmanager.yml && [ -e $E/scrape.d/third.yml ] || fail "a re-run lost settings"
run WATCHDOG_URL=http://127.0.0.1:8099/alive ALERT_WEBHOOK_URL=http://127.0.0.1:8099/alert || fail "channels: $out"
has 'chat_id: 42' $E/alertmanager.yml && [ "$(cat $E/telegram.token)" = tok ] || fail "a second channel dropped the first"
has '# mine' $E/alertmanager.yml.bak || fail "changes by hand not saved"
[ "$(stat -c %a $E/watchdog.url)" = 640 ] || fail "the watchdog address is readable by others"
! has WARNING <(echo "$out") || fail "warns although everything is set: $out"
run DEVICE_ALERTS=0 && [ ! -e $E/rules/devices.yml ] || fail "device alerts stay on"
run WATCHDOG_URL=ftp://x && fail "took a bad address"

fake dnf "echo \"dnf \$*\" >> $W/calls"
machine
run REMOTE_HOST=relay2.test || fail "two relays: $out"
[ "$(grep -c '_remote$' $E/prometheus.yml)" = 6 ] && has 'https://relay1.test/readyz/relay' $E/prometheus.yml && has 'https://relay2.test/readyz/relay' $E/prometheus.yml || fail "two relays: jobs missing"
has 'PEER_HOST=relay1.test' <(echo "$out") || fail "two relays: no command for the other node"
has 'dnf -y install grafana' "$W/calls" || fail "no Grafana on an RPM system"
cp $E/prometheus.yml "$W/two.yml"
run && fail "a re-run without REMOTE_HOST dropped the other relay"
cmp -s $E/prometheus.yml "$W/two.yml" || fail "the refused run changed something"
run REMOTE_HOST=relay2.test && cmp -s $E/prometheus.yml "$W/two.yml" || fail "a plain re-run changed the targets"
run REMOTE_HOST=relay2.test LOCAL_NAME=berlin REMOTE_NAME=paris REMOTE_ADDR=10.0.0.2:8443 REMOTE_PROXY=nginx || fail "own names: $out"
has 'node: "paris"' $E/prometheus.yml && has '10.0.0.2:8443' $E/prometheus.yml && has 'job_name: nginx_remote' $E/prometheus.yml || fail "own names not used"
cp $E/prometheus.yml "$W/two.yml"
run REMOTE_HOST=relay2.test && cmp -s $E/prometheus.yml "$W/two.yml" || fail "a re-run lost names or REMOTE_PROXY: $(diff $E/prometheus.yml "$W/two.yml")"
run REMOTE_HOST=relay3.test && has 'node: "relay3"' $E/prometheus.yml && ! has '10.0.0.2' $E/prometheus.yml && has 'node: "berlin"' $E/prometheus.yml || fail "another relay got the settings of the one before"
rm "$W/fake/dnf"
echo "ok: installer"

# A real delivery, with the times shortened.
python3 -u - "$W/got" <<'PY' &
import http.server, json, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(s):
        body = json.loads(s.rfile.read(int(s.headers["Content-Length"])))
        print(s.path, *[a["labels"]["alertname"] for a in body["alerts"]], file=open(sys.argv[1], "a"))
        s.send_response(200); s.end_headers()
    def log_message(s, *a): pass
http.server.HTTPServer(("127.0.0.1", 8099), H).serve_forever()
PY
pids+=($!)
machine
run WATCHDOG_URL=http://127.0.0.1:8099/alive ALERT_WEBHOOK_URL=http://127.0.0.1:8099/alert || fail "channels: $out"
sed -i 's/group_wait: 30s/group_wait: 1s/; s/group_interval: 1m/group_interval: 1s/; s/repeat_interval: 4m/repeat_interval: 2s/' $E/alertmanager.yml
: > "$W/got"
"$W/bin/alertmanager" --config.file=$E/alertmanager.yml --storage.path="$W/am" --web.listen-address=127.0.0.1:9093 --cluster.listen-address= >"$W/am.log" 2>&1 &
pids+=($!)
A=(--alertmanager.url=http://127.0.0.1:9093)
for _ in $(seq 50); do "$W/bin/amtool" "${A[@]}" alert >/dev/null 2>&1 && break; sleep 0.2; done
"$W/bin/amtool" "${A[@]}" alert add Watchdog severity=none
"$W/bin/amtool" "${A[@]}" alert add NodeDown severity=critical node=relay2
"$W/bin/amtool" "${A[@]}" alert add ProbeNotRunning severity=warning node=relay2
sleep 9
[ "$(grep -c '^/alive Watchdog$' "$W/got")" -ge 2 ] || fail "no repeated sign of life: $(cat "$W/got" "$W/am.log")"
[ "$(grep '^/alert' "$W/got")" = "/alert NodeDown" ] || fail "alerts: $(cat "$W/got" "$W/am.log")"
echo "monitoring installer: all passed"
