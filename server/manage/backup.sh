#!/usr/bin/env bash
# Backup and restore of Tether Manage as a service (docs/manage-service.md, "Backup"), as root:
#   backup.sh backup                                  a new archive in /var/backups/tether-manage
#   backup.sh restore <archive | -> [--replace-live]  puts the files back (-: archive on stdin);
#                                                     then run install.sh, which starts the service
# An archive holds /var/lib/tether-manage (accounts with their sealed keys, drafts, the service's log and
# its key) and /etc/tether/manage.env. No admin or updater key is in it. 0600 in a folder only root can
# open; encrypt it before it leaves the server.
set -euo pipefail
umask 077
OUT=/var/backups/tether-manage
KEEP=14
DATA=/var/lib/tether-manage
ENV=/etc/tether/manage.env

die() { echo "backup: $*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || die "run as root"
W=
PART=   # on a full disk the service refuses sign-ins: a failed archive must not stay
trap 'rm -rf ${W:+"$W"} ${PART:+"$PART"}' EXIT

prune() { # number of archives to keep, the newest
  # shellcheck disable=SC2012
  { ls -1t "$OUT"/*.tar.gz 2>/dev/null || true; } | tail -n +$(($1 + 1)) | xargs -r rm -f --
}

backup() {
  local archive need spare keep rc=0
  install -d -m 0700 "$OUT"
  exec 9>"$OUT/.lock"
  flock -n 9 || die "another backup is running"
  rm -f "$OUT"/*.part
  # Left free: room for the service's log, and beside a relay the 2 GiB below which it refuses releases.
  need=$(du -sk "$DATA" | cut -f 1)
  spare=$((512 << 10)); [ ! -e /etc/tether/server.env ] || spare=$((2 << 20))
  fits() { [ $(($(df -Pk "$OUT" | awk 'NR == 2 {print $4}') - need)) -gt $spare ]; }
  # Short of space: old archives go first, the newest two stay.
  for keep in $(seq $((KEEP - 1)) -1 2); do ! fits || break; prune "$keep"; done
  fits || die "not enough free space in $OUT (needs $((need >> 10)) MB and $((spare >> 10)) MB left over)"
  # Archives made within one second (before an update, by hand) must not replace each other.
  archive=$OUT/manage-$(date -u +%Y%m%d-%H%M%S-%N).tar.gz
  # The service goes on meanwhile (tar's exit code 1): its log is only appended to, the rest is replaced
  # as whole files.
  PART=$archive.part
  tar -czf "$PART" --warning=no-file-changed --warning=no-file-removed -C / "${ENV#/}" "${DATA#/}" || rc=$?
  [ $rc -le 1 ] || die "tar failed"
  # Read back whole: a full or failing disk shows here and not on the day of the restore.
  tar -tzf "$PART" >/dev/null || die "the archive cannot be read back"
  sync "$PART"
  mv "$PART" "$archive"
  echo "$archive"
}

restore() {
  local from=$1 names live=
  [ "$from" = - ] || [ -r "$from" ] || die "cannot read $from"
  if [ -e "$ENV" ] || [ -n "$(ls -A "$DATA" 2>/dev/null)" ]; then live=1; fi
  [ -z "$live" ] || [ "${2:-}" = --replace-live ] ||
    die "this machine already has Tether Manage. Nothing was changed. To replace its accounts, settings and log: --replace-live"

  install -d -m 0755 /var/lib /etc/tether
  W=$(mktemp -d /var/lib/tether-manage-restore.XXXXXX)
  if [ "$from" = - ]; then cat >"$W/archive"; from=$W/archive; fi
  names=$(tar -tzf "$from") || die "the archive is damaged. Nothing was changed"
  ! grep -qvE '^(etc/tether/manage\.env$|var/lib/tether-manage(/|$))' <<<"$names" || die "this is not a backup of Tether Manage. Nothing was changed"
  mkdir "$W/files"
  tar -xzpf "$from" --no-same-owner -C "$W/files" || die "the archive cannot be unpacked. Nothing was changed"
  [ -s "$W/files$ENV" ] && [ -d "$W/files$DATA" ] || die "the archive has no settings or no data. Nothing was changed"

  if [ -n "$live" ]; then
    # Half an installation: what is there is saved all the same.
    mkdir -p "$DATA"; [ -e "$ENV" ] || install -m 0600 /dev/null "$ENV"
    echo "What this machine has now is saved first (if that fails, nothing is replaced):"
    (KEEP=0; trap 'rm -f ${PART:+"$PART"}' EXIT; backup)   # deletes no older archive
    systemctl stop tether-manage 2>/dev/null || true
    ! systemctl is-active -q tether-manage || die "tether-manage does not stop. Nothing was changed"
  fi
  # In one step each, from the same disk: never half of the old data beside half of the new.
  [ ! -e "$DATA" ] || mv "$DATA" "$W/replaced"
  mv "$W/files$DATA" "$DATA"
  install -m 0600 "$W/files$ENV" "$ENV"
  sync
  echo "Restored. The service is not running yet; from the folder of the download run:"
  echo "  sudo ./manage/install.sh"
  echo "Its log is older than the last record the relays hold of it. That is expected after a restore: write down when and why."
}

case "${1:-}" in
  backup)
    [ -d "$DATA" ] && [ -e "$ENV" ] || die "no Tether Manage service on this machine ($DATA or $ENV is missing)"
    backup
    prune "$KEEP"
    ;;
  restore) [ $# -ge 2 ] || die "which archive?"; restore "${@:2}" ;;
  *) sed -n '2,9s/^# \{0,1\}//p' "$0"; exit 2 ;;
esac
