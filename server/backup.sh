#!/usr/bin/env bash
# Backup and restore of a VM relay (docs/deployment.md, "Backup and restore"), as root:
#   backup.sh backup                                  a new archive in /var/backups/tether-relay
#   backup.sh restore <archive | -> [--replace-live]  puts the files back (-: archive on stdin);
#                                                     then run install.sh, which starts the relay
# An archive holds /etc/tether, /var/lib/tether and /var/lib/tether-api, of the releases only the
# indexes, which restore leaves in the archive. It contains the relay's private key and tokens: 0600 in a folder only root can open, and
# to be encrypted before it leaves the server.
set -euo pipefail
umask 077
OUT=/var/backups/tether-relay
KEEP=14
DIRS=(etc/tether var/lib/tether var/lib/tether-api)
SERVICES="tether-https tether-api tether-hbbs tether-hbbr"

die() { echo "backup: $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || die "run as root"
W=
clean() { [ -z "$W" ] || rm -rf "$W"; }
trap clean EXIT

# A consistent copy of a database hbbs is writing to. As the tether user: files SQLite creates beside
# the database must not belong to root. python3 and not the sqlite3 program, which many servers lack.
copy_db() { # database, folder
  command -v python3 >/dev/null || die "python3 is needed to copy the peer database"
  runuser -u tether -- timeout 120 python3 -I -c '
import sqlite3, sys
src, dst = sqlite3.connect(sys.argv[1], timeout=30), sqlite3.connect(sys.argv[2])
src.backup(dst)
ok = dst.execute("PRAGMA quick_check").fetchone()[0]
sys.exit(0 if ok == "ok" else "damaged: " + ok)' "$1" "$2/${1##*/}" || die "could not copy $1"
}

prune() { # number of archives to keep, the newest
  # shellcheck disable=SC2012
  { ls -1t "$OUT"/*.tar.gz 2>/dev/null || true; } | tail -n +$(($1 + 1)) | xargs -r rm -f --
}

backup() { # sets ARCHIVE
  local need keep host part db rc=0 c
  [ -s /var/lib/tether/id_ed25519 ] || die "no relay on this machine (/var/lib/tether/id_ed25519 is missing)"
  install -d -m 0700 "$OUT"
  exec 9>"$OUT/.lock"
  flock -n 9 || die "another backup is running"
  rm -f "$OUT"/*.part
  # The relay refuses releases below 2 GiB free: a backup must not bring it there.
  need=$({ du -skc --exclude=/var/lib/tether-api/download "${DIRS[@]/#//}" 2>/dev/null || true; } | tail -n 1 | cut -f 1)
  fits() { [ $(($(df -Pk "$OUT" | awk 'NR == 2 {print $4}') - need)) -gt $((2 << 20)) ]; }
  # Short of space: old archives go first, the newest two stay.
  for keep in $(seq $((KEEP - 1)) -1 2); do ! fits || break; prune "$keep"; done
  fits || die "not enough free space in $OUT (needs $((need >> 10)) MB and 2 GB left over)"

  W=$(mktemp -d /var/tmp/tether-backup.XXXXXX)
  c=$W/copies/var/lib
  install -d -m 0750 "$c/tether-api/download"
  (cd /var/lib/tether-api && find download -type f \( -name '*.json' -o -name index.html \) -print0 | xargs -0r cp -a --parents -t "$c/tether-api")
  chmod 0711 "$W" "$W/copies" "$W/copies/var" "$c"
  install -d -o tether -g tether -m 0700 "$c/tether"
  for db in /var/lib/tether/*.sqlite3; do [ ! -e "$db" ] || copy_db "$db" "$c/tether"; done

  host=$(awk -F '[=,]' '$1 == "RELAY_HOST" {print $2; exit}' /etc/tether/server.env 2>/dev/null | tr -cd 'A-Za-z0-9.-' || true)
  ARCHIVE=$OUT/${host:-relay}-$(date -u +%Y%m%d-%H%M%S).tar.gz
  part=$ARCHIVE.part
  # The live files change meanwhile (exit code 1): logs are only appended to, the rest is replaced
  # as a whole.
  tar -czf "$part" --anchored --exclude='var/lib/tether/*.sqlite3' --exclude='var/lib/tether/*.sqlite3-*' \
    --exclude='var/lib/tether-api/download' --exclude='var/lib/tether-api/tmp/*' --exclude='var/lib/tether-api/qcache/*' \
    --transform='flags=r;s,^copies/,,' --warning=no-file-changed --warning=no-file-removed \
    -C / "${DIRS[@]}" -C "$W" copies/var/lib/tether-api/download \
    $(cd "$W" && find copies/var/lib/tether -type f) || rc=$?
  [ $rc -le 1 ] || die "tar failed"
  # Read back whole: a full or failing disk shows here and not on the day of the restore.
  tar -tzf "$part" >/dev/null || die "the archive cannot be read back"
  sync "$part"
  mv "$part" "$ARCHIVE"
  rm -rf "$W"; W=
  echo "$ARCHIVE"
}

restore() {
  local from=$1 live= d names running=
  [ "$from" = - ] || [ -r "$from" ] || die "cannot read $from"
  for d in /var/lib/tether/id_ed25519 /etc/tether/server.env /var/lib/tether-api/policy.json; do [ ! -e "$d" ] || live=1; done
  for d in $SERVICES; do ! systemctl is-active -q "$d" 2>/dev/null || live=1; done
  [ -z "$live" ] || [ "${2:-}" = --replace-live ] ||
    die "this machine already has a relay. Nothing was changed. To replace its key, settings and data: --replace-live"

  install -d -m 0755 /var/lib
  W=$(mktemp -d /var/lib/tether-restore.XXXXXX)
  if [ "$from" = - ]; then cat >"$W/archive"; from=$W/archive; fi
  names=$(tar -tzf "$from") || die "the archive is damaged. Nothing was changed"
  ! grep -qvE '^(etc/tether|var/lib/tether|var/lib/tether-api)(/|$)' <<<"$names" || die "this is not a relay backup. Nothing was changed"
  mkdir "$W/files"
  tar -xzpf "$from" --no-same-owner -C "$W/files" || die "the archive cannot be unpacked. Nothing was changed"
  [ -s "$W/files/var/lib/tether/id_ed25519" ] && [ -s "$W/files/etc/tether/server.env" ] ||
    die "the archive has no server key or no server.env. Nothing was changed"

  if [ -n "$live" ]; then
    if [ -s /var/lib/tether/id_ed25519 ]; then
      echo "What this relay has now is saved first:"
      (W=; KEEP=0; trap clean EXIT; backup)   # its own temporary folder; deletes no older archive
    fi
    for d in $SERVICES; do ! systemctl is-active -q "$d" || running="$running $d"; done
    # shellcheck disable=SC2086
    systemctl stop $SERVICES 2>/dev/null || true
    for d in $SERVICES; do
      systemctl is-active -q "$d" || continue
      # shellcheck disable=SC2086
      systemctl start $running || die "$d does not stop, and not every service started again. No file was changed. Start them: systemctl start$running"
      die "$d does not stop. The services were started again, nothing was changed"
    done
  fi
  # The releases of this machine stay as they are. The indexes in the archive name programs it does
  # not hold: a relay that serves them sends devices to missing files, and Tether Manage takes the
  # relay for complete and offers no copy from the others.
  rm -rf "$W/files/var/lib/tether-api/download"
  for d in "${DIRS[@]}"; do
    mkdir -p "/$d"
    find "/$d" -mindepth 1 -maxdepth 1 ! -path /var/lib/tether-api/download -exec rm -rf {} +
    [ ! -d "$W/files/$d" ] || cp -a "$W/files/$d/." "/$d/"
  done
  sync
  echo "Restored. The relay is not running yet; from the folder of the install bundle run:"
  echo "  sudo ./install.sh $(sed -n 's/^RELAY_HOST=//p' /etc/tether/server.env)"
}

case "${1:-}" in
  backup)
    backup
    prune "$KEEP"
    ;;
  restore) [ $# -ge 2 ] || die "which archive?"; restore "${@:2}" ;;
  *) sed -n '2,8s/^# \{0,1\}//p' "$0"; exit 2 ;;
esac
