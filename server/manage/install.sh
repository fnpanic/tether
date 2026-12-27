#!/usr/bin/env bash
# Install or update Tether Manage as a service on a Linux server with systemd (docs/manage-service.md): the
# service, a daily backup and, on a server of its own or beside a relay with Caddy, its page on TCP 443.
#   sudo PUBLIC_URL=https://manage.example.com RELAYS=https://relay.example.com ADMIN_PUB_KEY=<b64> \
#     MANAGE_ALLOW="10.20.0.0/16 192.168.5.0/24" ./manage/install.sh [path/to/binaries]
# All settings: manage.env.example. They are kept in /etc/tether/manage.env, and a later run needs only what
# changes. Safe to re-run: accounts, drafts, the log and settings stay, and the service restarts (which signs
# everybody out) only when it or its settings changed since it was started, also by hand.
# Exit code 0 only when the page answers over HTTPS.
set -euo pipefail
umask 022
HERE="$(cd "$(dirname "$0")" && pwd)"
NEW="${1:-$HERE/bin}/tether-manage-server"
BIN=/usr/local/bin/tether-manage-server
ENV=/etc/tether/manage.env
CADDY=/usr/local/bin/caddy
# For each unit the checksums of the files it was last started with here: what a run that was cut short left to do,
# and what was changed by hand. Not in /etc/tether, which a restore of the relay replaces.
STARTED=/var/lib/tether-manage-installed

refuse() { printf '%s\n' "$@" "Nothing was changed." >&2; exit 1; }
[ "$(id -u)" = 0 ] || refuse "Run as root (sudo)."
[ -x "$NEW" ] || refuse "Missing: $NEW"
"$NEW" --version >/dev/null 2>&1 || refuse "$NEW does not run on this computer ($(uname -m))."
command -v curl >/dev/null || refuse "curl is needed to check the page: install it."

# Settings: as given now, else as in manage.env.
given=()
for k in PUBLIC_URL RELAYS ADMIN_PUB_KEY MANAGE_ALLOW MANAGE_TLS_CERT MANAGE_TLS_KEY TRUSTED_PROXY LISTEN AUDIT_DAYS AUDIT_MB HTTPS_PROXY; do
  if [ -n "${!k+x}" ]; then
    case "${!k}" in *[$'\n"\\\'']*) refuse "$k must not contain quotes, backslashes or line breaks." ;; esac
    given+=("$k")
  else
    printf -v "$k" '%s' "$(sed -n "s/^$k=//p" "$ENV" 2>/dev/null | tail -n 1 | sed 's/^"\(.*\)"$/\1/')"
  fi
done
LISTEN="${LISTEN:-127.0.0.1:21130}"
MANAGE_ALLOW="$(tr -s ', ' ' ' <<<"$MANAGE_ALLOW" | sed 's/^ //; s/ $//')"

need=()
[ -n "$PUBLIC_URL" ] || need+=("PUBLIC_URL     the address people open, a name of its own: https://manage.example.com")
[ -n "$RELAYS" ] || need+=("RELAYS         every relay, comma-separated: https://relay.example.com,https://relay2.example.com")
[ -n "$ADMIN_PUB_KEY" ] || need+=("ADMIN_PUB_KEY  the admin public key (Tether Manage on the key holder's PC, Keys)")
[ -n "$MANAGE_ALLOW" ] || need+=("MANAGE_ALLOW   who may open the page: the networks of your office and VPN, separated by spaces, for"
  "               example \"10.20.0.0/16 192.168.5.0/24\". Everybody else is refused. \"all\" lets the whole"
  "               internet try passwords here: not with local accounts")
[ ${#need[@]} = 0 ] || refuse "Settings are missing. Give them before the command (sudo NAME=value ... $0):" "${need[@]}"

HOST="${PUBLIC_URL#https://}"
[ "$PUBLIC_URL" = "https://$HOST" ] && [[ "$HOST" =~ ^([a-z0-9-]+\.)+[a-z0-9-]*[a-z][a-z0-9-]*$ ]] ||
  refuse "PUBLIC_URL must be https:// and a host name in small letters, without port, path or IP address: https://manage.example.com"
relay_host="$(sed -n 's/^RELAY_HOST=//p' /etc/tether/server.env 2>/dev/null || true)"
case ",$relay_host," in *",$HOST,"*) refuse "PUBLIC_URL is the name of the relay on this server. Tether Manage needs a name of its own." ;; esac
for n in $MANAGE_ALLOW; do
  case "$n" in
    all) MANAGE_ALLOW=all ;;
    */0) refuse "MANAGE_ALLOW: $n is everybody. If you mean that: MANAGE_ALLOW=all" ;;
    *) [[ "$n" =~ ^[0-9a-fA-F:.]+(/[0-9]+)?$ ]] || refuse "MANAGE_ALLOW: $n is not an address or network (10.20.0.0/16)." ;;
  esac
