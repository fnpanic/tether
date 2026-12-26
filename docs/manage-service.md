# Tether Manage as a service

From 0.8.0 Tether Manage can also run on a small Linux server of your own. Several people open the same pages in a
browser and sign in, each with their own name, roles and drafts. The program on your PC stays the default and works
without the service. Everything the pages do is described in [management.md](management.md).

Status: new in 0.8.0. The installer, updates and backup are tested on an emulated server (stand-ins for systemd and
the user accounts), not yet on a real one.

## What it can and cannot do

**The service holds no signing keys.** The admin key and the updater key stay in the vault on a key holder's PC.
In the browser people read, handle diagnostics tickets and prepare changes. A key holder opens Tether Manage on the PC, checks
the change, signs and publishes. Have at least two key holders: every publish, and every stop of a rollout, needs one.

**The service never asks for the passphrase of your keys or for a key file.** A page that does is not Tether Manage.

| | Tether Manage on the PC (default) | Service |
| --- | --- | --- |
| Keys, signing, publishing, stopping a rollout, key rotation, custom apps, download page, CDN, cleaning up releases | Yes | No |
| Reading, diagnostics tickets, proposals for policy, team and releases ([Proposals](management.md#proposals)) | Yes | Yes, by role |
| People | One at a time | Several at once, at most 20 |
| Sign-in | Passphrase, or Microsoft Entra ID | A local account: password and a code from an authenticator app. Not Entra yet |
| List of relays | In the app | A file on the server |
| When the service is down | Works | – |

There is one instance. If it stops, key holders and everybody with Tether Manage on the PC go on as before.

## What you need

| | |
| --- | --- |
| Server | A small Linux VM of its own with systemd, x86_64, 1 GB of memory. The service itself takes at most 512 MB. It can stand beside a relay ([below](#beside-a-relay)), but an own server is better: a relay is reachable from the internet, and both would share the memory |
| Kernel | One with Landlock keeps the people who are signed in out of each other's files (Debian 12, Ubuntu 22.04 and newer). Without it the service runs, says so on its pages and in its log, and only their memory is separated |
| Name | A name of its own, for example `manage.example.com`. Never the name of a relay |
| Network | Reachable **only from your office network or VPN**. The server itself must reach every relay on TCP 443 |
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
   tar -xzf tether-manage-server-*.tar.gz && cd tether-manage-server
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

1. On the server: `sudo tether-manage-server user add anna`. It prints a link that works once, for 24 hours. Send it to Anna.
2. Anna opens it, sets a password (at least 14 characters) and scans the code with an authenticator app. The page then
   shows her **public key and its fingerprint**.
3. A key holder compares the fingerprint with Anna by phone or in person, not through the way the key came. Then, in Tether Manage on
   the PC, **Team**, **Add key entry**: the public key, her name and her
   [Tether Manage roles](management.md#tether-manage-roles-of-a-key-entry). **Sign and publish…**, until every relay has it.

Until step 3 the account can do nothing. Give **Operator** and **Key holder** sparingly: an entry works until it is removed.

| Command | |
| --- | --- |
| `sudo tether-manage-server user list` | The accounts |
| `sudo tether-manage-server user reset anna` | Password or phone lost: a new link and a **new key**, which a key holder must approve again. Remove the old entry in the same step |
| `sudo tether-manage-server user remove anna` | Deletes the account here |

**Somebody leaves:** remove the entry on the Team page and publish; that ends all access at the relays. Then
`user remove`. The other steps: [technician-leaves.md](technician-leaves.md).

A session ends after 15 minutes without keyboard or mouse, after 10 hours, and when the service restarts. After a few wrong passwords
an account or address has to wait a minute; nobody is locked out for good.

## The log

The relays record what each person did there, as for Tether Manage on the PC
([Team activity](management.md#team-activity)); the address shown is the one of the service. The service adds its own log: sign-ins and refused
ones, accounts, drafts, changes before and after they are sent, support files opened, exports, with the person and the
browser's address. It holds no passwords, codes or file contents. It is personal data of your staff.

If the log cannot be written, sign-ins and changes are refused and every page says so; reading goes on. Free some space on the
disk or raise `AUDIT_MB`.

Each line carries the hash of the line before, and the service regularly stores a signed fingerprint of the newest line on
the relays. To check it on **another** computer, copy `/var/lib/tether-manage/audit` there and save the CSV from
**Team activity**, **Export CSV…** in Tether Manage on the PC:

```bash
tether-manage-server audit-check ./audit --key <public key of the log> --heads team-activity.csv
```

`sudo tether-manage-server log-key` shows the public key again; for a check after a break-in use the one you
kept elsewhere. The lines also go to the system journal. Forward that to a separate log server if you have one: lines after the last fingerprint
on the relays can otherwise be removed without a trace.

## Updating

Order: **every relay, every copy of Tether Manage on a PC, then the service**, then the apps
([updates.md](updates.md#mixed-versions-and-the-order-of-updates)). It does not update itself.

Unpack the new download and run `sudo ./manage/install.sh`. It makes a backup first, keeps settings and data, and keeps
the program before as `/usr/local/bin/tether-manage-server.previous`. Everybody signs in again.

Going back to it:

```bash
sudo install -m 0755 /usr/local/bin/tether-manage-server.previous /usr/local/bin/tether-manage-server
sudo systemctl restart tether-manage
```

## Backup

Once a day, 14 are kept, in `/var/backups/tether-manage` (root only). When space is short the oldest go first, down to two; if that
is not enough, the backup fails and says so. 512 MB stay free, beside a relay 2 GB. By hand: `sudo tether-manage-backup backup`. An archive holds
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
is right; write down when and why you restored. Accounts removed since the backup are back, but not their entries in
the team document.

Without a backup you lose no signing key: install again, add the accounts and approve their new keys.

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
