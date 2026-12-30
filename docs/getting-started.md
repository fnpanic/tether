# Getting started: your own Tether deployment

From nothing to a first session. You need a Linux server (x86_64, systemd) with a public DNS name and TCP 443 (and
80) open, and a Windows PC to build on, or a GitHub account that builds for you
([without a build PC](#without-a-build-pc)). Plan an afternoon: most of it is the first build.

Only want to see the interface? Open the [browser demo](https://fnpanic.github.io/tether/demo/)
(sample data, connects to nothing).

> This page puts the steps from the other documents in order. The single steps are in daily use;
> the whole path on a fresh server and a fresh PC has not been
> walked by someone new yet. If a step stops you, please say so in the
> [discussions](https://github.com/fnpanic/tether/discussions).

## What the apps run on

Windows 10 or Server 2016 and newer, x64 (ARM64 through emulation, untested), and macOS 11 and newer.
TetherQS needs the WebView2 runtime: Windows 11 and current Windows 10 have it, Server and LTSC editions
often do not. The setup of the technician app gets it when it is missing.

## The four values

Every app is built with four values compiled in. They decide which relay it talks to and whose
signatures it accepts.

| Value | What it is | Where it comes from |
| --- | --- | --- |
| `TETHER_SERVER` | Your relay's DNS name | You choose it |
| `TETHER_ADMIN_PUB_KEY` | Admin public key (signs policies and admin requests) | Tether Manage, step 2 |
| `TETHER_UPDATER_PUB_KEY` | Update signing public key | Tether Manage, step 2 |
| `TETHER_PUB_KEY` | The relay's server public key | The relay, step 3 |

A fifth value is optional: `TETHER_INSTANCE` (for example `north`) builds a technician app that
installs beside another organisation's on the same PC. It needs a `--config` from
`scripts/instance-config.sh` as well; see
[several-organisations.md](several-organisations.md#two-organisations-on-one-pc). Leave it unset
for a single organisation.

Tether can also install a health monitoring agent of your own when it is built with
`TETHER_HEALTH_AGENT=1`; leave it unset otherwise ([health.md](health.md#the-build-switch)).

## 1. Get the sources and the build tools

Windows: Rust (MSVC), Node 22+, LLVM (`LIBCLANG_PATH`), VS Build Tools, vcpkg (`VCPKG_ROOT`).
Run in Git Bash:

```bash
git clone https://github.com/fnpanic/tether && cd tether
scripts/bootstrap.sh
cd vendor/rustdesk && VCPKG_DEFAULT_HOST_TRIPLET=x64-windows-static \
  $VCPKG_ROOT/vcpkg install --triplet x64-windows-static --x-install-root=$VCPKG_ROOT/installed
cd ../..
```

## 2. Build Tether Manage and create your keys

Tether Manage builds without the four values. A release build on GitHub contains it too
([without a build PC](#without-a-build-pc)): then skip this command.

```bash
cd apps/manage && npm ci && npx tauri build
```

Start it, choose **Create keys** and set a passphrase. Then **Keys → Export backup…** and store
the backup and the passphrase in two separate places: without them you cannot publish policies or
updates to installed apps any more ([management.md](management.md#first-run-keys-and-passphrase)). The backup holds only the
keys; [what else to copy](management.md#data-folder).
The **Keys** page shows the admin public key and the update signing public key.

## 3. Install the relay

A relay is three services (`hbbs` for IDs, `hbbr` for relayed sessions, `tether-api` for
policies, updates and the device list) behind an HTTPS front end on port 443. `server/install.sh`
sets all of it up with systemd, including the certificate (Caddy).

**Without a compiler:** take `tether-server-<version>-linux-x86_64.tar.gz` from a release build
([without a build PC](#without-a-build-pc)). It is the same for every organisation: your name and keys are
settings of the relay. On the server:

```bash
tar -xzf tether-server-*-linux-x86_64.tar.gz && cd tether-server
sudo ADMIN_PUB_KEY=<admin public key from step 2> ./install.sh relay.example.com
sudo cat /var/lib/tether/id_ed25519.pub           # TETHER_PUB_KEY
```

**Or build it** on a Linux machine, x86_64 only, with Node 18 or newer. On Ubuntu 24.04 (the `nodejs` package
of 22.04 is too old: leave it out there and take Node 22 from https://nodejs.org):

```bash
sudo apt-get install -y git curl rsync build-essential musl-tools nodejs   # and Rust from https://rustup.rs
rustup target add x86_64-unknown-linux-musl
git clone https://github.com/fnpanic/tether && cd tether
scripts/bootstrap.sh
bash scripts/build-relay.sh ~/relay                    # hbbs, hbbr and tether-api
bash scripts/package-relay.sh ~/relay tether-server.tar.gz   # the same archive as the download
```

Copy the archive to the server and install it as above.

The relay must know the admin public key, or it refuses what Tether Manage sends. Details,
several relays and Kubernetes: [deployment.md](deployment.md), [relay-ha.md](relay-ha.md),
[kubernetes.md](kubernetes.md).

`server/docker-compose.yml` starts only `hbbs` and `hbbr`, without `tether-api` and the front
end on 443. That is enough for stock RustDesk clients, not for a Tether deployment.

In Tether Manage, add the relay under **Status and relays** and save the list (Tether Manage contacts
no server before that). Its row should
say "Admin key accepted".

## 4. Build the apps

```bash
export TETHER_SERVER=relay.example.com
export TETHER_PUB_KEY=<from step 3>
export TETHER_ADMIN_PUB_KEY=<from step 2>
export TETHER_UPDATER_PUB_KEY=<from step 2>
cd apps/desktop && npm ci && npx tauri build --bundles nsis   # Tether_<version>_x64-setup.exe
cd ../quick && npm ci && npx tauri build                       # TetherQS.exe (portable)
```

macOS: `bash scripts/build-macos.sh` on a Mac ([macos.md](macos.md)).

The apps and the download page link to the source code at the commit they were built from (the AGPL
asks for this). If you changed the code, set `TETHER_SOURCE_URL=https://…` to your own public
repository before you build and push the commit there. `TETHER_SOURCE_COMMIT` names the commit when
you build from a copy without git; without either the link goes to the repository.

### Without a build PC

GitHub Actions in a fork builds everything, in this order. Tether Manage comes first, because two of
the four values are made with it. You still need a Windows PC to run it.

1. Fork the repository on GitHub and enable the workflows on the fork's **Actions** tab.
2. **Actions → desktop → Run workflow.** This first run ends red: the jobs that build the apps stop
   at once with "TETHER_SERVER is missing". The jobs `manage` and `relay` still pass. Open the run and
   download the artifacts `tether-manage` and `tether-relay` when they are there.
3. Start the `tether-manage.exe` in it, create your keys and export the backup, as in
   [step 2](#2-build-tether-manage-and-create-your-keys).
4. The artifact `tether-relay` of the same run holds the relay with its installer. Copy the `.tar.gz` in it
   to your server and install:

   ```bash
   tar -xzf tether-server.tar.gz && cd tether-server
   sudo ADMIN_PUB_KEY=<admin public key> ./install.sh relay.example.com
   sudo cat /var/lib/tether/id_ed25519.pub           # TETHER_PUB_KEY
   ```

   Then add the relay in Tether Manage, as in [step 3](#3-install-the-relay).
5. In the fork, **Settings → Secrets and variables → Actions → New repository secret**: store the four
   values under their names in the table above.
6. Run `desktop` again on the same branch. The artifact `tether-release` holds the Windows setup, `TetherQS`
   for Windows and Mac, the Mac app, Tether Manage, the relay and `SHA256SUMS`. Use this Tether Manage from now
   on: it is built with your admin key and reads the keys and settings of the first one.
   How to check the files: [updates.md](updates.md#building-a-release-on-github).

The files are not signed with a certificate. What that means for Macs:
[macos.md](macos.md#builds-from-github). The source link in the apps names your fork and the commit.

## 5. First session

Install Tether on two PCs (or, to test on one PC, start the same Tether a second time with the
development profile `TETHER_PROFILE=b`, which gives it a second ID and settings folder; this is not
an instance build for a second organisation,
[several-organisations.md](several-organisations.md#two-organisations-on-one-pc)). Both
should show **Ready**. Enter the other device's ID, then its one-time password or accept the
request on its screen.

If it stays offline: **Settings → Diagnostics → Test connection**, then
[troubleshooting.md](troubleshooting.md).

### Two monitors

A remote computer with several monitors shows one in the session window; the numbers in the toolbar switch. The
button after them shows another monitor in a **second window**, on another monitor of your own if you have one. Both
are live and take mouse and keyboard, and both belong to the one session: one password, one Accept, one entry in the
log. The customer is not told separately, as with switching.

- Closing the second window ends only its picture. Closing the first one ends the session and both windows. File transfer and
  terminal windows opened from it stay.
- Toolbar, chat, recording and questions stay in the first window. While that has no connection, the second is dark.
- With three or more monitors the second window has the numbers too. More than two at once are not possible.
- Keys go to whatever has the focus on the remote computer, whichever of the two windows is in front.
- After a lost connection both come back. If a monitor is unplugged, the second window closes; when
  it was the first window's, that one shows the first monitor that is left.
- Only the technician needs Tether 1.0; the remote computer only a RustDesk core from 1.2.4 on, which every Tether has.
  Two moving pictures need about twice the bandwidth, see
  [performance.md](performance.md#two-monitors-at-once-100).

Tether is in German when the system's language is German, and in English otherwise. **Settings →
Appearance → Language** sets one of the two for this user (System, Deutsch, English): the main
window changes at once, session windows that are already open keep their language. Logs, the command
line, exported files and Tether Manage are in English. Texts your organisation writes itself are not
translated, and details from the system or an unknown server answer are shown as they come. The texts are in
`apps/desktop/src/lib/lang.ts`; the `core.` ones repeat sentences of the Rust code word for word,
and `cargo test` fails when one no longer matches. The variable `TETHER_LANG=de` or `en` overrides
both the setting and the system language (for tests).

## 6. Hand it to your users

- Sign the Windows files, or Windows and browsers will warn about them
  ([code-signing.md](code-signing.md)).
- Publish the builds and a download page with Tether Manage ([updates.md](updates.md),
  [management.md](management.md#download-page)).
- Set a policy before many devices are out ([policy.md](policy.md)).
- Install it on many computers with your deployment tool: [mass-deployment.md](mass-deployment.md).
