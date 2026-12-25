# Production relay deployment

Tether's relay runs on an **Oracle Cloud Always Free** VM and is reached through a permanent free
DNS name. Clients are built against the **name**, never the IP, so an IP change does not break
installed clients.

| Item | Value |
| --- | --- |
| Relay name | `tether-desk.duckdns.org` |
| Server key (`TETHER_PUB_KEY`) | `fe8A7xTX72RJlJypn8aBxG3NZHHxygCLPQqCWxbeev8=` |
| Host | OCI `VM.Standard.E2.1.Micro` (Always Free), Oracle Linux 9, region eu-amsterdam-1 |
| Public IP | ephemeral (free); the DNS name follows it |
| Ports | **TCP 443** (Caddy → `/ws/id`, `/ws/relay`; what Tether clients use) and **TCP 80**. `install.sh` only opens port 80; the front end listens there and answers with a redirect to https. On the production relays a firewalld forward of 80 to 443 was added by hand (step 4 below), which is what serves TLS on port 80 for the fallback route in [connection-resilience.md](connection-resilience.md); `install.sh` does not add it (its comment says never to forward 80 to the TLS port). Legacy TCP 21115–21117 and UDP 21116 are still open for stock RustDesk clients and can be closed. |
| Services | `tether-hbbs`, `tether-hbbr` (patched for WebSocket hosts), `tether-https` (Caddy, Let's Encrypt), `tether-api` (policy, heartbeats, releases, download page, diagnostics; `MemoryMax=64M`), `tether-ddns.timer` (systemd, enabled at boot) |
| Admin key | `ADMIN_PUB_KEY` in `/etc/tether/api.env`: the public half of the Tether Manage admin key (comma-separated to trust several during a rotation). Without it the admin endpoints answer 503. |
| Device status | Optional health reports from a monitoring agent ([health.md](health.md)); on by default, needs `ADMIN_PUB_KEY`. Settings in `/etc/tether/api.env`: `STATUS=off` switches it off (every status route answers 503), `STATUS_TARGET_RPS` (default 10 posts per second the devices are paced to), `STATUS_MAX_DEVICES` (default 20000; more needs a larger `MemoryMax` in `tether-api.service`, [scaling.md](scaling.md)). Data in `/var/lib/tether-api/status/`: in the relay's backup ([Backup and restore](#backup-and-restore)). Without `keys.jsonl` every device has to enrol again; without `revoked.json` revoked enrolment tokens work again until they expire. The other files there are reports and caches. An unreadable `keys.jsonl` or `revoked.json` locks only the status routes (503) until it is repaired and tether-api restarted ([health.md](health.md#the-locked-state)). Deploy order before the first monitor publish, on every relay: the new tether-api binary first, then the proxy configuration (Caddyfile or nginx.conf, which sends `monitor.json` to tether-api) ([updates.md](updates.md#device-status-agent-monitorjson-and-enrolment-tokens)). Agents that Tether installs enrol with a Tether proof, which tether-api checks against hbbs (`HBBS_PEER_URL`, default `http://127.0.0.1:21122`, fits a relay where both run on one server): [below](#update-the-agent-through-tether-070). |
| Download page | `https://tether-desk.duckdns.org/` (published from Tether Manage; files under `/var/lib/tether-api/download/<channel>/…`) |
| Data | `/var/lib/tether` (key pair `id_ed25519` + peer DB). Losing `id_ed25519` means a key rotation ([key-rotation.md](key-rotation.md)): keep a copy of the backup elsewhere ([Backup and restore](#backup-and-restore)). |
| Several organisations | One deployment (relay, keys, roster, builds) per organisation whose technicians must not see another's machines: [several-organisations.md](several-organisations.md). |
| Server key rotation | `/etc/tether/keys.env` (`KEYS_ACCEPT=<old public key>` while a new key signs), read by hbbs and hbbr; `server/rotate-key.sh switch|retire|rollback`. Steps: [key-rotation.md](key-rotation.md#operator-steps). |

## Cost

Everything used is in Oracle's Always Free tier and costs nothing: one E2.1.Micro instance, the
default VCN, an ephemeral public IP and the default boot volume. DuckDNS is free with no expiry.
No other paid resources were created.

## How it was set up

1. `dist/linux-relay` copied to the VM, then `sudo ./install.sh tether-desk.duckdns.org`. The
   installer opens firewalld and creates the hardened systemd units. It gives everything in
   `/var/lib/tether` to user `tether` (private keys 0600; hbbs and hbbr exit when they cannot read
   the key) and in `/var/lib/tether-api` to `tether-api`, keeps settings added to `server.env` and `api.env`, and ends with an error when one of the four services does not stay up (active 4
   seconds in a row within 30 s). On hosts with raw iptables it inserts its rules before the first
   REJECT rule.
2. OCI security list: ingress rules for TCP 21115–21117 and UDP 21116 from `0.0.0.0/0`.
3. DuckDNS: `/etc/tether/duckdns.env` (root-only, holds the token), plus
   `server/systemd/tether-ddns.{service,timer}`, which refresh the name every 5 minutes and at boot. The service runs as a systemd
   `DynamicUser` (not root) and passes the URL with the token to curl on stdin, so the token is in
   no command line.
4. HTTPS front end (443-only clients, see [corporate-networks.md](corporate-networks.md)):
   - Caddy static binary at `/usr/local/bin/caddy`, system user `tether-https`;
   - `server/caddy/Caddyfile` copied to `/etc/tether/Caddyfile`, with `RELAY_HOST=tether-desk.duckdns.org` in `/etc/tether/server.env`;
   - `server/systemd/tether-https.service` enabled; TCP 443 opened in the OCI security list and firewalld;
   - port 80 fallback, added by hand on these relays (not by `install.sh`, which only opens 80 so the front end can redirect to https): `firewall-cmd --permanent --add-forward-port=port=80:proto=tcp:toport=443 --add-port=80/tcp` plus an OCI ingress rule for TCP 80;
   - the certificate comes from Let's Encrypt via TLS-ALPN-01 on 443 (no port 80 needed) and renews automatically.
   - Alternative front end: `sudo PROXY=nginx ./install.sh <host>` installs nginx from nginx.org
     with its ACME module instead (same routes, same unit name, 2.7× less memory per device);
     why and how to switch and back: [proxy-benchmark.md](proxy-benchmark.md). The switch also works
     on a fresh node, and `server.env` (which names the proxy the next run keeps) is written only
     after the new proxy config passed its test. nginx sends `releases.json`, `releases-v2.json` and `monitor.json`
     to tether-api and has no `gzip_static`.
5. Relay API (`tether-api`, 0.3.0+): binary at `/usr/local/bin/tether-api` (`install`, not `mv`,
   so SELinux labels are right), user `tether-api`, data in `/var/lib/tether-api` (0750; Caddy's
   user is in group `tether-api` to read `download/`), `server/systemd/tether-api.service`,
   `/etc/tether/api.env` with `ADMIN_PUB_KEY=<base64>`. The unit also reads `/etc/tether/server.env`
   for `RELAY_HOST`: tether-api accepts the signed requests of current apps (`Tether-Sig: v2`) only
   for that name, and answers them with 401 without it. `TETHER_SIG_V1=off` in `api.env` refuses the
   older signatures once every Tether Manage and technician app is updated
   ([api.md](api.md#admin-endpoints-signed-requests)). **Update order:** first every relay, with
   `RELAY_HOST` set to the host name(s) entered for it in Tether Manage; then Tether Manage and
   the apps; last `TETHER_SIG_V1=off`. The apps do not fall back to v1 by themselves.
   Roll out the new `Caddyfile` / `nginx.conf` together with the new tether-api: tether-api closes
   an idle connection after 30 s, and the proxies now keep idle connections to it for 20 s only
   (`keepalive 20s` / `keepalive_timeout 20s`).
   Docker: the containers run as uid 65532. On an **existing** docker-compose relay run
   `sudo chown -R 65532:65532 data && sudo chmod 0700 data` before `docker compose up -d` with the
   new image; otherwise hbbs and hbbr cannot open their database and key and restart in a loop. Restart `tether-https` after changing the
   Caddyfile (its admin API is off). A fresh server gets all of this from
   `sudo ADMIN_PUB_KEY=<key> ./install.sh tether-desk.duckdns.org`.
6. VM tuning for the 1 GB micro shape:
   - kdump disabled and the `crashkernel` reservation removed (it reserved 448 MB, which starved
     the VM until it froze);
   - a 2 GB swap file added as a safety net.
   - `dnf-makecache.timer` disabled (`install.sh` does this on VMs under 1.5 GB): its metadata refresh
     needs ~700 MB and stalled relay 1 for several minutes on 2026-11-04 (OOM killer, SSH and HTTPS
     timing out; clients moved to relay 2). On an existing relay:
     `sudo systemctl disable --now dnf-makecache.timer`.

## Relay 2 (high availability)

A second, independent node with the same stack and the **same key pair**
([relay-ha.md](relay-ha.md)).

| Item | Value |
| --- | --- |
| Name | `tether-desk2.duckdns.org` (DuckDNS, `tether-ddns.timer`) |
| Host | OCI instance `tether-relay-2`, `ocid1.instance.oc1.eu-amsterdam-1.anqw2ljr2k2q4vycutwdi4p62yb5ee6ody3rzy6k3kgvyfcpoqiau4sndjtq`, `VM.Standard.E2.1.Micro` (Always Free), Oracle Linux 9.8, AD-1, same subnet and security list as relay 1 |
| Public IP | `92.5.231.71` (ephemeral, free) |
| Key | `/var/lib/tether/id_ed25519{,.pub}` copied from relay 1 (`fe8A7xTX…`) |
| Relay list | `/etc/tether/server.env`: `RELAY_SERVERS=tether-desk2.duckdns.org\|http://127.0.0.1:21121/readyz,tether-desk.duckdns.org\|https://tether-desk.duckdns.org/readyz/relay` |
| Admin key | `ADMIN_PUB_KEY=LdVr9FeDLNbgO6T8PPHddPsicLPr5Hkly1MXqmaLwKI=` |
| Tuning | crashkernel removed, kdump disabled, 2 GB `/swapfile` (as relay 1) |

Cost check at creation (2026-11-03): `vm-standard-e2-1-micro-count` limit 2, 1 used before; the
Always Free block storage allowance is 200 GB, 47 GB used before, plus the new 47 GB default boot
volume. No other resources were created.

Set up with the bundle from this repository (binaries with drain support):

```bash
sudo DUCKDNS_DOMAIN=tether-desk2 DUCKDNS_TOKEN=<token> ADMIN_PUB_KEY=<key> \
  RELAY_SERVERS='tether-desk2.duckdns.org|http://127.0.0.1:21121/readyz,tether-desk.duckdns.org|https://tether-desk.duckdns.org/readyz/relay' \
  ./install.sh tether-desk2.duckdns.org      # after copying the key pair into /var/lib/tether
```

## Building clients for this relay

```bash
TETHER_SERVER=tether-desk.duckdns.org \
TETHER_PUB_KEY=fe8A7xTX72RJlJypn8aBxG3NZHHxygCLPQqCWxbeev8= \
TETHER_ADMIN_PUB_KEY=<admin public key from Tether Manage> \
TETHER_UPDATER_PUB_KEY=<updater public key from Tether Manage> \
npx tauri build --bundles nsis           # apps/desktop (technician installer)
# apps/quick: same env, `npx tauri build` -> TetherQS.exe (portable, no installer)
```

A technician app for a second organisation that must install beside this one on the same PC is
built with `TETHER_INSTANCE` and the `--config` of `scripts/instance-config.sh`
([several-organisations.md](several-organisations.md#two-organisations-on-one-pc)).

Release builds refuse to compile without the four values. They are stored as GitHub Actions
secrets in `fnpanic/tether` for the macOS and Windows CI builds. After a server key rotation
(phase 2 of [key-rotation.md](key-rotation.md)) set `TETHER_PUB_KEY` (secret and
`scripts/build-macos.sh`) to the new key, so new installs start with it; installed clients follow
the signed key list and need no reinstall. Publish the artifacts with
Tether Manage (Releases); see [updates.md](updates.md).

## Operations

```bash
ssh -i ~/.ssh/tether_oracle opc@tether-desk.duckdns.org
sudo systemctl status tether-hbbs tether-hbbr tether-https tether-api tether-ddns.timer
sudo journalctl -u tether-hbbs -f
```

## Update: hbbs with WebRTC signalling and STUN (direct IPv6 / NAT hole punching)

Only `hbbs` changes (bundle `dist/linux-relay`, checksums in `dist/SHA256SUMS`; since 2026-11-05 it also contains the TURN server, see [stun-turn.md](stun-turn.md)). No firewall, OCI,
key, `api.env` or Caddy change: the STUN responder uses UDP 21116, which firewalld and the OCI
security list (`Default Security List for vcn-20261103-1048`, ingress `udp 0.0.0.0/0 21116`)
already open on both relays. Relayed sessions do not use hbbs and keep running; hosts
re-register within seconds. One relay at a time, relay 2 first:

```bash
# from the PC, Git Bash, in C:\install\remote-support
grep linux-relay/bin/hbbs dist/SHA256SUMS; sha256sum dist/linux-relay/bin/hbbs   # must match
for ip in 92.5.231.71 158.101.205.185; do
  scp -i ~/.ssh/tether_oracle dist/linux-relay/bin/hbbs opc@$ip:/tmp/hbbs.new
  ssh -i ~/.ssh/tether_oracle opc@$ip 'set -e
    sudo cp -p /usr/local/bin/hbbs /usr/local/bin/hbbs.bak-0.5
    sudo install -m 0755 /tmp/hbbs.new /usr/local/bin/hbbs && rm /tmp/hbbs.new
    sudo restorecon /usr/local/bin/hbbs
    sudo systemctl restart tether-hbbs
    sleep 3; systemctl is-active tether-hbbs; curl -s localhost:21122/readyz'
  python tools/turn-bench/turn-check.py $ip   # STUN ok + TURN Allocate -> 401
done
```

Rollback per relay: `sudo install -m 0755 /usr/local/bin/hbbs.bak-0.5 /usr/local/bin/hbbs && sudo systemctl restart tether-hbbs`.
Clients from 0.5.x keep working with the new hbbs (they send no offer); new clients against the
old hbbs stay on the relay (see [relay-ha.md](relay-ha.md#ipv6-and-nat-hole-punching-webrtcice)).

## Updating a relay

The bundle `dist/linux-relay` is built with `scripts/build-relay.sh` and tested with
`scripts/test-relay.sh`; `dist/SHA256SUMS` lists it. `scripts/deploy-relay-update.sh` rolls it out to
**one** relay per run. Take the backup relay first, check it, then run it for the primary:

```bash
# from the PC, Git Bash, in the repository
HBBR=1 bash scripts/deploy-relay-update.sh <user>@<backup relay> ~/.ssh/<key>
```

Without `HBBR=1` it stops when the bundle's hbbr differs from the installed one, so a relay is never
left half updated without notice. With it hbbr restarts too: open relayed sessions get up to 300 s to
end (`DRAIN_TIMEOUT`), the rest reconnect.

It checks first and stops without changing anything when a check fails: the bundle matches
`dist/SHA256SUMS`, the `tether` user can read `/var/lib/tether/id_ed25519` (hbbs and hbbr exit
otherwise), `RELAY_HOST` is in `/etc/tether/server.env` (tether-api needs it for the request
signatures of current apps), Caddy is the front end (nginx relays are updated by hand), and the new
Caddyfile validates. Then it installs tether-api, hbbs, hbbr and their units, the Caddyfile and, where
one exists, the ddns unit (the old one comes back if the update does not answer OK), and restarts
them. At the end all four services must be active, the *running* programs must be the bundle's
(SHA-256 of `/proc/<pid>/exe`), and `/readyz` of hbbs and hbbr and `https://<host>/api/policy` must
answer. Hosts re-register within seconds.

Before it changes anything it makes a [backup](#backup-and-restore) of the relay's key, settings and data,
and stops when that fails; it also installs the daily backup on a relay that does not have it yet.
Every run keeps the files it replaced in `/var/backups/tether/<time>/` and prints the command that
puts them back (`restore.sh` in that folder, then a restart). `scripts/test-deploy-relay.sh` tests two
rollouts and a rollback against a fake relay. Which build runs: `hbbs --version`, the metric
`tether_build_info`, and the relay table in Tether Manage show `git describe` of the checkout it was
built from.

After both relays: update Tether Manage and the apps, and when every Manage and technician app is
updated set `TETHER_SIG_V1=off` in `/etc/tether/api.env` and restart tether-api
([management.md](management.md), [api.md](api.md)).

## Changed device keys (HOST_KEYS)

Relays of 0.7.2 notice when a device asks for a known ID with another key
([encryption.md](encryption.md), section 8). `HOST_KEYS` in `/etc/tether/server.env` says what happens
when machine and IP are the same:

| Value | |
| --- | --- |
| `count` (default) | Accepted as before, and shown in Tether Manage (Devices, Device keys), in hbbs's log (`host key change …`) and in the metric `hbbs_host_key_changes_total` |
| `enforce` | Refused until an administrator allows the device in Tether Manage |

Any other value stops hbbs at start. hbbs needs `ADMIN_PUB_KEY` to check approvals: its unit reads
`/etc/tether/api.env` for that, and Tether Manage says when it is missing. It reads the approvals
from `/var/lib/tether-api/key-resets.json` (`KEY_RESETS_FILE`), within 5 seconds after a change.

Switching to `enforce`:

1. Update the relays, then Tether Manage, then the apps.
2. Leave it on `count` for at least four weeks after most devices run 0.7.2. Look at the devices with
   `result=unproven`, first those with `client=old`: an app before 0.7.2 that is refused takes a new ID
   without a message. Clear up the causes: two Windows users who run Tether without unattended access
   on one PC, unattended access that was removed, PCs that are reset to an image at every start.
   `client=quick` can be ignored.
3. Set `HOST_KEYS=enforce` on every relay on the same day and restart hbbs.

Back: remove the line and restart hbbs. Before going back to an hbbs older than 0.7.2, allow the
devices that wait: against it they take a new ID after about 30 seconds.

## Backup and restore

For relays installed with `server/install.sh` (Docker and Kubernetes: back up the volumes with their
own tools). `install.sh` and `scripts/deploy-relay-update.sh` put `server/backup.sh` on the relay as
`tether-backup` and switch on `tether-backup.timer`: one backup a day, the newest 14 are kept (also
counting those made by hand or by an update).

```bash
sudo tether-backup backup                  # one now; prints the path of the archive
systemctl list-timers tether-backup.timer  # when the next one runs
journalctl -u tether-backup -n 5           # how the last one went
```

An archive (`/var/backups/tether-relay/<relay>-<UTC time>.tar.gz`) holds:

| Part | Without it |
| --- | --- |
| `/var/lib/tether`: server key, peer database | A new key: a forced [key rotation](key-rotation.md). No peers: any computer can take the ID of a host that is offline |
| `/etc/tether`: settings, admin public key, proxy configuration, DuckDNS token | Everything to be set up again |
| `/var/lib/tether-api`: policy, server key list, team document, device status, revoked tokens, custom apps, allowed device keys, diagnostics, session and team audit logs, release indexes (not the open invitation links: withdrawn ones must not come back) | Monitored devices enrol again, revoked tokens work again, no technician is admitted until the team document is published |

Not in it: the release files (programs) under `download/`, certificates (Caddy gets new ones),
monitoring data, and units or firewall rules added by hand. The peer database is copied with SQLite's
own backup function while hbbs runs, so nothing stops. A backup needs `python3`. When less than 2 GB
would stay free, older archives are deleted first (the newest two stay); if that is not enough, the
backup is refused.

**The archive contains the relay's private key.** On the relay only root can read it (`0600` in a `0700`
folder). Keep one copy elsewhere, since a lost disk takes the backups with it, and never store that copy
unencrypted. From an admin's PC (Git Bash or Linux), so that the plain archive is on no other disk:

```bash
ssh <user>@<relay> 'sudo sh -c "cat \$(ls -1t /var/backups/tether-relay/*.tar.gz | head -n 1)"' \
  | gpg --symmetric --cipher-algo AES256 -o relay-backup.tar.gz.gpg      # asks for a passphrase
gpg -d relay-backup.tar.gz.gpg | tar -tz >/dev/null && echo complete     # check it
```

Keep the passphrase apart from the file, for example with the one of the Tether Manage keys.

**Restore on a new machine.** Its name must be the one the apps know, so the DNS name moves to it.

1. Copy the install bundle (`dist/linux-relay`, the version that ran before or a newer one) to the machine.
2. Put the files back. Nothing is started yet:
   `gpg -d relay-backup.tar.gz.gpg | ssh <user>@<new machine> 'sudo bash linux-relay/backup.sh restore -'`
3. An archive from before or during a [key rotation](key-rotation.md) brings back the old key, or goes on
   accepting it. Do not start the relay before both points are done. Compare the server key with the one
   in use today:
   `ssh <user>@<new machine> 'sudo cat /var/lib/tether/id_ed25519.pub'` must show the same as
   `https://<other relay>/rendezvous/pubkey` or, without another relay, the `TETHER_PUB_KEY` you build
   the apps with now.
   - If it differs: apps refuse a retired key, and it may have been retired because it leaked. Put the
     current `id_ed25519` and `id_ed25519.pub` over the two files in `/var/lib/tether`: from the other
     relay, from the folder of **Save key files…**, or from a newer archive.
     Not with `rotate-key.sh switch`: it needs an installed relay and would keep accepting the old key.
   - Also if it is the same: delete `/var/lib/tether/id_ed25519.old*` and `/etc/tether/keys.env`, unless a
     rotation is under way; then `keys.env` must name the other key in use (`KEYS_ACCEPT=<public key>`),
     as on the other relay. If you ever rotated the key, replace `/var/lib/tether-api/server-keys.json`
     (the signed server key list) with the one of the other relay, or with the newest
     `server-keys/published/<serial>.json` of Tether Manage ([its files](management.md#data-folder)).
4. If the relay does not use DuckDNS, point its DNS name at the new machine. With DuckDNS the next step
   does it: for a trial beside the running relay, delete `/etc/tether/duckdns.env` first.
5. `cd linux-relay && sudo ./install.sh <relay name>` (the restore prints the command). It creates the
   users, gives them the files and starts the services with the restored settings. Open the ports in
   the cloud firewall.
6. Check: `cat /var/lib/tether/id_ed25519.pub` shows the current public key, Tether Manage › Status shows
   the relay, a known host is online and accepts a session.
7. In Tether Manage publish again what is newer than the backup: the policy, the team document
   ([Team](management.md#team)) and revocations.
8. Bring the releases back. The restored relay offers none, since the programs are not in the archive:
   - Another relay has them: in Tether Manage run **Publish to missing relays** for each release, then
     publish the download page again. For the monitoring agent run its publish command again
     ([health.md](health.md#publishing-an-agent-or-a-check-pack-update)).
   - It is the only relay: before step 5 also put back the signed release indexes, which hold the
     rollouts and halts (Tether Manage does not publish over a lost one):
     `gpg -d relay-backup.tar.gz.gpg | ssh <user>@<new machine> "sudo tar -xzp --no-same-owner -C / --wildcards 'var/lib/tether-api/download/*.json' --exclude=latest.json"`.
     Then publish the current releases and the download page again right after step 6: until then the
     indexes name programs this relay does not have, and updates fail.

An older state is in force until step 7: a technician removed or a token revoked after the backup is
accepted again.

`restore` changes nothing on a machine that already has a relay. `--replace-live` (after the archive)
overrides that: it first makes a backup of the present state (also when the server key is missing;
`restore` does not take such an archive, unpack what you need with `tar`), and replaces nothing when that
fails. A damaged peer database is saved as it is. If the disk cannot read it at all, the message names the
file: move it to another folder and run the command again. Then `restore` stops the services, replaces
key, settings and data, and leaves the releases. The relay is down until `install.sh` has run. If a service
does not stop, it starts the others again and changes nothing.

With two relays, the other one keeps serving, and its server key is the same; restore the lost one
all the same, for its audit log, device status and settings.

`scripts/test-relay-restore.sh` runs this on empty folders with the real hbbs and tether-api: an existing
host is accepted by the restored relay, another computer that claims its ID is refused.

Run on two empty Ubuntu 24.04 machines (WSL, real systemd) on 2026-12-25: installed and backed up on one,
restored on the other. Same server key and settings, all services up, the known host accepted, another
computer with its ID refused, and a second `restore` over the live relay refused.

## Update: the agent through Tether (0.7.0)

Tether 0.7.0 can install the health monitoring agent itself ([health.md](health.md#installing-the-agent-through-tether)).
The agent enrols with a grant from the policy and a Tether proof; tether-api asks hbbs for the
key of the Tether ID (`GET /peer-pk/<id>` on hbbs's health port) and checks the proof against it.

- **Settings.** tether-api: `HBBS_PEER_URL` (`/etc/tether/api.env`; default
  `http://127.0.0.1:21122`, comma-separated for several hbbs, tried in order, 2 s for all; only
  plain `http://<host>:<port>`, since hbbs's health port has no TLS: keep it on loopback or a trusted
  private network; `off` refuses proof enrolments with `503 tether proof needs HBBS_PEER_URL`).
  hbbs: `PEER_LOOKUP_FROM` (comma-separated CIDRs, default empty: loopback only; a bad entry stops
  hbbs at start; the health port listens on IPv4 only). On these relays, where tether-api and hbbs
  run on the same VM, the defaults work and nothing is set. Where tether-api runs elsewhere (for
  example in Kubernetes, [kubernetes.md](kubernetes.md)), set both, and keep `PEER_LOOKUP_FROM` narrow:
  anyone inside it can look up any ID's key.
- **No proxy route.** Caddy and nginx forward only `/rendezvous/pubkey` to the health port;
  `/peer-pk` must never be reachable from outside through a broader route on the same host, or
  every outside caller would arrive as loopback.
- **Order.** 1. Every relay: the relay update of release 0.7.0 (tether-api and hbbs;
  `scripts/deploy-relay-update.sh` replaces both). A relay has it when `GET /api/team/config` answers
  `200` or `404 no sign-in configured`, not `404 not found` (the version number tether-api reports,
  for example in Manage's Home, is not the release number). 2. The agent 0.2.0 or later to
  `monitor.json`. 3. Tether Manage and the apps 0.7.0, built with
  [`TETHER_HEALTH_AGENT=1`](health.md#the-build-switch). 4. Last the policy with `health.agent`. A relay
  without the update refuses to store that policy (`400 unknown feature "health.agent"`), the grant and
  the proof field; an hbbs without it answers `404` to every lookup (`409 tether id unknown to this
  relay`). Details: [updates.md](updates.md#relay-deploy-notes).
- **Rollback after a signed team document.** When a relay accepts the first signed team document
  it deletes `team/roster.json` (the plain roster is never read again). tether-api 0.6 knows only
  that file: rolled back to 0.6 after a signed document was published, the relay admits no member at
  all. Before publishing the first signed team document, back up `/var/lib/tether-api/team/roster.json`
  on every relay; to roll back, stop tether-api, put that copy back (owner `tether-api`, mode
  `0600`), install 0.6 and start it. Members added since then are not in it.
- **Rollback and used nonces.** This relay appends each signed request's nonce to
  `/var/lib/tether-api/nonces.log` and writes the whole set to `nonces.json` only every 10 000 lines.
  tether-api 0.6 reads only `nonces.json`: rolled back to 0.6, up to 10 000 recent signed requests
  (those in the log) can be replayed for at most 601 s after they were made. To close that, wait
  601 s after stopping tether-api before starting 0.6.
- **Check.** On the relay, `curl -s localhost:21122/peer-pk/<a Tether ID registered there>` prints
  the key; from another address the same request gets `404`.
- **Not tried yet:** none of this has been deployed to these relays or run against a real
  installation.
