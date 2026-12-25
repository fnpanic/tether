#!/usr/bin/env bash
# Roll the relay bundle dist/linux-relay out to ONE running relay (docs/deployment.md, "Updating a
# relay"): hbbs, tether-api, their units, the Caddyfile, the ddns unit, and Caddy when the bundle has
# bin/caddy. Backup relay first; the next relay only after this one has been checked.
#   bash scripts/deploy-relay-update.sh <user@host> <ssh key file>
#   HBBR=1 bash scripts/deploy-relay-update.sh ...   # hbbr too: its restart ends the relayed
#                                                    # sessions on that node (they reconnect)
# Stops when the bundle holds another hbbr than the relay and HBBR=1 is not set. Every run keeps the
# files it replaces in /var/backups/tether/<time>, with the restore.sh that puts them back, and first
# saves the relay's key, settings and data (server/backup.sh); without that backup it stops.
set -euo pipefail
[ $# = 2 ] || { sed -n '2,12s/^# \{0,1\}//p' "$0"; exit 2; }
r=$1 key=$2
cd "$(dirname "$0")/../dist"
B=linux-relay
caddy=; [ ! -e $B/bin/caddy ] || caddy=bin/caddy
for f in bin/hbbs bin/hbbr bin/tether-api $caddy; do   # the bundle is the one that was tested
  grep -q " \*\./$B/$f\$" SHA256SUMS || { echo "$B/$f is not in dist/SHA256SUMS"; exit 1; }
done
grep " \*\./$B/" SHA256SUMS | sha256sum -c --quiet -

echo "== $r"
ssh -i "$key" "$r" 'rm -rf ~/tether-update && install -d -m 0700 ~/tether-update'
scp -q -i "$key" $B/bin/hbbs $B/bin/hbbr $B/bin/tether-api ${caddy:+$B/$caddy} $B/systemd/tether-hbbs.service \
  $B/systemd/tether-hbbr.service $B/systemd/tether-api.service $B/systemd/tether-ddns.service \
  $B/caddy/Caddyfile $B/systemd/tether-backup.service $B/systemd/tether-backup.timer $B/backup.sh "$r:tether-update/"
ssh -i "$key" "$r" HBBR="${HBBR:-0}" 'bash -s' <<'EOF'
set -euo pipefail
cd ~/tether-update
RELAY_HOST=$(sudo sed -n 's/^RELAY_HOST=//p' /etc/tether/server.env)   # not sourced: RELAY_SERVERS holds |
# The new hbbs/hbbr exit when they cannot read the key; tether-api needs its own host name.
sudo -u tether test -r /var/lib/tether/id_ed25519 || { echo "tether cannot read /var/lib/tether/id_ed25519: fix owner/mode first"; exit 1; }
[ -n "${RELAY_HOST:-}" ] || { echo "RELAY_HOST missing in /etc/tether/server.env"; exit 1; }
# nginx relays use the same unit name; their front end is configured by install.sh only.
if sudo grep -q '^PROXY="\?nginx' /etc/tether/server.env; then echo "nginx relay: update it by hand"; exit 1; fi
systemctl is-active -q tether-https || { echo "tether-https (Caddy) is not active"; exit 1; }
C=/usr/local/bin/caddy; [ ! -e caddy ] || { chmod +x caddy; C=./caddy; }
sudo RELAY_HOST="$RELAY_HOST" $C validate --config Caddyfile --adapter caddyfile >/dev/null
if [ "$HBBR" != 1 ] && ! cmp -s hbbr /usr/local/bin/hbbr; then
  echo "hbbr differs from the running one: run again with HBBR=1 (ends relayed sessions on this relay)"; exit 1
fi

echo "Backup of the key, settings and data (docs/deployment.md, \"Backup and restore\"):"
sudo bash backup.sh backup || { echo "no backup: nothing was changed"; exit 1; }

BAK=/var/backups/tether/$(date +%Y%m%d-%H%M%S)
sudo install -d -m 0700 "$BAK"
put() { # file target mode
  if cmp -s "$1" "$2"; then return; fi
  local old; old=$BAK/$(basename "$2")
  if [ -e "$2" ]; then
    sudo cp -p "$2" "$old"
    # Not one cp -a of the folder: that would put its mode and SELinux labels on /, /etc and /usr.
    echo "install -m $3 $old $2; if command -v restorecon >/dev/null; then restorecon $2; fi" | sudo tee -a "$BAK/restore.sh" >/dev/null
  fi
  sudo install -m "$3" "$1" "$2"
  if command -v restorecon >/dev/null; then sudo restorecon "$2"; fi
}
U=/etc/systemd/system
units="tether-api tether-hbbs"
[ "$HBBR" = 1 ] && units="$units tether-hbbr"
echo "set -e" | sudo tee "$BAK/restore.sh" >/dev/null
# Also when a check fails below. Nothing replaced (a repeated run): the restore points are older.
rollback() {
  cd /
  if [ "$(sudo cat "$BAK/restore.sh" | wc -l)" -gt 1 ]; then
    echo "Rollback: sudo bash $BAK/restore.sh && sudo systemctl daemon-reload && sudo systemctl restart $units tether-https"
  else
    echo "This run replaced no file."; sudo rm -r "$BAK"
  fi
  echo "Restore points, newest first (undo them in this order):"; sudo ls -1r /var/backups/tether
}
trap rollback EXIT
put backup.sh /usr/local/bin/tether-backup 0755
put tether-backup.service $U/tether-backup.service 0644
put tether-backup.timer $U/tether-backup.timer 0644
put tether-api /usr/local/bin/tether-api 0755
put tether-api.service $U/tether-api.service 0644
[ ! -e caddy ] || put caddy /usr/local/bin/caddy 0755
put Caddyfile /etc/tether/Caddyfile 0644
put hbbs /usr/local/bin/hbbs 0755
put tether-hbbs.service $U/tether-hbbs.service 0644
if [ "$HBBR" = 1 ]; then
  put hbbr /usr/local/bin/hbbr 0755
  put tether-hbbr.service $U/tether-hbbr.service 0644
fi
sudo systemctl daemon-reload
sudo systemctl enable --now tether-backup.timer
sudo systemctl restart $units
sudo systemctl restart tether-https            # WebSockets through Caddy reconnect within seconds
if systemctl cat tether-ddns.service >/dev/null 2>&1; then
  put tether-ddns.service $U/tether-ddns.service 0644
  sudo systemctl daemon-reload
  # DynamicUser under SELinux is untested: put the old unit back if the update does not run.
  sudo systemctl start tether-ddns.service && sudo journalctl -u tether-ddns -n 4 --no-pager | grep -q "duckdns: OK" || {
    # The address changes rarely: go on to the checks below.
    if sudo test -e "$BAK/tether-ddns.service"; then
      sudo install -m 0644 "$BAK/tether-ddns.service" $U/tether-ddns.service
      if command -v restorecon >/dev/null; then sudo restorecon $U/tether-ddns.service; fi
      sudo systemctl daemon-reload
      echo "ddns update failed: old unit restored"
    else
      echo "ddns update failed (unit unchanged): see journalctl -u tether-ddns"
    fi
  }
fi

sleep 5
for u in tether-hbbs tether-hbbr tether-api tether-https; do systemctl is-active -q $u || { echo "$u is NOT active"; exit 1; }; done
# What runs, not what lies on the disk.
for b in hbbs hbbr tether-api; do
  pid=$(systemctl show -p MainPID --value "tether-${b#tether-}")
  [ "$(sudo sha256sum "/proc/$pid/exe" | cut -d' ' -f1)" = "$(sha256sum $b | cut -d' ' -f1)" ] || { echo "$b: another file is running"; exit 1; }
done
[ ! -e caddy ] || cmp -s caddy /usr/local/bin/caddy || { echo "caddy was not replaced"; exit 1; }
if sudo journalctl -u tether-api -n 20 --no-pager | grep -q "RELAY_HOST is not set"; then echo "tether-api did not get RELAY_HOST"; exit 1; fi
curl -fsS localhost:21122/readyz >/dev/null
curl -fsS localhost:21121/readyz >/dev/null
code=$(curl -s -o /dev/null -w '%{http_code}' "https://$RELAY_HOST/api/policy" || true)
case $code in 200|404) ;; *) echo "https://$RELAY_HOST/api/policy answered $code"; exit 1;; esac
cd /; rm -rf ~/tether-update
echo "ok: $RELAY_HOST runs $(/usr/local/bin/hbbs --version)"
EOF
