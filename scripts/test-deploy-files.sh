#!/usr/bin/env bash
# The files under deploy/ without a cluster or a running relay: the Helm chart renders with each set
# of values we document, its proxy answers the health route, and Prometheus accepts the alert rules
# and their tests.
#   scripts/test-deploy-files.sh [tools-dir]
# Needs helm in the PATH, and promtool and caddy there or under tools-dir (scripts/fetch-monitoring-tools.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
tool() { command -v "$1" || find "${T:-$HOME/mon-tools}" -name "$1" -type f | head -n1; }
T=${1:-}; PROMTOOL="$(tool promtool)" CADDY="$(tool caddy)"
[ -n "$PROMTOOL" ] && [ -n "$CADDY" ] || { echo "error: no promtool or no caddy" >&2; exit 1; }
C=deploy/helm/tether-relay

# chart <kinds that must be in it, comma-separated> <helm arguments>
chart() {
  local kinds=$1 out k; shift
  helm lint --strict "$C" "$@"
  out="$(helm template tether "$C" "$@")"
  for k in ${kinds//,/ }; do
    grep -qx "kind: $k" <<<"$out" || { echo "FAIL: no $k with $*" >&2; exit 1; }
  done
}
key=key.existingSecret=tether-key
chart StatefulSet,Service,Deployment --set $key
chart StatefulSet,Service --set $key,proxy.enabled=false # examples/ingress-nginx.yaml
chart PersistentVolumeClaim,ServiceMonitor --set $key,api.enabled=true,api.adminPubKey=x,proxy.tls.secretName=tls,metrics.enabled=true,metrics.serviceMonitor.enabled=true
chart PersistentVolumeClaim -f $C/examples/scale-10k.yaml --set $key,api.adminPubKey=x
chart StatefulSet -f deploy/kind/values-kind.yaml
grep -qF 'name: HBBS_PEER_URL, value: "http://h:21122"' <<<"$(helm template tether "$C" --set $key,api.enabled=true,api.env.HBBS_PEER_URL=http://h:21122)" ||
  { echo "FAIL: api.env does not reach tether-api" >&2; exit 1; }
peers() { helm template tether "$C" --set $key,api.enabled=true "$@" | grep -A1 'name: HBBS_PEER_URL' | grep -o 'http://[^"]*'; }
[ "$(peers --set hbbs.replicas=2)" = "http://tether-tether-relay-hbbs-0:21122,http://tether-tether-relay-hbbs-1:21122" ] ||
  { echo "FAIL: tether-api is not pointed at the hbbs pods: $(peers)" >&2; exit 1; }
[ "$(peers --set api.env.HBBS_PEER_URL=http://h:21122)" = http://h:21122 ] || { echo "FAIL: HBBS_PEER_URL twice" >&2; exit 1; }
# From a values file, where YAML turns a bare off into false.
api_env() { printf 'api: {enabled: true, env: {TETHER_SIG_V1: %s}}\n' "$1" | helm template tether "$C" --set $key -f - 2>&1; }
grep -qF 'name: TETHER_SIG_V1, value: "off"' <<<"$(api_env '"off"')" || { echo "FAIL: a quoted off in api.env" >&2; exit 1; }
out="$(api_env off)" && { echo "FAIL: an unquoted off in api.env is accepted" >&2; exit 1; }
grep -qF 'api.env.TETHER_SIG_V1 must be a quoted string' <<<"$out" || { echo "FAIL: $out" >&2; exit 1; }

# The proxy's health route, with the rendered config: hbbr pod 1 is a stand-in, pod 2 is down.
W=$(mktemp -d); pids=(); trap 'kill "${pids[@]}" 2>/dev/null || true; rm -rf "$W"' EXIT
helm template tether "$C" --set $key --show-only templates/proxy.yaml | awk '/^  Caddyfile: /{p=1; next} /^---/{p=0} p{sub(/^    /, ""); print}' |
  sed 's/^:8080 {/:28480 {/; s/tether-tether-relay-hbbr-{re.readyz.1}:21121/127.0.0.1:2848{re.readyz.1}/' > "$W/Caddyfile"
mkdir "$W/hbbr"; echo "ready sessions=3" > "$W/hbbr/readyz"
python3 -m http.server -b 127.0.0.1 -d "$W/hbbr" 28481 >/dev/null 2>&1 & pids+=($!)
XDG_DATA_HOME="$W" XDG_CONFIG_HOME="$W" "$CADDY" run --config "$W/Caddyfile" --adapter caddyfile >"$W/log" 2>&1 & pids+=($!)
for _ in $(seq 50); do curl -fs --noproxy '*' 127.0.0.1:28480/proxy-healthz >/dev/null && curl -fs --noproxy '*' 127.0.0.1:28481 >/dev/null && break; sleep 0.1; done
for want in "200 /readyz/relay/1" "502 /readyz/relay/2" "404 /readyz/relay" "404 /readyz/x" "200 /"; do
  code="$(curl -s -o "$W/body" -w '%{http_code}' --noproxy '*' "127.0.0.1:28480${want#* }")"
  [ "$code" = "${want%% *}" ] || { echo "FAIL: the chart's proxy answers ${want#* } with $code" >&2; cat "$W/log" >&2; exit 1; }
  case $want in */1) grep -q "sessions=3" "$W/body" || { echo "FAIL: not hbbr's answer" >&2; exit 1; } ;; esac
done
# The api pod's own proxy: a valid config, with the release indexes from tether-api.
helm template tether "$C" --set $key,api.enabled=true --show-only templates/api.yaml | awk '/^  Caddyfile: /{p=1; next} /^---/{p=0} p{sub(/^    /, ""); print}' > "$W/api"
grep -q '@index path_regexp' "$W/api" && "$CADDY" validate --config "$W/api" --adapter caddyfile >"$W/log" 2>&1 || { echo "FAIL: the api pod's Caddyfile" >&2; cat "$W/log" >&2; exit 1; }

"$PROMTOOL" check rules deploy/monitoring/prometheus/rules/tether.yml
"$PROMTOOL" test rules deploy/monitoring/prometheus/rules/rules.test.yml
"$PROMTOOL" check rules deploy/monitoring/prometheus/rules-optional/devices.yml
"$PROMTOOL" test rules deploy/monitoring/prometheus/rules-optional/devices.test.yml
echo "chart and alert rules: all passed"
