# Running a relay

Installing, updating and backing up a relay on a Linux server with systemd. The way from nothing to
a first session: [getting-started.md](getting-started.md). Kubernetes: [kubernetes.md](kubernetes.md).
Names like `relay.example.com` stand for your own.

## What you need

| | |
| --- | --- |
| Server | Linux with systemd and `apt-get` or `dnf`, x86_64 (arm64: build the three programs there yourself). 1 GB of memory carries a small deployment ([scaling.md](scaling.md)); on 1 GB add a swap file. A real machine or VM: a container without systemd does not work |
| Name | A public DNS name. Build the apps for the **name**, never the IP address: then the server can move. Without a domain of your own, a free DuckDNS name works (`DUCKDNS_DOMAIN`, `DUCKDNS_TOKEN` below) |
| Ports | **TCP 443** in, for everything a Tether app does; the certificate (Let's Encrypt) is requested through it too. TCP 80 only redirects browsers to https, unless you switch on [TLS on port 80](#port-80). UDP 21116 is optional: it lets devices find a direct path (STUN) and carries TURN ([stun-turn.md](stun-turn.md)). TCP 21115–21117 are only for stock RustDesk clients |
| Memory | On small cloud images check for a `crashkernel` reservation (`cat /proc/cmdline`): it can take 448 MB of 1 GB. `install.sh` switches off `dnf-makecache.timer` below 1.5 GB, which needs about 700 MB |

`install.sh` opens the ports in firewalld, ufw or iptables on the server itself. A cloud provider's own
firewall (security list, security group) you open yourself.

## Installing

In the folder of the relay download or of your own build ([getting-started.md](getting-started.md#3-install-the-relay)):

```bash
sudo ADMIN_PUB_KEY=<admin public key from Tether Manage> ./install.sh relay.example.com
sudo cat /var/lib/tether/id_ed25519.pub     # TETHER_PUB_KEY for building the apps
```

| Setting (before `./install.sh`) | |
| --- | --- |
| `ADMIN_PUB_KEY` | The public half of the admin key; comma-separated to trust several during a rotation. Without it the admin routes answer 503 |
| `DUCKDNS_DOMAIN`, `DUCKDNS_TOKEN` | Keeps `<domain>.duckdns.org` pointed at this server, every 5 minutes and at boot |
| `RELAY_SERVERS` | Every relay of the deployment, for several ([relay-ha.md](relay-ha.md)) |
| `PROXY=nginx` | nginx (1.19.5 or newer, so not the one of Ubuntu 22.04 or Debian 11) in place of Caddy as the front end: 2.7 times less memory per device ([proxy-benchmark.md](proxy-benchmark.md)) |
| `TLS_PORT_80=on` | [Port 80](#port-80) |

All of them are kept when `install.sh` runs again without them. It ends with an error when one of the
four services does not stay up.

| Installed | Where |
| --- | --- |
| Services | `tether-hbbs` (IDs), `tether-hbbr` (relayed sessions), `tether-api` (policy, releases, device list, download page), `tether-https` (Caddy or nginx), `tether-backup.timer`, with DuckDNS `tether-ddns.timer` |
| Settings | `/etc/tether/server.env` (hbbs, hbbr, front end), `/etc/tether/api.env` (tether-api). Lines you add stay. Restart the service after a change |
| Data | `/var/lib/tether`: the server key `id_ed25519` and the peer database. Losing the key means a [key rotation](key-rotation.md). `/var/lib/tether-api`: policy, releases, audit logs. Both are in the [backup](#backup-and-restore), releases excepted |
| Rotation | `/etc/tether/keys.env` while a second server key is accepted; `rotate-key.sh switch`, `retire`, `rollback` ([key-rotation.md](key-rotation.md#operator-steps)) |

Look after it with:

```bash
sudo systemctl status tether-hbbs tether-hbbr tether-https tether-api
sudo journalctl -u tether-hbbs -f
```

Alerts and dashboards are a separate step: [monitoring.md](monitoring.md).

**Request signatures.** tether-api accepts the signed requests of current apps (`Tether-Sig: v2`) only for
the name in `RELAY_HOST` (`server.env`, set by `install.sh`): enter the relay in Tether Manage under
exactly this name. `TETHER_SIG_V1=off` in `api.env` refuses the older signatures; set it when every
Tether Manage and technician app is newer than 0.5 ([api.md](api.md#admin-endpoints-signed-requests)).

**Device status.** Health reports from a monitoring agent ([health.md](health.md)) are accepted as soon
as `ADMIN_PUB_KEY` is set. In `api.env`: `STATUS=off` switches them off, `STATUS_TARGET_RPS` (default 10)
is the number of posts a second the devices are paced to, `STATUS_MAX_DEVICES` (default 20000) the
limit; more needs a larger `MemoryMax` in `tether-api.service` ([scaling.md](scaling.md)). An unreadable
`keys.jsonl` or `revoked.json` locks only these routes ([health.md](health.md#the-locked-state)).

**Tether Manage as a service**, for several people in a browser, has its own installer and is best put on a server of
its own: [manage-service.md](manage-service.md). Beside a relay it adds a site with a name of its own to the front end,
in `/etc/tether/sites.d/` (Caddy `*.caddy`, nginx `*.conf`). `install.sh` keeps what is there.

**Several organisations** need one deployment each: [several-organisations.md](several-organisations.md).

**A second relay** is installed the same way, with the same server key and a list of both
([relay-ha.md](relay-ha.md)):

```bash
# after copying id_ed25519 and id_ed25519.pub of the first relay into /var/lib/tether
sudo ADMIN_PUB_KEY=<key> \
  RELAY_SERVERS='relay2.example.com|http://127.0.0.1:21121/readyz,relay.example.com|https://relay.example.com/readyz/relay' \
  ./install.sh relay2.example.com
```

**Docker Compose** (`server/docker-compose.yml`) starts only `hbbs` and `hbbr`: enough for stock RustDesk
clients, not for Tether. The containers run as uid 65532. When you update one of before 0.5, run
`sudo chown -R 65532:65532 data && sudo chmod 0700 data` first, or both restart in a loop.

## Port 80

Some networks let port 80 out but not 443. Tether apps try TLS on port 80 beside 443, so such a network
works when the relay answers TLS there. A new relay does not: its port 80 redirects browsers to https.
To switch it on:

```bash
sudo TLS_PORT_80=on ./install.sh relay.example.com
```

Port 80 then carries the same encrypted service as 443, with the same certificate, and a browser that
speaks plain HTTP there is still redirected. The choice is kept in `server.env`; `TLS_PORT_80=off` takes
it back. TCP 80 must be open in the cloud firewall.

A relay whose firewall already forwards 80 to 443 has the same effect and needs nothing. Do not use both.

## Building clients for this relay

```bash
TETHER_SERVER=relay.example.com \
TETHER_PUB_KEY=<server public key> \
TETHER_ADMIN_PUB_KEY=<admin public key from Tether Manage> \
TETHER_UPDATER_PUB_KEY=<updater public key from Tether Manage> \
npx tauri build --bundles nsis           # apps/desktop (technician installer)
# apps/quick: same env, `npx tauri build` -> TetherQS.exe (portable, no installer)
```

A technician app for a second organisation that must install beside this one on the same PC is
built with `TETHER_INSTANCE` and the `--config` of `scripts/instance-config.sh`
([several-organisations.md](several-organisations.md#two-organisations-on-one-pc)).

Release builds refuse to compile without the four values. For builds on GitHub store them as secrets
of your repository. After a server key rotation (phase 2 of [key-rotation.md](key-rotation.md)) set
`TETHER_PUB_KEY` to the new key wherever you build, so new installs start with it; installed clients
follow the signed key list and need no reinstall. Publish the artifacts with Tether Manage (Releases);
see [updates.md](updates.md).

## Updating a relay

Unpack the new relay download on the server and run its `install.sh <name>` again: it keeps settings,
keys and data, and restarts the services. That includes the front end on 443, so relayed Tether sessions are cut at once and
reconnect: do it at a quiet time ([relay-ha.md](relay-ha.md)). The up to 300 s for running
sessions (`DRAIN_TIMEOUT`) help only stock RustDesk clients on port 21117. With several relays one at a time. The order of relay, Tether Manage and apps:
[updates.md](updates.md#mixed-versions-and-the-order-of-updates).

From a PC with the sources there is also a script that checks more. It expects your own build as
`dist/linux-relay`, made with `scripts/build-relay.sh` and tested with `scripts/test-relay.sh`;
`dist/SHA256SUMS` lists it. `scripts/deploy-relay-update.sh` rolls it out to
**one** relay per run. Take the backup relay first, check it, then run it for the primary:

```bash
# Git Bash, in the repository
HBBR=1 bash scripts/deploy-relay-update.sh <user>@<backup relay> ~/.ssh/<key>
```

Without `HBBR=1` it stops when the bundle's hbbr differs from the installed one, so a relay is never
left half updated without notice. With it hbbr restarts too: open relayed sessions get up to 300 s to
end (`DRAIN_TIMEOUT`). The front end restarts last on every run, and sessions still open through it reconnect.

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

1. Update the relays, then Tether Manage, then the apps, each to 0.7.2 or newer.
2. Leave it on `count` for at least four weeks after most devices run 0.7.2. Look at the devices with
   `result=unproven`, first those with `client=old`: an app before 0.7.2 that is refused takes a new ID
   without a message. Clear up the causes: two Windows users who run Tether without unattended access
   on one PC, unattended access that was removed or that another account installed after a user had Tether open
   ([mass-deployment.md](mass-deployment.md#windows)), PCs that are reset to an image at every start.
   `client=quick` can be ignored. The same causes stop technicians from 1.0 at computers they know, with `count` and with
   `enforce` ([encryption.md](encryption.md#a-known-computer-with-another-key-10)). With `enforce` a changed key nearly always follows
   an approval, so switch before most technicians have 1.0 if you can.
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
| `/var/lib/tether-api`: policy, server key list, team document, access list (1.0), device status, revoked tokens, custom apps, allowed device keys, diagnostics, session and team audit logs, release indexes (not the open invitation links: withdrawn ones must not come back) | Monitored devices enrol again, revoked tokens work again, no technician is admitted until the team document is published, computers that do not have the access list yet get none until it is published again |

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
key, settings and data, and leaves the releases. `/etc/tether` comes back as it was: if
[Tether Manage as a service](manage-service.md) was added after that backup, run its installer again with its settings.
If it was there already, its page and certificate are back, its accounts are not: restore
[its own backup](manage-service.md#backup) as well. The relay is down until `install.sh` has run. If a service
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
  hbbs at start; the health port listens on IPv4 only). Where tether-api and hbbs run on the same
  server, the defaults work and nothing is set. Where tether-api runs elsewhere (for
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
