#!/usr/bin/env bash
# Caddy as /usr/local/bin/caddy, for server/install.sh and server/manage/install.sh (as root): the
# official static release binary, checked against the release's checksum file. Does nothing when this
# version is there already, so a server without internet access needs only the binary put there first.
#   get-caddy.sh [file]   a new one goes to this file instead, for a check before it replaces the one in use
# Optional env: CADDY_VERSION.
set -euo pipefail
CADDY_VERSION="${CADDY_VERSION:-2.11.9}"
case "$(uname -m)" in
  x86_64 | amd64) GOARCH=amd64 ;;
  aarch64 | arm64) GOARCH=arm64 ;;
  *) echo "unsupported CPU: $(uname -m)" >&2; exit 1 ;;
esac
if ! grep -q "^v$CADDY_VERSION " <<<"$(/usr/local/bin/caddy version 2>/dev/null)"; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  base="https://github.com/caddyserver/caddy/releases/download/v$CADDY_VERSION"
  tarball="caddy_${CADDY_VERSION}_linux_$GOARCH.tar.gz"
  curl -fsSL -o "$tmp/$tarball" "$base/$tarball"
  curl -fsSL -o "$tmp/sums" "$base/caddy_${CADDY_VERSION}_checksums.txt"
  (cd "$tmp" && grep " $tarball\$" sums | sha512sum -c -)
  tar -xzf "$tmp/$tarball" --no-same-owner -C "$tmp" caddy
  install -m 0755 "$tmp/caddy" "${1:-/usr/local/bin/caddy}"
fi
