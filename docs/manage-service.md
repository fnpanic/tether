# Tether Manage as a service

From 0.8.0 Tether Manage can also run on a small Linux server of your own. Several people open the same pages in a
browser and sign in, each with their own name, roles and drafts. The program on your PC stays the default and works
without the service. Everything the pages do is described in [management.md](management.md).

Status: new in 0.8.0. The program, installed with its installer behind Caddy and with two relays, is tested with several people
in a browser, on Debian 12 and Oracle Linux 9 with their own systemd, but under WSL (Linux 6.18, without SELinux), not yet on a
server in use.

## What it can and cannot do

**The service holds no signing keys.** The admin key and the updater key stay in the vault on a key holder's PC.
In the browser people read, handle diagnostics tickets and prepare changes. A key holder opens Tether Manage on the PC, checks
the change, signs and publishes. Have at least two key holders: every publish, and every stop of a rollout, needs one.

**The service never asks for the passphrase of your keys or for a key file.** A page that does is not Tether Manage.

| | Tether Manage on the PC (default) | Service |
| --- | --- | --- |
| Keys, signing, publishing, stopping a rollout, key rotation, custom apps, download page, CDN, cleaning up releases | Yes | No |
| [Who may connect to which computer](management.md#who-may-connect-to-which-computer) (1.0) | Yes | Shown only |
| Reading, diagnostics tickets, proposals for policy, team and releases ([Proposals](management.md#proposals)) | Yes | Yes, by role |
| People | One at a time | Several at once, at most 20 |
| Sign-in | Passphrase, or Microsoft Entra ID | A local account: password and a code from an authenticator app. Not Entra yet |
| List of relays | In the app | A file on the server |
| When the service is down | Works | – |

There is one instance. If it stops, key holders and everybody with Tether Manage on the PC go on as before.

## What you need

| | |
| --- | --- |
| Server | A small Linux VM of its own with systemd, x86_64, 1 GB of memory. The service itself takes at most 512 MB; measured were about 12 MB with one person signed in and 40 MB with five, and up to 64 MB more for a moment while a password is checked. It can stand beside a relay ([below](#beside-a-relay)), but an own server is better: a relay is reachable from the internet, and both would share the memory |
| Kernel | **Linux 6.2 or newer** (`uname -r`) with Landlock: Debian 13, Ubuntu 24.04. There the people who are signed in are kept out of each other's files. The service also runs on an older one, such as 6.1 of Debian 12 or 5.15 of Ubuntu 22.04, but every page then warns: a harmful support file could empty files of other people or the log. Without Landlock only their memory is separated |
| Name | A name of its own, for example `manage.example.com`. Never the name of a relay |
| Network | Reachable **only from your office network or VPN**. The server itself must reach every relay on TCP 443 |
| Internet access | The installer needs `curl` and downloads the web server Caddy from github.com (`HTTPS_PROXY` counts for that too). Without it: put the `caddy` program of the version named in `caddy/get-caddy.sh` at `/usr/local/bin/caddy` first, executable. A server that has a web server already needs no download |
| Certificate | For a name only your own network knows: certificate and key from your organisation's authority. For a public name one is requested from Let's Encrypt, which must then reach TCP 443 from the internet; the page still opens only for the networks you name |
| Relays and Tether Manage | **Every relay and every copy of Tether Manage on 0.8.0** before the first account gets a role ([why](management.md#tether-manage-roles-of-a-key-entry)) |
| Team document | A signed one ([Team](management.md#team)). With **Sign-in only** switched on, only accounts entered as a service entry work: use at most one, for emergencies |

## Installing

1. Set up the VM, give it a fixed address and put its name into your DNS. In the firewall of your provider or network allow TCP 443
   from your office network and VPN only. With a Let's Encrypt certificate 443 must be open to everybody there; the
   web server then refuses everybody outside `MANAGE_ALLOW`.
2. Copy `tether-manage-server-<version>-linux-x86_64.tar.gz` to it. It is among the files of a release
   ([ci.md](ci.md#a-release-build)); your own build: `scripts/build-manage-service.sh <folder> <file.tar.gz>` on Linux.
   Compare its SHA-256 with `SHA256SUMS`.
3. Unpack and install:

   ```bash
   tar -xzf tether-manage-server-<version>-linux-x86_64.tar.gz && cd tether-manage-server
   sudo PUBLIC_URL=https://manage.example.com \
     RELAYS=https://relay.example.com,https://relay2.example.com \
     ADMIN_PUB_KEY=<admin public key: Tether Manage, Keys> \
     MANAGE_ALLOW="10.20.0.0/16 192.168.5.0/24" \
     MANAGE_TLS_CERT=/root/manage.crt MANAGE_TLS_KEY=/root/manage.key \
     ./manage/install.sh
   ```

   Leave the two `MANAGE_TLS_…` out for a certificate from Let's Encrypt. The certificate file holds the whole chain.
4. Read what the installer says at the end. It ends without an error only when the page answers over HTTPS; otherwise it
   names what is missing. Run it again after you fixed it: it needs only settings that change.
5. Keep the **public key of the service's log**, which it prints, outside this server. You need it to
   [check the log](#the-log).
6. Try it from a computer outside your network: the page must not open.

Nothing has a default that points anywhere: without the relays, the admin public key, the address and `MANAGE_ALLOW` the
installer changes nothing and explains what each one is.

### Who may open the page (MANAGE_ALLOW)

The web server compares the address it sees with this list of networks and addresses. Everybody else gets a short
refusal instead of the sign-in page. If people reach the server through a router or load balancer that hides their address, the web server
sees that one's address: then limit access there.

`MANAGE_ALLOW=all` opens the page to the whole internet, where anybody can try passwords. The installer
then ends with a warning each time. Do not do that with local accounts.

### Settings

`/etc/tether/manage.env`, readable by root only. A setting given to the installer replaces its own line, the rest stays.
After a change by hand run `sudo ./manage/install.sh` again: it checks the settings and restarts what still runs with
the old ones. A restart signs everybody out, and drafts stay. The settings before the last run that changed them are in
`manage.env.previous`.

| Setting | |
| --- | --- |
| `PUBLIC_URL` | The address people open, `https://` and the name |
| `RELAYS` | Every relay, comma-separated. The service uses only these |
| `ADMIN_PUB_KEY` | What it checks policies, team documents and releases of the relays with. Comma-separated during a [change of the admin key](management.md#changing-the-admin-key) |
| `MANAGE_ALLOW` | [Above](#who-may-open-the-page-manage_allow) |
| `MANAGE_TLS_CERT`, `MANAGE_TLS_KEY` | Your own certificate. The installer copies both for the web server: **run it again after each renewal**. It warns when less than 30 days are left |
| `AUDIT_DAYS`, `AUDIT_MB` | How long (90) and how large (512) the service's log may be |
| `HTTPS_PROXY` | When the server reaches the relays only through a proxy. If it needs a password, write it into the file and not into the command |
| `TRUSTED_PROXY`, `LISTEN` | Only for a web server on another machine: its address, and the address the service listens on for it. That way is not encrypted by the service. Otherwise it listens on `127.0.0.1:21130` |

| Installed | Where |
| --- | --- |
| Services | `tether-manage`, `tether-https` (Caddy), `tether-manage-backup.timer` |
| Data | `/var/lib/tether-manage`: accounts, drafts, the log and its key |
| Web server | `/etc/tether/sites.d/manage.caddy`, your certificate in `/etc/tether/tls/` |

`sudo systemctl status tether-manage` and `sudo journalctl -u tether-manage` show how it is doing. `/healthz` answers `ok`
for your monitoring, to addresses in `MANAGE_ALLOW`.

### Your own web server, nginx

If another program already holds port 443, or the relay here uses nginx, the installer sets up the service and leaves
the web server to you: `manage/site.nginx.conf` and `manage/site.caddy` are samples. **Your web server then decides who may open the
page**; the installer cannot check it. It must overwrite `X-Forwarded-For` and `X-Real-IP` as the samples do.

Beside a relay that uses nginx, give the installer `MANAGE_TLS_CERT` and `MANAGE_TLS_KEY` all the same: it checks them
and puts them into `/etc/tether/tls/`, readable for the relay's nginx, which does not run as root. The sample names these files. Load the
site, and each renewed certificate, with `sudo systemctl reload tether-https`: it checks everything first and leaves the relay
running when something is wrong. Any other web server gets the certificate through its own settings.

### Beside a relay

Run the same command on the relay's server. The relay must be on 0.8.0, and the page needs a name of its own. The relay's
Caddy serves both. The installer restarts it when the page's settings changed, and relayed sessions then reconnect, so
choose a quiet time. The relay's own `install.sh` and backup work as before. A backup of the relay contains the page's
site, `manage.env`, and the certificate with its key, but not the accounts: [back up both](#backup).

## Accounts

1. On the server: `sudo /usr/local/bin/tether-manage-server user add anna` (small letters, digits, dots, dashes, underscores; at most 32). It
   prints a link that works once, for 24 hours. Give it to Anna in person or over a safe channel.
2. Anna opens it, sets a password (at least 14 characters), scans the QR code with an authenticator app and types the code the app
   shows. The page then shows her **public key and its fingerprint**.
3. A key holder compares the fingerprint with Anna by phone or in person, not through the way the key came. Then, in Tether Manage on
   the PC, **Team**, **Add key entry**: the public key, her name and her
   [Tether Manage roles](management.md#tether-manage-roles-of-a-key-entry). **Sign and publish…**, until every relay has it.

Until step 3 the account can do nothing: its sign-in only shows the fingerprint again. Give **Operator** and **Key holder** sparingly: an entry works until it is removed.

| Command | |
| --- | --- |
| `sudo /usr/local/bin/tether-manage-server user list` | The accounts, with the fingerprint of each key |
| `sudo /usr/local/bin/tether-manage-server user reset anna` | Password or phone lost: ends her session and makes a new link and a **new key**, which a key holder must approve again. Remove the old entry in the same step |
| `sudo /usr/local/bin/tether-manage-server user remove anna` | Ends her session and deletes the account here |

**Somebody leaves:** remove the entry on the Team page and publish; that ends all access at the relays, and here within
a minute. Then `user remove`. The other steps: [technician-leaves.md](technician-leaves.md).

These commands have their full path because `sudo` on RHEL, Rocky and AlmaLinux does not look into `/usr/local/bin`.

A session ends after 15 minutes without keyboard or mouse, after 10 hours, when no relay has answered for 10 minutes, and when the
service restarts. The page says so about two minutes before the first two, and names the reason when it asks for the new sign-in.

| Limit | |
| --- | --- |
| Sign-ins | 5 a minute for one account and 20 a minute from one address, right or wrong ones; then wait a minute. Nobody is locked out for good |
| Reading the logs (Team activity, Sessions, the monthly report) | One person at a time; the page of the next one waits and says so |
| Deleting diagnostics tickets | 20 in ten minutes for one person |
| Changes, exports and opened support files | 300 in an hour for one person, so that nobody pushes older days out of the log. Saved drafts do not count |
| Waiting proposals | At most 3 of each kind (policy, team, release) for one person and 10 of each kind altogether |
| Drafts of somebody who has not signed in for 90 days | Removed; the log says so |

## The log

The relays record what each person did there, as for Tether Manage on the PC
([Team activity](management.md#team-activity)); the address shown is the one of the service. The service adds its own log: sign-ins and refused
ones, accounts, saved drafts, changes before they are sent and again with what the relays said (`207`: only some took it), support files
opened and downloaded, exports, and who read device lists and logs, with the person and the browser's address. The person is
the name of the team document with the account, `Anna Berger (anna)`; the id of their key is in the CSV and shows when the mouse
is over the name. After 20 refused sign-ins from one address in an hour the others are one line with their number. It holds no
passwords, codes, notes or file contents. It is personal data of your staff. **Team activity** in the browser shows it as
**This service**, Tether Manage on the PC does not.

If the log cannot be written, sign-ins and changes are refused and every page says so; reading goes on. Free some space on the
disk or raise `AUDIT_MB`. Whole days older than `AUDIT_DAYS`, and the oldest ones when the log reaches `AUDIT_MB`, are removed; the
system journal names the day and which of the two it was (`team-audit: 2026-12-01 removed (older than AUDIT_DAYS)`).
**Team activity** says so without an alarm when the lines a person checked last were removed for their age. Days removed because of
`AUDIT_MB` do raise its alarm ("no longer continues"): compare with the system journal.

Each line carries the hash of the line before. At each sign-in and sign-out, and every hour while somebody is signed in, the service
stores a signed fingerprint of the newest line on the relays. To check the log on **another** Linux computer:

1. In Tether Manage on the PC open **Team activity**, choose **Last 90 days**, enter `service-log` as the event, and **Export
   CSV…**.
2. On the **same day**, after that, copy the folder `/var/lib/tether-manage/audit` (as root). With an older CSV or copy the check can
   report days that were removed in time as missing.
3. ```bash
   tether-manage-server audit-check ./audit --key <public key of the log> --heads tether-team-activity.csv
   ```

   When `AUDIT_DAYS` is not 90, add `--days <AUDIT_DAYS>`. It ends without an error when no line up to the newest fingerprint was
   changed, removed or inserted, and says how many lines came after it.

`sudo /usr/local/bin/tether-manage-server log-key` shows the public key again; for a check after a break-in use the one you
kept elsewhere. The lines also go to the system journal. Forward that to a separate log server if you have one: lines after the last fingerprint
on the relays can otherwise be removed without a trace.

## Updating

Order: **every relay, every copy of Tether Manage on a PC, then the service**, then the apps
([updates.md](updates.md#mixed-versions-and-the-order-of-updates)). It does not update itself.

Unpack the new download (`tar -xzf tether-manage-server-<version>-linux-x86_64.tar.gz`) and run `sudo ./manage/install.sh` in its
folder. It makes a backup first, keeps settings and data, and keeps
the program before as `/usr/local/bin/tether-manage-server.previous`. Everybody signs in again.

Going back to it:

```bash
sudo install -m 0755 /usr/local/bin/tether-manage-server.previous /usr/local/bin/tether-manage-server
sudo systemctl restart tether-manage
```

## Backup

Once a day, 14 are kept, in `/var/backups/tether-manage` (root only). When space is short the oldest go first, down to two; if that
is not enough, the backup fails and says so. 512 MB stay free, beside a relay 2 GB. By hand: `sudo /usr/local/bin/tether-manage-backup backup`. An archive holds
`/var/lib/tether-manage` and `manage.env`, not your certificate.

**It contains the sealed keys of the accounts and the key of the log.** Whoever has it can try passwords on it
undisturbed, and the authenticator code does not help there. Encrypt it before it leaves the server, for example with `gpg` as for a
[relay backup](deployment.md#backup-and-restore). No admin or updater key is in it.

Restoring, also on a new server: unpack the download, then

```bash
sudo ./manage/backup.sh restore <archive>     # --replace-live on a server that already has the service
sudo ./manage/install.sh
```

`MANAGE_TLS_CERT` and its key must be there again. After a restore the log is older than its last fingerprint on the relays. That
is right, and `audit-check` reports it; write down when and why you restored. Accounts removed since the backup are back, but not their entries in
the team document.

Without a backup you lose no signing key: install again, add the accounts and approve their new keys.

## Removing it

1. On the Team page remove the entries of the accounts and publish to every relay. Their keys are worth nothing after that.
2. Keep a copy of `/var/lib/tether-manage/audit` if you have to keep the log.
3. On the server:

   ```bash
   sudo systemctl disable --now tether-manage tether-manage-backup.timer
   sudo rm -f /etc/tether/sites.d/manage.caddy /etc/tether/sites.d/manage.conf
   sudo rm -f /etc/tether/tls/manage.crt /etc/tether/tls/manage.key /etc/tether/manage.env*
   sudo rm -f /etc/systemd/system/tether-manage.service /etc/systemd/system/tether-manage-backup.*
   sudo systemctl daemon-reload
   sudo rm -f /usr/local/bin/tether-manage-server* /usr/local/bin/tether-manage-backup
   sudo rm -rf /var/lib/tether-manage /var/lib/tether-manage-installed /var/backups/tether-manage
   sudo userdel tether-manage
   ```

   **Beside a relay** then run `sudo systemctl restart tether-https`, at a quiet time (relayed sessions reconnect), and leave the
   rest: it is the relay's. **On a server of its own** run `sudo systemctl disable --now tether-https` and remove `/etc/tether`, `/usr/local/bin/caddy`, `/var/lib/tether-https`,
   `/etc/systemd/system/tether-https.service`, the user `tether-https` and the firewall rule for TCP 443.
4. With another web server take the site out of it and load its settings again. Remove the name from the DNS, and delete copies of
   the backup elsewhere.

## After a break-in

Somebody who controls the server can act as the people who are signed in, within their roles: read device lists, session logs
and support files, delete tickets, remove devices, store false proposals and show false pages. Passwords typed meanwhile are
lost too. They cannot sign or publish anything, and your two keys were never there.

1. Take the server off the network. Do not delete it.
2. From Tether Manage on the PC publish a team document without **any** entry that has Tether Manage roles, to
   every relay.
3. Remove all waiting proposals (Policy, Team, Releases). Sign nothing that was prepared on the service.
4. Look at **Team activity** for what was done at the relays, and check a copy of the service's log with `audit-check`. New
   lines can be false or missing from the moment of the break-in.
5. Look at the devices, open tickets and enrolment tokens that an Operator could change.
6. Install a **new** server, do not restore the backup, add the accounts and approve the new keys. Everybody takes a new password.

The apps need no new build.

The people who administer the server can do all of this as well: the service gives no protection against them. What protects
your devices is the key holder who looks at each change before signing it.
