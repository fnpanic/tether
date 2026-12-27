#!/usr/bin/env bash
# Tether Manage as a service (docs/manage-service.md): the static musl binary tether-manage-server with its page
# built in, and with a second argument the download with the installer and the licence notices. Linux x86_64 or WSL;
# needs cargo with the target x86_64-unknown-linux-musl, musl-gcc, rsync and Node 20.19+ (Vite).
#   scripts/build-manage-service.sh [build-dir] [out.tar.gz]     (default ~/manage-build)
# Copies the sources into build-dir and builds there; the binary ends up in build-dir/bin.
set -euo pipefail
node -e 'process.exit(parseInt(process.versions.node) < 20 ? 1 : 0)' || { echo "needs Node 20.19 or newer (found: $(node -v 2>/dev/null || echo none)): https://nodejs.org" >&2; exit 1; }
SRC="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$HOME/manage-build}"
# shellcheck disable=SC1091
[ ! -f "$HOME/.cargo/env" ] || source "$HOME/.cargo/env"
export CC_x86_64_unknown_linux_musl=musl-gcc
T=x86_64-unknown-linux-musl
# The copy is outside git, which build.rs asks for the commit of the source link.
TETHER_SOURCE_COMMIT="${TETHER_SOURCE_COMMIT:-$(git -C "$SRC" rev-parse HEAD 2>/dev/null || true)}"
export TETHER_SOURCE_COMMIT
# The service has no built-in relay or key; what a build PC has set for the apps stays out.
unset TETHER_SERVER TETHER_PUB_KEY TETHER_ADMIN_PUB_KEY TETHER_UPDATER_PUB_KEY
mkdir -p "$OUT/bin" "$OUT/tools"
OUT="$(cd "$OUT" && pwd)"
# Manage includes sources of its neighbours with #[path], so the folders keep their places.
for d in apps crates server scripts docs/examples tools/oidc-mock; do
  mkdir -p "$OUT/src/$d"
  rsync -a --delete --exclude target --exclude node_modules --exclude /desktop/src-tauri/gen "$SRC/$d/" "$OUT/src/$d/"
done
A=$OUT/src/apps/manage
(cd "$A" && npm ci && npm run build:service)
(cd "$A/src-tauri" && cargo build --locked --release --target $T --no-default-features --features service)
install -m 0755 "$A/src-tauri/target/$T/release/tether-manage" "$OUT/bin/tether-manage-server"
v="$(node -p 'require(process.argv[1]).version' "$A/package.json")"
grep -qF "$v" <<<"$("$OUT/bin/tether-manage-server" --version)" || { echo "tether-manage-server does not have the version of package.json ($v)" >&2; exit 1; }
! grep -q INTERP <<<"$(readelf -lW "$OUT/bin/tether-manage-server")" || { echo "tether-manage-server is not static" >&2; exit 1; }
ls -l "$OUT/bin"
[ -n "${2:-}" ] || exit 0

W="$(mktemp -d)"; trap 'rm -rf "$W"' EXIT
d="$W/tether-manage-server"
mkdir -p "$d/caddy"
cp -R "$SRC/server/manage" "$SRC/LICENSE" "$d/"
cp "$SRC/server/caddy/get-caddy.sh" "$d/caddy/"
cp -R "$OUT/bin" "$d/manage/"
chmod 0755 "$d"/manage/*.sh   # a checkout on Windows has no such bit
node "$SRC/scripts/third-party.mjs" "$d/THIRD-PARTY-LICENSES.txt" "$A/src-tauri/Cargo.toml" --npm "$A" --features service --target $T
tar --owner=0 --group=0 -C "$W" -czf "$2" tether-manage-server
