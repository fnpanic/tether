#!/usr/bin/env bash
# TLS on port 80 (server/install.sh TLS_PORT_80=on) with the real front end and our config, in a
# network of its own (Linux/WSL, no root):
#   scripts/test-port80.sh <caddy> [nginx]
# Without the option port 80 only redirects; with it TLS works there and plain HTTP still redirects.
set -euo pipefail
if [ "${3:-}" != inside ]; then exec unshare -rmn bash "$0" "${1:?usage: test-port80.sh <caddy> [nginx]}" "${2:-}" inside; fi
SRC="$(cd "$(dirname "$0")/../server" && pwd)"
W=$(mktemp -d); pid=
trap '[ -z "$pid" ] || kill $pid 2>/dev/null; wait 2>/dev/null || true; rm -rf "$W"' EXIT
ip link set lo up
fail() { echo "FAIL: $1"; cat "$W/log"; exit 1; }
R=(--noproxy '*' --max-time 5 --resolve relay.test:80:127.0.0.1 --resolve relay.test:443:127.0.0.1)
check() { # front option
  for _ in $(seq 100); do curl -sk "${R[@]}" https://relay.test/ >/dev/null && break; sleep 0.1; done
  [ "$(curl -sk "${R[@]}" https://relay.test/)" = "Tether relay" ] || fail "$1: no answer on 443"
  got="$(curl -s -o /dev/null -w '%{http_code} %{redirect_url}' "${R[@]}" http://relay.test/x)"
  case $got in 30[18]" https://relay.test/x") ;; *) fail "$1, option $2: plain HTTP on 80 answered $got" ;; esac
  got="$(curl -sk "${R[@]}" https://relay.test:80/ || true)"
  [ "$got" = "$([ "$2" = off ] || echo "Tether relay")" ] || fail "$1, option $2: TLS on 80 answered '$got'"
  echo "ok: $1, TLS on port 80 $2"
  kill $pid; wait $pid 2>/dev/null || true; pid=
}

mkdir "$W/caddy.d"
export RELAY_HOST=relay.test XDG_DATA_HOME="$W" XDG_CONFIG_HOME="$W"
perl -0pe "s/\ttls \{.*?\n\t\}\n/\ttls internal\n/s; s/\tadmin off\n/\tadmin off\n\tskip_install_trust\n/; s|/etc/tether/|$W/|g" "$SRC/caddy/Caddyfile" > "$W/Caddyfile"
for option in off on; do
  [ $option = off ] || cp "$SRC"/caddy/port80.* "$W/caddy.d/"
  "$1" run --config "$W/Caddyfile" --adapter caddyfile >"$W/log" 2>&1 & pid=$!
  check caddy $option
done

[ -n "$2" ] || exit 0
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=relay.test -keyout "$W/key" -out "$W/crt" 2>/dev/null
mkdir "$W/nginx" "$W/nginx.d"; echo "types {}" > "$W/mime"
for option in off on; do
  # As install.sh renders it, then a certificate instead of ACME and folders of our own.
  sed -e "s|@RELAY_HOST@|relay.test|g" -e "s|@RESOLVER@|127.0.0.1|g" "$SRC/nginx/nginx.conf" > "$W/nginx.conf"
  [ $option = off ] || eval "$(grep -m1 'TLS_PORT_80" != on' "$SRC/install.sh" | sed "s|.*sed|sed|; s|/etc/tether/nginx.conf.new|$W/nginx.conf|")"
  sed -i -e '/^load_module/d; s/^user .*/user root;/; /resolver /d; /acme_shared_zone/d; /acme_issuer/,/}/d; /acme_certificate letsencrypt/d; /ssl_certificate_cache/d' \
    -e "s|\$acme_certificate_key|$W/key|; s|\$acme_certificate|$W/crt|; s|/run/tether-https|$W|; s|/var/lib/tether-https|$W|; s|/var/lib/tether-api|$W|; s|/etc/tether|$W|" \
    -e "s|/etc/nginx/mime.types|$W/mime|; s|^http {|http { client_header_timeout 5s;|" "$W/nginx.conf"
  "$2" -e "$W/log" -c "$W/nginx.conf" -g "daemon off;" >"$W/log" 2>&1 & pid=$!
  check nginx $option
done
