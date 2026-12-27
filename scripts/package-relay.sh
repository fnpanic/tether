#!/usr/bin/env bash
# The relay as a download: the static binaries of scripts/build-relay.sh with the installer, its files
# and the licence notices. Linux x86_64 (or WSL); needs cargo and Node 18+.
#   scripts/package-relay.sh <build-dir> <out.tar.gz>
set -euo pipefail
node -e 'process.exit(parseInt(process.versions.node) < 18 ? 1 : 0)' || { echo "needs Node 18 or newer (found: $(node -v 2>/dev/null || echo none)): https://nodejs.org" >&2; exit 1; }
SRC="$(cd "$(dirname "$0")/.." && pwd)"
BUILD="$(cd "$1" && pwd)"
W="$(mktemp -d)"; trap 'rm -rf "$W"' EXIT
d="$W/tether-server"
mkdir -p "$d/bin"
cp "$BUILD"/bin/{hbbs,hbbr,tether-api} "$d/bin/"
cp -r "$SRC"/server/{install.sh,rotate-key.sh,backup.sh,systemd,caddy,nginx,sysctl} "$SRC/LICENSE" "$d/"
# The manifests that were built: the build folder has the patched crates in place.
node "$SRC/scripts/third-party.mjs" "$d/THIRD-PARTY-LICENSES.txt" "$BUILD/rustdesk-server/Cargo.toml" "$BUILD/server/api/Cargo.toml" --target x86_64-unknown-linux-musl
tar --owner=0 --group=0 -C "$W" -czf "$2" tether-server