done
# As the service checks them when it starts (front.rs, Settings::read): it must not end over a wrong one.
each() { tr ',' '\n' <<<"$1" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//; /^$/d'; }
while read -r r; do
  [[ "$r" =~ ^https://[A-Za-z0-9.:-]+/?$ ]] || refuse "RELAYS: $r is not the address of a relay (https://relay.example.com). Several are separated by commas."
done < <(each "$RELAYS")
while read -r k; do
  [[ "$k" =~ ^[A-Za-z0-9+/]{43}=$ ]] || refuse "ADMIN_PUB_KEY: $k is not a public key (44 characters, ends with =). Copy it from Tether Manage, Keys."
done < <(each "$ADMIN_PUB_KEY")
[ -n "$(each "$RELAYS")" ] || refuse "RELAYS names no relay."
[ -n "$(each "$ADMIN_PUB_KEY")" ] || refuse "ADMIN_PUB_KEY names no key."
while read -r p; do
  [[ "$p" =~ ^([0-9]+\.){3}[0-9]+$|^[0-9a-fA-F:.]*:[0-9a-fA-F:.]*$ ]] || refuse "TRUSTED_PROXY: $p is not an IP address."
done < <(each "$TRUSTED_PROXY")
[[ "$LISTEN" =~ ^(([0-9]+\.){3}[0-9]+|\[[0-9a-fA-F:.]+\]):[0-9]+$ ]] || refuse "LISTEN must be an IP address and a port: 127.0.0.1:21130"
case "$LISTEN" in 127.* | '[::1]:'*) ;; *)
  [ -n "$(each "$TRUSTED_PROXY")" ] || refuse "LISTEN is open to other computers: name the web server in front of it in TRUSTED_PROXY." ;;
esac
for k in AUDIT_DAYS AUDIT_MB; do [[ "${!k:-1}" =~ ^0*[1-9][0-9]*$ ]] || refuse "$k must be a number above 0."; done
if [ -n "$MANAGE_TLS_CERT$MANAGE_TLS_KEY" ]; then
  [ -n "$MANAGE_TLS_CERT" ] && [ -n "$MANAGE_TLS_KEY" ] || refuse "MANAGE_TLS_CERT and MANAGE_TLS_KEY belong together: give both, or neither."
  for f in "$MANAGE_TLS_CERT" "$MANAGE_TLS_KEY"; do [ -r "$f" ] || refuse "Cannot read $f."; done
  command -v openssl >/dev/null || refuse "openssl is needed to check the certificate: install it."
  openssl x509 -in "$MANAGE_TLS_CERT" -noout -checkend 0 >/dev/null 2>&1 || refuse "$MANAGE_TLS_CERT has expired or is not a certificate (PEM)."
  grep -q "does match" <<<"$(openssl x509 -in "$MANAGE_TLS_CERT" -noout -checkhost "$HOST")" || refuse "$MANAGE_TLS_CERT is not for $HOST."
  pub="$(openssl pkey -in "$MANAGE_TLS_KEY" -passin pass: -pubout 2>/dev/null)" || refuse "$MANAGE_TLS_KEY is not a private key without a passphrase (PEM)."
  [ "$pub" = "$(openssl x509 -in "$MANAGE_TLS_CERT" -noout -pubkey)" ] || refuse "$MANAGE_TLS_KEY is not the key of $MANAGE_TLS_CERT."
fi

# Who serves the page: Caddy on this server (own), the Caddy of the relay here (relay), or a web server that
# somebody else looks after (other); nginx: of these the relay's own, which reads its files as tether-https.
web=own nginx=""
if [ -f /etc/tether/server.env ]; then
  web=relay
  if grep -q '^PROXY="\?nginx' /etc/tether/server.env; then web=other nginx=1
  elif ! grep -q '^import /etc/tether/sites.d/' /etc/tether/Caddyfile; then refuse "The relay on this server is older than 0.8.0: update it first."; fi
elif [ ! -e /etc/systemd/system/tether-https.service ] && [ -n "$(ss -Hltn 'sport = :443' 2>/dev/null)" ]; then
  web=other
fi
case "$LISTEN" in 127.* | '[::1]:'*) ;; *) web=other ;; esac

