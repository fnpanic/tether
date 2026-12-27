#!/usr/bin/env bash
# Tether Manage as a service as a whole (docs/ci.md), as install.sh sets it up: the real program behind the real
# Caddy with TLS from an authority of its own, two real relays behind the same Caddy, and its pages in a browser
# (apps/manage/e2e/service-real.e2e.mjs). No root; nothing leaves this computer.
#   scripts/test-manage-service.sh <tools-dir> <tether-manage-server> <tether-api> <key-holder>
# tools-dir: scripts/fetch-monitoring-tools.sh <dir> files; tether-manage-server: scripts/build-manage-service.sh;
# key-holder: the unit tests of apps/manage/src-tauri as `cargo test --no-run --no-default-features --features
# service` builds them; one of them does a key holder's part with Tether Manage's own code (relay_tests.rs).
# Needs Node 20.19+, python3, playwright-core in apps/desktop and its chromium-headless-shell.
set -euo pipefail
[ $# = 4 ] || { sed -n '5p' "$0" >&2; exit 2; }
. "$(dirname "$0")/manage-service-machine.sh"
export KEY_HOLDER=$W/holder RELAYS=https://relay1.test,https://relay2.test ORIGIN=https://manage.test SERVICE=$M KEY_HOLDER_PROGRAM=$4
export CA=$W/ca.crt SITE_CERT=$W/site.crt RELAY_FOLDERS=$W/relay1,$W/relay2 HOLDER_TEST="relay_tests::key_holder"
hold() { ASK="$1" "$KEY_HOLDER_PROGRAM" --exact $HOLDER_TEST --ignored --nocapture 2>&1; }

machine whole
printf '127.0.0.1 localhost\n10.9.0.1 manage.test relay1.test relay2.test\n' >/etc/hosts
printf 'hosts: files\n' >/etc/nsswitch.conf
openssl req -x509 -newkey rsa:2048 -nodes -days 9 -subj "/CN=Test authority" -keyout "$W/ca.key" -out "$CA" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=manage.test" -keyout "$W/site.key" -out "$W/site.csr" 2>/dev/null
openssl x509 -req -in "$W/site.csr" -CA "$CA" -CAkey "$W/ca.key" -CAcreateserial -days 9 -out "$W/site.crt" \
  -extfile <(echo "subjectAltName=DNS:manage.test,DNS:relay1.test,DNS:relay2.test") 2>/dev/null
cat "$CA" >>/etc/ssl/certs/ca-certificates.crt

key=$(hold '{"do":"key"}' | sed -n 's/^"\(.*\)"$/\1/p')
[ -n "$key" ] || fail "the key holder: $(hold '{"do":"key"}')"
mkdir -p /etc/tether/sites.d
for i in 1 2; do
  mkdir "$W/relay$i"
  ADMIN_PUB_KEY=$key RELAY_HOST=relay$i.test "$3" --data "$W/relay$i" --listen 127.0.0.1:2111$i >"$W/log.relay$i" 2>&1 &
  echo $! >"$W/pid.relay$i"
  printf 'relay%s.test {\n\ttls %s %s\n\treverse_proxy /api/* 127.0.0.1:2111%s\n}\n' $i "$W/site.crt" "$W/site.key" $i >/etc/tether/sites.d/relay$i.caddy
done
run 1.0.0 PUBLIC_URL=$ORIGIN ADMIN_PUB_KEY="$key" MANAGE_ALLOW=10.9.0.0/16 MANAGE_TLS_CERT="$W/site.crt" MANAGE_TLS_KEY="$W/site.key" || fail "install: $out"
# A release build does not know the shortened times of its tests.
echo TEST_TIMES=1,1,1,1,1 >>$E
run 1.0.0 || fail "with TEST_TIMES: $out"
NODE_EXTRA_CA_CERTS=$CA node "$SRC/apps/manage/e2e/service-real.e2e.mjs" || fail "the pages"
! grep -i "^error\|^warning\|panicked" "$W/log.tether-manage" || fail "the service complains (above)"
echo "Tether Manage as a service: all passed"
