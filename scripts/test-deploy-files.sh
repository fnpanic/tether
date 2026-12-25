#!/usr/bin/env bash
# The files under deploy/ without a cluster or a running relay: the Helm chart renders with each set
# of values we document, and Prometheus accepts the alert rules and their tests.
#   scripts/test-deploy-files.sh [tools-dir]
# Needs helm in the PATH and promtool there or under tools-dir (scripts/fetch-monitoring-tools.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
PROMTOOL="$(command -v promtool || find "${1:-$HOME/mon-tools}" -name promtool -type f | head -n1)"
[ -n "$PROMTOOL" ] || { echo "error: no promtool" >&2; exit 1; }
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
# From a values file, where YAML turns a bare off into false.
api_env() { printf 'api: {enabled: true, env: {TETHER_SIG_V1: %s}}\n' "$1" | helm template tether "$C" --set $key -f - 2>&1; }
grep -qF 'name: TETHER_SIG_V1, value: "off"' <<<"$(api_env '"off"')" || { echo "FAIL: a quoted off in api.env" >&2; exit 1; }
out="$(api_env off)" && { echo "FAIL: an unquoted off in api.env is accepted" >&2; exit 1; }
grep -qF 'api.env.TETHER_SIG_V1 must be a quoted string' <<<"$out" || { echo "FAIL: $out" >&2; exit 1; }

"$PROMTOOL" check rules deploy/monitoring/prometheus/rules/tether.yml
"$PROMTOOL" test rules deploy/monitoring/prometheus/rules/rules.test.yml
echo "chart and alert rules: all passed"