T="$(mktemp -d)"
trap 'rm -rf "$T" $CADDY.new' EXIT
# The page's site as Caddy takes it, with the certificate and key given (none: automatic).
site() {
  local e=()
  if [ -n "$1" ]; then e+=(-e '/# @automatic begin/,/# @automatic end/d' -e "s|# @own tls .*|tls $1 $2|")
  else e+=(-e '/# @\(automatic \|own \)/d'); fi
  if [ "$MANAGE_ALLOW" = all ]; then e+=(-e '/# @limited begin/,/# @limited end/d'); else e+=(-e '/# @limited /d'); fi
  sed "${e[@]}" -e "s|^manage\.example\.com |$HOST |" -e "s|10\.0\.0\.0/8 192\.168\.0\.0/16|$MANAGE_ALLOW|" -e "s|127\.0\.0\.1:21130|$LISTEN|" "$HERE/site.caddy"
}
crt="" key="" caddy=$CADDY
if [ -n "$MANAGE_TLS_CERT" ] && { [ "$web" != other ] || [ -n "$nginx" ]; }; then
  install -m 0600 "$MANAGE_TLS_CERT" "$T/crt"; install -m 0600 "$MANAGE_TLS_KEY" "$T/key"
  crt=/etc/tether/tls/manage.crt key=/etc/tether/tls/manage.key
fi
if [ "$web" != other ]; then
  if [ "$web" = own ]; then
    config="$HERE/Caddyfile"
    [ -z "$HTTPS_PROXY" ] || export HTTPS_PROXY
    # Beside the one in use, and not in /tmp, where many servers let no program run.
    rm -f $CADDY.new
    bash "$HERE/../caddy/get-caddy.sh" $CADDY.new ||
      refuse "The web server Caddy could not be downloaded from github.com (above)." \
        "Through a proxy: give HTTPS_PROXY. Without internet: put the caddy program of the version named in" \
        "$(cd "$HERE/.." && pwd)/caddy/get-caddy.sh at $CADDY yourself, executable, and run this again."
    [ ! -e $CADDY.new ] || caddy=$CADDY.new
  else
    config=/etc/tether/Caddyfile
  fi
  # The whole configuration is checked before anything in use is replaced: beside a relay a mistake would stop the relay too.
  mkdir "$T/sites.d"
  cp /etc/tether/sites.d/*.caddy "$T/sites.d/" 2>/dev/null || true
  site "${crt:+$T/crt}" "${key:+$T/key}" >"$T/sites.d/manage.caddy"
  sed "s|/etc/tether/sites.d/|$T/sites.d/|" "$config" >"$T/Caddyfile"
  RELAY_HOST="$relay_host" XDG_DATA_HOME="$T" XDG_CONFIG_HOME="$T" $caddy validate --config "$T/Caddyfile" --adapter caddyfile >"$T/log" 2>&1 || {
    tail -n 3 "$T/log" >&2
    refuse "The web server does not accept these settings (above). Is every network in MANAGE_ALLOW right?"
  }
fi

sysuser() { id "$1" >/dev/null 2>&1 || useradd --system --home "$2" --shell /usr/sbin/nologin "$1"; }
sysuser tether-manage /var/lib/tether-manage
install -d -m 0755 /etc/tether /etc/tether/sites.d
install -d -m 0700 $STARTED
put() { # file target mode unit: replaces the target when they differ; from then on the unit needs a restart
  cmp -s "$1" "$2" || { rm -f "$STARTED/$4"; install -m "$3" "$1" "$2"; }
}
restart() { # unit, its files: unless it runs and was last started with the files as they are now
  local unit=$1 sums; shift
  sums="$(sha256sum "$@")"
  # shortcut: files changed by hand, unit restarted by hand, files changed back: not noticed; compare with the process if that ever matters.
  if systemctl is-active -q "$unit" && [ -e "$STARTED/$unit" ] && ! grep -qvxFf "$STARTED/$unit" <<<"$sums"; then return; fi
  [ "$unit $web" != "tether-https relay" ] || echo "Restarting the front end of the relay: open sessions through it reconnect."
  rm -f "$STARTED/$unit"
  # When it does not run, the checks below say so.
  if systemctl restart "$unit"; then echo "$sums" >"$STARTED/$unit"; fi
}

updated=""
if [ -e "$BIN" ] && ! cmp -s "$NEW" "$BIN"; then
  if [ -e "$ENV" ] && [ -d /var/lib/tether-manage ]; then
    echo "Backup before the update:"
    bash "$HERE/backup.sh" backup || refuse "No backup, so no update."
  fi
  install -m 0755 "$BIN" "$BIN.previous"
  updated=1
fi
put "$NEW" "$BIN" 0755 tether-manage
install -m 0755 "$HERE/backup.sh" /usr/local/bin/tether-manage-backup

(umask 077; if [ -e "$ENV" ]; then cat "$ENV"; else cat "$HERE/manage.env.example"; fi >"$T/env")
for k in ${given[@]+"${given[@]}"}; do
  # The line of this setting, also the commented one, else a new one. From the environment: a proxy
  # password must not stand in a command line.
  (umask 077; K="$k=" V="${!k}" awk 'BEGIN { k = ENVIRON["K"] }
    index($0, k) == 1 || (!done && index($0, "#" k) == 1) { if (!done) print k ENVIRON["V"]; done = 1; next }
    { print }
    END { if (!done) print k ENVIRON["V"] }' "$T/env" >"$T/env.new")
  mv "$T/env.new" "$T/env"
done
changed=""
if [ -e "$ENV" ] && ! cmp -s "$T/env" "$ENV"; then install -m 0600 "$ENV" "$ENV.previous"; changed=1; fi
put "$T/env" "$ENV" 0600 tether-manage
chmod 0600 "$ENV"

U=/etc/systemd/system
first=""
[ -e $U/tether-manage.service ] || first=1
put "$HERE/tether-manage.service" $U/tether-manage.service 0644 tether-manage
install -m 0644 "$HERE/tether-manage-backup.service" "$HERE/tether-manage-backup.timer" $U/
install -d -o tether-manage -g tether-manage -m 0700 /var/lib/tether-manage
chown -R tether-manage:tether-manage /var/lib/tether-manage   # restored as root

if [ -n "$crt" ]; then
  # Never readable by others, not even for a moment.
  [ "$web" != own ] || sysuser tether-https /var/lib/tether-https
  install -d -o root -g tether-https -m 0750 /etc/tether/tls
  put "$T/crt" "$crt" 0640 tether-https
  put "$T/key" "$key" 0640 tether-https
  chown root:tether-https "$crt" "$key"
fi
if [ "$web" != other ]; then
  if [ "$web" = own ]; then
    sysuser tether-https /var/lib/tether-https
    install -d -o tether-https -g tether-https -m 0750 /var/lib/tether-https
    put $caddy $CADDY 0755 tether-https
    put "$HERE/Caddyfile" /etc/tether/Caddyfile 0644 tether-https
    put "$HERE/tether-https.service" $U/tether-https.service 0644 tether-https
  fi
  site "$crt" "$key" >"$T/site"
  put "$T/site" /etc/tether/sites.d/manage.caddy 0644 tether-https
  [ -n "$crt" ] || rm -f /etc/tether/tls/manage.crt /etc/tether/tls/manage.key
fi
if command -v restorecon >/dev/null; then restorecon -R /usr/local/bin /etc/tether $U /var/lib/tether-manage || true; fi

if [ "$web" = own ]; then
  # Host firewall: 443 only. Who gets the page is decided by the web server (MANAGE_ALLOW).
  if command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
    firewall-cmd -q --permanent --add-port=443/tcp && firewall-cmd -q --reload
  elif command -v ufw >/dev/null && grep -q "Status: active" <<<"$(ufw status)"; then
    ufw allow 443/tcp
  elif command -v iptables >/dev/null && grep -q -- "-j REJECT" <<<"$(iptables -S INPUT 2>/dev/null)"; then
    # Raw iptables, as on Oracle Cloud's Ubuntu images: before the first REJECT.
    iptables -C INPUT -p tcp --dport 443 -m state --state NEW -j ACCEPT 2>/dev/null ||
      iptables -I INPUT "$(iptables -L INPUT -n --line-numbers | awk '$2 == "REJECT" {print $1; exit}')" -p tcp --dport 443 -m state --state NEW -j ACCEPT
    if command -v netfilter-persistent >/dev/null; then netfilter-persistent save
    else echo "Note: install iptables-persistent to keep the firewall rule after a restart." >&2; fi
  fi
fi

systemctl daemon-reload
systemctl enable tether-manage
systemctl enable --now tether-manage-backup.timer
restart tether-manage "$BIN" "$ENV" $U/tether-manage.service
if [ "$web" != other ]; then
  systemctl enable tether-https
  # Beside a relay the rest belongs to the relay's installer, which restarts it itself.
  files=(/etc/tether/sites.d/manage.caddy ${crt:+"$crt" "$key"})
  [ "$web" != own ] || files+=("$CADDY" /etc/tether/Caddyfile "$U/tether-https.service")
  restart tether-https "${files[@]}"
fi

answers() { [ "$(curl -fsS --noproxy '*' --max-time 10 "$@" 2>"$T/why")" = ok ]; }
up=""
for _ in $(seq 40); do
  if answers -H "Host: $HOST" "http://$LISTEN/healthz"; then up=1; break; fi
  sleep 0.5
done
if [ -z "$up" ]; then
  journalctl -u tether-manage -n 15 --no-pager >&2 || true
  echo "ERROR: Tether Manage does not run. Its last messages are above (journalctl -u tether-manage)." >&2
  [ -z "$updated" ] || echo "Back to the version before: sudo install -m 0755 $BIN.previous $BIN && sudo systemctl restart tether-manage" >&2
  [ -z "$changed" ] || echo "Back to the settings before: sudo install -m 0600 $ENV.previous $ENV && sudo $0" >&2
  exit 1
fi

missing=()
case "$web" in
  other)
    # Also straight at the web server on this computer: many networks do not lead a server back to its own public address.
    answers -k "$PUBLIC_URL/healthz" || { [[ "$LISTEN" =~ ^(127\.|\[::1\]) ]] && answers -k --resolve "$HOST:443:127.0.0.1" "$PUBLIC_URL/healthz"; } ||
    missing+=("$PUBLIC_URL does not answer from here ($(tr '\n' ' ' <"$T/why")). Set up your web server for $LISTEN: samples site.nginx.conf and site.caddy in $HERE.") ;;
  *)
    # A certificate of the organisation's own authority: this server need not know that one, the browsers must.
    # An automatic one takes up to a minute the first time.
    own=(); tries=45
    [ -z "$crt" ] || { own=(-k); tries=10; }
    ok=""
    for _ in $(seq $tries); do
      if answers ${own[@]+"${own[@]}"} --resolve "$HOST:443:127.0.0.1" "$PUBLIC_URL/healthz"; then ok=1; break; fi
      sleep 2
    done
    if [ -z "$ok" ]; then
      missing+=("$PUBLIC_URL does not answer over HTTPS ($(tr '\n' ' ' <"$T/why")).")
      if [ -z "$crt" ]; then
        missing+=("Is there no certificate yet? Let's Encrypt must find $HOST in the public DNS, pointing here, and reach TCP 443 from the internet (also in your provider's firewall). For a name or server only your own network knows, give MANAGE_TLS_CERT and MANAGE_TLS_KEY instead.")
      fi
      missing+=("Messages of the web server: journalctl -u tether-https")
    fi ;;
esac

echo
if [ ${#missing[@]} = 0 ]; then echo "Tether Manage $("$BIN" --version | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -n 1) answers on $PUBLIC_URL"
else echo "Tether Manage runs on this server, but NOBODY CAN OPEN IT YET:"; printf '  - %s\n' "${missing[@]}"; fi
if [ "$web" = other ]; then echo "Who may open the page is decided by your web server, which this installer cannot check. Let in only: $MANAGE_ALLOW"
elif [ "$MANAGE_ALLOW" != all ]; then echo "Only these addresses can open it: $MANAGE_ALLOW"; fi
if [ -n "$nginx" ] && [ -n "$crt" ]; then
  echo "Certificate and key for the relay's nginx: $crt and $key. Load them: sudo systemctl reload tether-https"
elif [ "$web" = other ] && [ -n "$MANAGE_TLS_CERT" ]; then
  echo "Note: MANAGE_TLS_CERT and MANAGE_TLS_KEY were not copied. Your web server needs them in its own settings."
fi
if [ "$MANAGE_ALLOW" = all ]; then
  echo "WARNING: the page is open to EVERYBODY (MANAGE_ALLOW=all): anyone on the internet can try passwords on it."
  echo "         To limit it: sudo MANAGE_ALLOW=\"<networks of office and VPN>\" $0"
fi
if ! getent hosts "$HOST" >/dev/null; then echo "Note: $HOST is not in the DNS this server asks. The computers of your users must find it."; fi
if [ -n "$crt" ] && ! openssl x509 -in "$crt" -noout -checkend 2592000 >/dev/null; then
  echo "WARNING: the certificate ends within 30 days ($(openssl x509 -in "$crt" -noout -enddate | cut -d= -f2)). Put the new files there and run this again."
fi
if key="$(runuser -u tether-manage -- "$BIN" log-key 2>/dev/null)" && [ -n "$key" ]; then
  echo "Public key of the service's log (keep it outside this server; audit-check needs it): $key"
else
  echo "Note: the public key of the service's log could not be read. Try: sudo $BIN log-key"
fi
if [ -n "$first" ]; then
  echo "Next: update every relay and every Tether Manage to 0.8.0, then add the first person:"
  echo "  sudo $BIN user add <name>"
  echo "The rest: docs/manage-service.md"
fi
[ ${#missing[@]} = 0 ]
