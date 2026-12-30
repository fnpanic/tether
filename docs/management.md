# Tether Manage — administration app

Tether Manage (`apps/manage`) is the desktop app an administrator uses to run a Tether deployment.
It holds the two signing keys and talks to the relay API (`tether-api`, see [api.md](api.md)) with
signed requests. Each signature names the relay it is for (`Tether-Sig: v2 host=…`, see
[api.md](api.md)), and Tether Manage follows no HTTP redirect: a relay that answers with one gets
the error "The server redirects to another address, which this app does not follow. Enter the
server's own https:// address." Nothing in it is needed by technicians or customers.

From 0.8.0 the same pages can also run as a service on a small Linux server, for several people in a browser. It holds no
keys, so signing and publishing stay with this app: [manage-service.md](manage-service.md).

**Update order (request signatures; the whole order:
[updates.md](updates.md#mixed-versions-and-the-order-of-updates)).** A relay accepts a v2 signature only for its own name, and
no app falls back to v1 by itself. So:

1. First every relay: the new tether-api with `RELAY_HOST` set to the host name(s) entered for it
   under Status and relays.
2. Then Tether Manage and the apps.
3. Last `TETHER_SIG_V1=off` on every relay.

A new Tether Manage in front of an old relay says "This relay runs an older tether-api that does
not know this app's request signatures. Update the relay first."; with a missing or different
`RELAY_HOST` it says "The relay does not know its own host name. Set RELAY_HOST on the relay to the
name entered under Status and relays." or "The relay knows itself under another host name. Enter
the relay's own name (its RELAY_HOST) under Status and relays." (`api.rs::explain`). A relay
without the relay update of release 0.7.0 refuses a policy that uses the health monitoring agent
features (`health.agent`, `health.enrol-grant`), and Manage then says "This relay runs an older tether-api that does not know
a feature of this policy. Update the relay first, then publish again."

| Screen | What it does |
| --- | --- |
| Status and relays | The relay list (every publish goes to all of them) with per-relay health; live policy vs draft |
| Policy | Edit the draft, compare it with the live policy on every relay, history |
| Devices | Every app that sent a heartbeat to any relay in the last 180 days; filters; group assignment |
| Sessions | The session audit log the hosts reported, and the [monthly report](#monthly-report) per customer |
| Team activity | What staff did on every relay: the team audit log, with chain checks |
| Team | The signed team document: staff sign-in, directory roles, deny list, key entries. The signed access list: who may connect to which computer |
| Releases | What each relay publishes vs the latest upload; sign and publish installers and `TetherQS.exe` |
| Download page | Generate and publish the page at `https://<relay>/` |
| Custom apps | Branded TetherQS downloads (name, logo, colour, settings) behind private, expiring links |
| Diagnostics | Open support tickets and read the diagnostics bundles users send |
| Keys | Public keys to deploy, server key rotation, key backup, passphrase |

A bar at the top of every screen shows the policy state, for example
**Draft has 3 changes · Live: serial 4 on 1/2 relays**, with one **Publish…** button (see
[Publish](#publish)), **Bring 1 relay up to date** when a relay serves an older policy, and a warning
badge when the policy names a relay that is not in the relay list. The live part is read from
every relay at unlock (10 s limit each). When no relay could be read it says **Live: could not
check (host: reason; …)**, never "nothing published yet"; while the last check failed or a relay
did not answer it, the check is asked again every 30 s until every relay answers (the refresh
button next to it asks at once). The Live policy tab and Status and relays say the same.

### Publishing pattern

Everything that goes to the relays (policy, releases, the download page, custom apps) is published
the same way:

1. **Review.** A sheet lists what will change and every configured relay, each checked with
   `GET /api/admin/status`. If a relay does not answer, Publish stays disabled until you tick
   "Publish to the others anyway".
2. **Publish** to every relay. With "Publish to the others anyway" ticked, the relays that did
   not answer the check are left out (nothing is written to them; a policy, a team document and a
   new release are still compared with what they serve, if they answer after all) and their result
   says **skipped (not reachable)**; this holds for policy, server keys, releases (both sheets and
   Publish to missing relays), the download page, custom apps and the team roster.
3. **Result per relay:** ✓ with what is live now, or the error. A relay that failed can be brought
   up to date later (policy: the bar's **Bring … up to date**; releases: **Publish to missing
   relays**).

## Sign-in and roles

Status: built and tested against test relays and a mock provider, not run end to end with a real
window or real relays ([what was checked](sign-in.md#what-was-checked)).

From 0.7.0, when the relays' team document has sign-in settings, staff can open Tether Manage with
their organisation's account instead of the keys: "Sign in with your organisation" on the unlock
screen ("Without the keys: what your Tether Manage role allows (read, operate, propose). Signing and
publishing stay with a key holder's keys."). The set-up in Microsoft Entra ID and in Tether:
[sign-in.md](sign-in.md). The person's **Tether Manage roles** come from the directory's app roles,
mapped in the team document ([Team](#team)): a role entry with `manage` set to `auditor`,
`operator`, `policy-editor`, `publisher` or `key-holder` gives that role and no team access in the
desktop app. From 0.8.0 a key entry can have these roles as well, without an identity provider
([Team](#tether-manage-roles-of-a-key-entry)).

**The keys stay with the key holders.** The admin and updater keys are in the vault on a key
holder's PC, as before; a sign-in never brings them to anyone else. Signed-in requests to the relays
are signed with a key Tether Manage makes for the run (in memory only) and name it (`kid`); the
relay takes them as that person's session and allows the admin routes of the person's roles
([api.md](api.md#tether-manage-sessions-on-admin-routes)). Everything that signs or publishes
(policy, team document, server keys, releases, the download page, custom apps) still needs the
admin key: a relay answers a session's attempt with `403` ("your Tether Manage role does not allow
this; signing and publishing need a key holder's Tether Manage with its keys unlocked") and records
it.

| | Auditor | Operator | Policy editor | Publisher | Key holder |
|---|---|---|---|---|---|
| Read Status and relays, Policy (live, history), Devices, Sessions, Team activity, Releases; export CSV | ✓ | ✓ | ✓ | ✓ | ✓ |
| Diagnostics tickets (open, read, close, delete); remove devices; revoke enrolment tokens and grants | – | ✓ | – | – | – |
| Read the team document (Team page) | – | – | ✓ | – | ✓ |
| Propose policy and team document changes | – | – | ✓ | – | – |
| Propose a release | – | – | – | ✓ | – |
| Read and remove proposals | – | – | policy, team | release | all |
| Unlock the keys, sign and publish (also Keys, Download page, Custom apps) | – | – | – | – | ✓, on their own PC |

Roles add up. The navigation shows only the pages the roles allow; the policy bar shows
**Publish…** (the keys sign), **Propose…** (a policy editor) or **Read only**. Some controls a role
cannot use stay visible (rollout and halt on the read-only Releases page); Tether Manage and the
relay refuse them.

- **Key holder.** Signed in with the KeyHolder role, **Unlock the keys** at the foot of the
  navigation opens the vault with its passphrase; then the vault signs. Before it signs, Tether
  Manage asks a relay for the person's roles now (`GET /api/team/me`, an answer at most 30 s old):
  when no relay confirms the session, it signs nothing. While someone is signed in **without**
  KeyHolder, an unlocked vault does not sign: "Your Tether Manage role does not include KeyHolder, so
  this app does not sign with the keys while you are signed in. A key holder signs and publishes; to
  use the keys alone (break-glass), sign out first." (under the navigation: "Signed in without the
  KeyHolder role: the keys do not sign.").
- **Break-glass.** Without a sign-in, Tether Manage works with the unlocked vault exactly as before
  0.7.0: every page, every signature. Use it when the provider or the sign-in does not work. A
  publish made so is recorded in the team audit log under the admin key only, with no person named
  ([Team](#team), "Who signed").
- The sign-in itself works as in the desktop app ([sign-in.md](sign-in.md#how-it-works)): the
  system browser, the refresh token in the credential store under "Tether Manage sign-in", the
  session renewed before it ends. Tether Manage checks the sign-in settings against the compiled-in
  admin keys and the vault's admin key. After a restart it takes up the stored sign-in with a new
  run key.

## Proposals

People without the keys prepare changes as **proposals**, stored unsigned on every relay
(`PUT /api/admin/proposals/<kind>`, kinds `policy`, `team`, `release`; at most 10 per kind and
relay, from 0.8.0 at most 3 of them by one person; [api.md](api.md#tether-manage-sessions-on-admin-routes)). A proposal is never live: nothing
changes for devices or staff until a key holder reviews it, signs it with the vault and publishes
it. **Propose…** opens a sheet with the changes against what is live and a "Note for the key
holder" (at most 500 characters): "Stored on the relays unsigned, with your name; nothing changes
for devices or staff until a key holder reviews, signs and publishes it."

**Review.** On the Policy, Team and Releases pages, "Proposals waiting for a key holder" lists
them with the author, the age, the serial they were based on and the note; "stale on <relays>"
when those relays serve something else than what the proposal was started from. **Review…** (a key holder) loads
the proposal as the draft; the publish sheet then lists its changes against what is live now, not
against what the proposer saw. **Security-relevant changes come first**, marked "security": for a
policy the relay servers (`servers.list`), `settings.server`, `security.*`, `health.*`,
`update.channel`, `update.enabled`, `update.minimum-version`, `permission.tunnel`, `customer.elevate`, `connect.incoming` and
the recording upload target and token; for a team document the sign-in settings, `oidc_only`, the
deny list, every role and key entry with a Tether Manage role, any role or entry that gains `write`, `sbom`,
`agent`, `*` or a customer, service switches, and a key replaced under the same name. Publishing then needs a tick: for a policy that
changes `servers.list`, `settings.server` or `update.minimum-version` "I checked the relay servers
and the minimum version above: devices connect through these servers, and versions below the
minimum cannot start or accept sessions."; for a team document that changes the sign-in settings or a
KeyHolder mapping "I checked the sign-in settings and the KeyHolder mapping above: they decide who
can sign in and who signs for the organisation."; for a team document with a new key "I compared the fingerprint
with the person, for every added or replaced key above: by phone or in person, not through the way the key
came." After the publish, Tether Manage removes the
proposal from the relays. **Remove** deletes one (its author, a key holder, or the admin key).

**Stale drafts and proposals.** A policy or team draft remembers which live document it was started
from (from 0.7.2; for the policy also after a restart, `policy/draft-base.json`), and a proposal
names that one, not what is live when **Propose…** is pressed. If somebody published in between, the
proposal would undo that change: it is marked stale. The propose sheet reads what is live
again when it opens and tells the proposer before the proposal is stored. Publishing a policy or team document that was not started from what is live now needs a
tick, also when it is a key holder's own draft or **Stop reviewing** was pressed: "This proposal was
not started from what is live now, so publishing it can undo a newer change. I checked every change
above." A draft saved by an earlier version, one started empty and an older version loaded from
History keep their content and count as stale. To start again from what is live, load the live
version under **Policy → History**, or reload the Team page, and make the changes again. As soon as
a draft has the same content as what is live, it counts as started from it. The mark only compares
what the proposal states: the list of changes in the publish sheet is what counts. Proposals stored
by an earlier version name what was live when they were sent.

**Start from this** (from 0.8.0) loads a colleague's policy or team proposal as your own draft, to
change it and propose it again. It keeps what the proposal was started from, so a stale one stays
stale. When another proposal of the same kind waits already, the propose sheet says so and names its
author: key holders publish them one by one, and once one is published the others are stale.

**The same person may propose and sign.** A key holder can publish directly anyway, so Tether
Manage does not forbid it: it names the proposer and warns "you proposed it yourself (no second
person checks it)", and the relay's `proposal-delete` record says whether the person removing it
after the publish is the proposer (`same_person`; `null` when the relay cannot know it, for example
because the proposal was removed with the admin key alone). The two-person rule therefore binds only people
without the keys.

**Release proposals carry no files.** A publisher names the channel, app, platform, version, notes,
where the files are, and each file's name and SHA-256 (Tether Manage hashes the chosen files);
staff sessions never write into the relays' download folder. The key holder's **Review…** fills in
the release form and says "The proposal carries no files: choose them below. Tether Manage signs a
file only if its SHA-256 is one the proposal names (…)". That shows only that it is the file the
proposer means: the address and the SHA-256 values are the proposer's, and Tether Manage says that
they are not verified. Take the files from the build run itself, not from an address in the
proposal, and compare them with the run's `SHA256SUMS`
([updates.md](updates.md)). The review asks for a tick that you did ("I took the file from the build run and
compared it with the run's SHA256SUMS."); then Tether Manage signs, uploads and publishes as in
[Releases](#releases). The relays refuse a release proposal that names no files, and Tether Manage
signs nothing for one: ask for a new proposal, or press **Stop reviewing** to publish without it.

## In a browser (Tether Manage as a service)

From 0.8.0 the same pages can also run on a small Linux server for several people, each with their own
sign-in and policy draft. That service has no keys: people read, handle diagnostics tickets and
propose there; a key holder opens the program on their PC to sign ("Open Tether Manage on your PC to
sign this."). So the page has no Keys, Download page and Custom apps, no publish, halt or clean-up
button and no approval of device keys, and it never asks for the vault's passphrase or a key file.
The relay list is shown, not edited.

- **Setting up an account:** the one-time link opens a page that asks for a password (at least 14
  characters) and shows a QR code, and the same secret as text, for an authenticator app. Then it shows
  the **fingerprint** to read to a key holder, by phone or in person, and the public key for the Team
  page. Until a key holder has published the entry with its roles, the sign-in only shows the
  fingerprint again.
- **The session ends** after 15 minutes without keyboard or pointer, after 10 hours, on **Sign
  out**, and within a minute when a key holder removes the entry. About two minutes before the first
  two a line at the top says so. The page stays as it is, says why, and asks for the sign-in on top: what was typed is still there, and a
  request that was refused is sent again after it. If somebody else signs in, the page starts anew
  and nothing of it is sent.
- **Sign out** first saves the policy draft and asks when that did not work, or when changes to the team
  document are not proposed yet: those live only in the page, so signing out, closing or reloading the tab
  loses them.
- **Two tabs:** only the tab that loaded the policy draft last saves it. The other says "Changed in
  another tab" and keeps its text until you press **Load it again**.
- **Team activity** also lists **This service**: the server's own log of sign-ins and changes, with the
  address of the browser.
- **Files:** exports and support files are downloads. A release proposal's files are hashed in the
  browser and not uploaded.

For development: `npm run build:service` in `apps/manage` writes `dist-service`, which the server
program contains, with the licence notices the page links to (needs `cargo`). The browser tests and the
layout audit write the same folder without the notices: run `build:service` again before building the
program, whose release build refuses a folder without them.
`node e2e/service-mock.mjs` serves it with sample data.

## Data folder

Keys, settings, the policy draft and local copies of published policies live in
`%APPDATA%\Tether-Manage` (shown on the Keys screen):

| File | Content |
| --- | --- |
| `keys.json` | Admin key, updater key, server keys generated for a rotation and the CDN credentials, encrypted with the passphrase |
| `server-keys/rotation.json`, `server-keys/published/<serial>.json` | Progress of a server key rotation; every key list this PC published |
| `settings.json` | Relay list (empty until you add a relay), download page texts, CDN settings. When it is there but cannot be read, Status and relays says so and nothing overwrites it |
| `keys-before-import-<time>.tmkeys` | The keys this PC had before an import, still encrypted with their own passphrase. Delete them once the imported keys are known to be the right ones |
| `policy/draft.json` | The policy being edited |
| `policy/draft-base.json` | The hash of the live policy that draft was started from ([Proposals](#proposals)) |
| `policy/draft-unreadable-<time>.json` | A draft this version could not read, kept when a new draft was saved |
| `policy/published/<serial>.json` | Every policy this PC published |
| `team/published/<serial>.json` | Every team document this PC published, signed: the newest one of the current admin key (or without a signature, from an earlier version) is the floor below which a relay's document counts as rolled back (see [Team](#team)). A newer one signed with another admin key is ignored, and **Team** says so: after a change of the admin key, compare the members, roles and deny list before you publish ([Changing the admin key](#changing-the-admin-key)) |
| `releases/<channel>.serial`, `releases/<channel>.live` | Per channel: the last release index serial this PC signed, and the last one a relay accepted from this PC (see "A relay that may hold a newer index" under [Keys](#keys)) |
| `custom/<id>.json` | Custom apps created on this PC: profile (logo, colour, settings), token, expiry, and whether it was revoked here |
| `cdn-assets.json` | The files of the last CDN version this PC deployed; what another PC published is taken over from the relays' release index ([updates.md](updates.md#cdn-cloudflare-workers-static-assets-decision-d1)) |
| `page-templates/` | Custom download page templates |
| `health-grants.json` | Journal of the enrolment grants made on this PC ([Health monitoring agent](#health-monitoring-agent)): id, label, layer, customer, creation, expiry, state and the relays it was revoked on; never the grant itself. A damaged journal stops grant actions and publishing with a message (it is not read as empty) |

**What a key backup lacks.** The exported `.tmkeys` file is only `keys.json`. Everything else in the
table (relay list, page texts and templates, custom apps with their settings, the grant journal, the
copies of what was published, which protect against a relay that goes back) is lost with the PC. Copy
the whole folder too, and keep the copy as private as the keys: it holds the links of custom apps.

Set `TETHER_MANAGE_DIR` to use a different folder: a separate vault for tests or for several
deployments on one PC.

```powershell
$env:TETHER_MANAGE_DIR = "D:\vaults\customer-b"
& "<path to Tether Manage.exe>"
```

## First run: keys and passphrase

On first start Tether Manage offers **Create keys** or **Import a backup instead**.

**Create keys** generates:

| Key | Type | Signs |
| --- | --- | --- |
| Admin key | Ed25519 | Policy documents and every admin API request |
| Updater key | minisign (Tauri updater format) | Technician installers and `TetherQS.exe` |

Both are sealed in `keys.json` with your passphrase (argon2id, 64 MiB, 3 passes, then
XChaCha20-Poly1305). The passphrase must be at least 8 characters. There is no recovery.

`keys.json` has a format version (`v`). A vault that also holds server keys is written as format 2
(Tether Manage 0.5.5 and later), which older versions refuse to open instead of opening it and
dropping the server keys when they save it again. A vault without server keys stays format 1.
The vault, like the other files Tether Manage keeps in the data folder, is written to a temporary
file, synced to disk and then renamed, so a crash or power loss leaves the old file or the new
one, never an empty one.
Fields a newer version adds are kept unchanged when this version saves the vault; a vault of a
newer format than this version knows can be unlocked and used, but this version refuses to save
it ("written by a newer version of Tether Manage … update Tether Manage first").

After creating the keys, immediately:

1. **Keys → Export backup…** writes `tether-manage-keys.tmkeys`. It is the sealed key
   file itself, still encrypted with the current passphrase.
2. Store the backup and the passphrase in two separate safe places (for example the backup on
   offline media, the passphrase in the company password vault).

> **Losing the passphrase and the backup means rebuilding every client.** The admin and updater
> public keys are compiled into the technician app and TetherQS. Without the private keys you can
> no longer publish policies or updates that installed clients accept. New keys only work in newly
> built and newly deployed clients.

On later starts, **Unlock** asks for the passphrase. The keys stay in memory until the app closes.

**Change the passphrase** under **Keys → Passphrase**. It seals the same keys with the new
passphrase; relays and apps notice nothing. Files made before (backups, copies of the folder,
`keys-before-import-….tmkeys`) still open with the old passphrase, so export a new backup and destroy
the old ones. Scripts that unlock the vault take the new one too (`MANAGE_PASSPHRASE`). A new
passphrase does not help when somebody already has the key file and the old passphrase: then
[change the keys](#changing-the-admin-key).

**Import a backup** (first run, or **Keys → Import backup…**) needs the backup file and
the passphrase it was exported with. It replaces the keys on this PC. Before that, the Keys page
says what differs (another admin or update key, a server key or CDN credentials the backup lacks),
and the keys that were here are kept in the data folder as `keys-before-import-<time>.tmkeys`:
import that file with its passphrase to go back. Use an import to work from a second PC or to
restore after a reinstall. Importing a backup of *different* keys locks you out of
existing clients until their public keys are deployed.

## Keys

The screen shows the public halves only. Private keys never leave the PC.

| Public key | Where it goes |
| --- | --- |
| Admin public key | Build environment `TETHER_ADMIN_PUB_KEY` for both apps, and on the relay `ADMIN_PUB_KEY=<key>` in `/etc/tether/api.env` (then `sudo systemctl restart tether-api`). Both accept several keys, comma-separated, for a rotation. Without it the server answers the admin endpoints with `503`. |
| Update signing public key | Build environment `TETHER_UPDATER_PUB_KEY` for the technician app and for TetherQS. |

Release builds refuse to compile without these values; see the build commands in
[deployment.md](deployment.md).

Build Tether Manage with the same `TETHER_ADMIN_PUB_KEY` as the apps. Each release publish (and
Halt, Resume, ramp) signs a new release index based on the newest index on the relays; Manage builds
on an index signed by its own key or by any key in that list. After an **admin key rotation** the
relays still serve the index signed with the old key: with the old key listed, the first publish
with the new key keeps every release in it and takes a serial above it. If a relay serves an index
that no listed key verifies, Manage refuses to publish ("… no trusted admin key verifies …")
instead of starting a new index without those releases.

### Changing the admin key

Tether Manage reads what the relays serve with its own key and with every key it was built with
(`TETHER_ADMIN_PUB_KEY`), and signs only with its own. So a new key goes on where the old one stopped:

1. Finish a running server key rotation first. Copy the whole [data folder](#data-folder), delete
   `keys.json` in the copy, start Tether Manage with `TETHER_MANAGE_DIR` set to the copy, choose
   **Create keys** and export the backup. Relay list, custom apps and templates come along; the update signing
   key is new too, and CDN credentials have to be entered again. The old folder stays as it is.
2. On every relay: `ADMIN_PUB_KEY=<new>,<old>` in `/etc/tether/api.env`, then
   `sudo systemctl restart tether-api`. Relays first: without this they refuse the new key.
3. Build Tether, TetherQS and Tether Manage with `TETHER_ADMIN_PUB_KEY=<new>,<old>` and the new
   `TETHER_UPDATER_PUB_KEY`. Publish the apps with the **old** vault: installed apps still accept only
   the old keys. Wait until the devices run that version (**Devices**).
4. Start the new Tether Manage with the new folder. The top bar shows "Signed with a previous admin
   key", the Team page and the server key list say the same. Publish the policy, the team document and
   the server key list (**Keys → Server key → Publish this list again…**) again. The reviews list
   everything the documents contain, not only what changed, and want a tick: whoever has the old key could have changed it.
   The next serials follow the ones on the relays. The release index is signed with the new key by
   the next release or by any action under **Releases → Rollouts**.
5. Renew the enrolment grants of the health monitoring agent (Policy page; the old ones block
   publishing), publish the agent releases again ([updates.md](updates.md)), and open and save every
   custom app once (**Edit**, **Review…**, **Save**; the link stays): their profiles are signed with the old key.
6. When nothing signed with the old key is served any more and every device has the new version, take
   the old key out of `ADMIN_PUB_KEY` on every relay, and out of the next build.

If the old key is **in the wrong hands**, do not wait for the last devices: take it out of
`ADMIN_PUB_KEY` on every relay as soon as step 4 is done and build without it. Devices that still trust it must be
updated or installed again. If the old key is **lost** (no backup), step 3 is not possible as an
update: installed apps have to be installed again with the new build.

**Releases on several relays.** The files go to every relay first. The index points devices at the
relay it came from, so it must never name files that relay lacks: before a new index (publish,
Halt, Resume, ramp, re-sign) goes to a relay, Manage checks (`HEAD`) that the relay serves every
artifact and gzip copy the index lists. A relay whose upload failed, or that misses a file of an
earlier release, keeps its previous index and is reported as failed with the missing files
("… use Publish to missing relays"). A relay that does not answer the read or the check is
reported as **not reachable** instead ("not reachable (…); its release index was not updated. Do
this again once it answers."): it may well have the files. **Publish to missing relays** copies the release and the newest
index to it, together with every file of other releases that index names and the relay lacks;
later publishes reach it again.

**A relay that may hold a newer index.** Manage remembers per channel the serial of the last
release index a relay accepted from this PC (`releases/<channel>.live`). The check starts with the
first successful publish after updating Tether Manage: until that file exists nothing is refused.
When the newest index it can read is older than that, a new index built on the older one would
drop the newer one's releases and halts. Publish, Resume, Everyone now and re-sign are then refused:

- A relay did not answer or was left out, so it may still hold the newer index: "Not published: a
  relay that did not answer or was left out may hold a newer release index (serial N; the newest
  one read has serial M). Building on the older one would drop its releases and halts. Do this
  again when that relay answers; if it is gone for good, take it out of the server list under
  Status and relays, delete releases/<channel>.live in Tether Manage's data folder and check every
  rollout under Rollouts after the next publish. Halt still works."
- Every relay of the list answered with an older index, for example after a relay was restored from
  a backup: "Not published: every relay serves an older release index (serial M) than the one this
  PC published (serial N) …". Put the newest index back on the relays
  (`download/<channel>/releases.json` from a backup of a relay's data folder). If it is lost for
  good, delete `releases/<channel>.live` in Tether Manage's data folder, publish, and check every
  rollout and halt under Rollouts.

**Halt is never refused** as long as the newest index read contains the release (otherwise nothing
is signed and Tether Manage says so): the halted index goes to the relays that answer, and the result of each
relay that did not answer adds "It may hold a newer release index (serial N; the halt was built on
the newest one read, serial M) in which this release is not halted. Halt it again when this relay
answers, and check that no release is missing under Rollouts." When every relay answered with an
older index, the result has a row **Release index** that says so: check under Rollouts that no
release is missing and that every earlier halt is still in place.
The re-sign at unlock leaves such a channel out and still re-signs the other channels.

### Server key

hbbs and hbbr sign device identities with the server key (`/var/lib/tether/id_ed25519` on every
relay). Installed apps trust the key they were built with (`TETHER_PUB_KEY`) until a **server key
list** signed with the admin key replaces it, so the key can be replaced without reinstalling
anything. Design, threat model and failure cases: [key-rotation.md](key-rotation.md).

**Key list on the relays** shows per relay the serial and keys of the list it serves
(`GET /api/server-keys`, verified with this admin key), which key devices present (the first),
an expiry if set, and **Behind** for a relay with an older list. "No list published" means devices
trust only their built-in key.

**Rotate the server key** is a checklist; each step opens when the previous one is done:

1. **Generate the new key.** Enter the current server public key and the passphrase. The field is
   prefilled with the key the relays' hbbs sign with when they tell and agree (after a rotation
   cancelled past the switch that is its new key, not the first key of the list); when no relay
   tells, with the first key of the published list. A key other than the one the relays sign with
   is refused ("Not the key the relays sign with: … Start from that key."), and so is a start while
   the relays sign with different keys ("The relays sign with different keys: … Bring every relay to
   one key before a new rotation."). The new key pair is sealed into `keys.json` at once. Export the
   backup again.
2. **Announce it to the devices.** **Publish key list…** (review sheet, every relay) publishes
   *current + new*: devices keep presenting the current key and start to trust the new one.
   Optionally set a date from which devices stop trusting the old key on their own; the sheet
   shows it ("trusted until …"). Every publish of a key list first asks each relay which key its
   hbbs signs with and is refused when the list lacks one of them ("Not published: the list lacks
   the key these relays sign with now, and devices would stop trusting them: …"). When no relay
   tells its key, the list is published and the result says that it could not be checked.
3. **Switch the relays.** A counter shows how many devices active in the last 24 h report the list
   (heartbeat `server_keys_serial`, refreshed every 30 s; versions before key rotation never do).
   When enough do: **Save key files…** writes `id_ed25519` and `id_ed25519.pub` of the new key into
   a folder; the commands below install them on every relay with `server/rotate-key.sh switch`
   (Helm: the `helm upgrade` line). `id_ed25519` is the server's **private** key: it is created
   so that only the current Windows user can open it (a protected ACL with that user's SID only,
   nothing inherited; 0600 on macOS/Linux). A folder that already holds another `id_ed25519` pair
   (for example an SSH key) is refused: "… already holds another key pair named id_ed25519. Pick an
   empty folder." A warning with **Delete key files** stays in this
   step and the next one until you delete it (the button removes only `id_ed25519` and
   `id_ed25519.pub` from that folder, and only when the `.pub` there is a server key of this vault;
   otherwise "Nothing deleted: the id_ed25519 files in … are not a server key saved from Tether
   Manage."). **Every relay is switched** opens only when every relay's
   hbbs reports that it signs with the new key (`https://<relay>/rendezvous/pubkey`, see
   [key-rotation.md](key-rotation.md#checking-the-switch)); the list shows which relay still signs
   with the old key or cannot tell (hbbs or Caddyfile without the route: update them first), and
   **Check again** reloads it. Build new installers with the new `TETHER_PUB_KEY` from now on.
4. **Retire the old key on the devices.** **Publish list without the old key…**.
5. **Stop accepting the old key on the relays**, when the counter is high enough again:
   `rotate-key.sh retire` per relay (Helm: `key.accept=""`), then **Every relay is done**.

Devices that miss a step heal on their next policy check, because the list comes over HTTPS from
the relay API. Until then they get "Server key mismatch …" when connecting.

**Cancel rotation** (below the steps) forgets the rotation; the generated key stays in the key
file. When a relay already signs with the new key, it asks first: cancelling does not switch that
relay back, and the next rotation then starts from that key.

## Status and relays

**Relays** is the most important setting: Tether Manage publishes to exactly these relays
([relay-ha.md](relay-ha.md)). Add a relay by host name (`https://` is added), remove one, then
**Save relay list**. The first relay is used for reads and for the links of custom apps. Every
address must be `https://host` with an optional port and nothing else (no path, user name, query
or fragment; `server_ok`), and must be the relay's own address: requests are signed for that host
name and redirects are not followed.

A new Tether Manage has no relay and contacts no server until you add one and save the list. (A build
made with `TETHER_SERVER` uses that relay for a folder from before 0.7.2 that never saved a list.)

**Proxy.** Requests to the relays, to Cloudflare and for the staff sign-in go through the system
proxy of Windows (a set proxy with its exceptions, automatic detection or a PAC script), or
`HTTPS_PROXY`/`ALL_PROXY`. Hosts in `NO_PROXY` are always reached directly. Of several proxies the first
that lets this PC through is used; where one wants a Windows sign-in (Negotiate, NTLM), Windows signs in
with your account ([corporate-networks.md](corporate-networks.md#proxies-that-want-a-sign-in)). If none
lets it through, Manage connects directly; a change is noticed within a
minute or two. A name and password work only in the variable (`http://user:password@proxy:3128`). Not
supported: SOCKS proxies.

Each relay row shows its health from `GET /api/admin/status` ("Admin key accepted" or the error),
relay API version, the policy serial it serves (**Live** or **Behind**), device count, free disk
(highlighted below 2 GiB, where uploads are refused) and uptime.

If the policy's `servers.list` names a relay that is not in the list, a warning says so (also in
the top bar and the publish sheet), with **Add** for that host: devices may use that relay, but no
publish reaches it, so its devices keep old policies and releases.

## Policy

The policy is one signed document for all devices (`tether_trust::policy::Bundle`). Every
feature is listed in [policy.md](policy.md).

### Layers

Later wins:

1. built-in defaults
2. **profile**: `technician` (the technician app) or `customer` (TetherQS)
3. **custom app** settings, for TetherQS downloaded through a [custom app](#custom-apps) link
4. **group** overrides, for devices assigned to the group
5. machine policy on the device (`HKLM\SOFTWARE\Policies\Tether` `PolicyJson`, set by GPO/MDM)

One exception: a custom app's setting is ignored for every feature the profile locks (Off, Locked
or Hidden). Its signed settings have no serial or expiry and cannot be revoked on a downloaded
app, so a custom app can add restrictions and defaults but never unlock what the published policy
locks.

### Feature states

| State | Effect on the device |
| --- | --- |
| Default | Not set in this layer; the layer below decides |
| On | Enabled, the user may change it; the value is the default |
| Off | Disabled and locked |
| Locked | Locked to the value (bool features: on). Text, number and choice features need a value. |
| Hidden | Disabled, locked and not shown |

A later layer set to **On** unlocks a feature an earlier layer locked.

For a feature that is off by default and left to the technician, such as **Invitation links**
([policy.md](policy.md#invitation-links-connectinvitations)), *on for everybody* is **Locked**; **On** only
changes the default.

Values are checked when editing: bool `Y`/`N`, choices from the list, numbers as whole numbers,
text up to 1024 characters; `update.minimum-version` must be empty or a version and
`update.channel` empty or a channel name. Unknown features or values make the whole draft "Not
publishable"; a typo never silently does nothing. The EN/DE switch only changes the labels.

The apps are less strict: one rule never makes an app ignore the policy. An app skips a rule with
a feature it does not know or a value it finds invalid, logs it (technician app: `policy rules not
applied: …`; TetherQS: `policy <serial>: rules not applied: …`) and applies the rest; a rule with a
state or field from a newer Tether Manage is skipped and logged too (before 1.0: without a log line). An unparsable
`update.minimum-version` or `update.channel` is such a skipped rule (the channel falls back to
`stable`); Tether Manage and the relay refuse to publish one.

A policy that a newer Tether Manage wrote with something this version cannot read is not opened, and
nothing is published over it: "This policy was written by a newer Tether Manage, or it is damaged.
Update Tether Manage before you change it."

### Groups and device assignment

1. **Policy → New group**: a name (1–64 characters) and the profile it targets.
2. Set the group's overrides.
3. **Devices**: pick the group in the device's *Group* column. Only groups of the device's profile
   are offered. Devices are identified by their install uuid (shown under the ID), so an
   assignment survives ID changes but not a fresh install. For many devices: filter the list, then
   choose the group under **Group of all … devices shown** and press **Assign**. That is one change of
   the draft; devices of the other profile are left out and counted.
4. Publish. Devices pick up assignments only from a published policy.

Deleting a group also removes its assignments. Assignments of devices that no relay lists
any more (180 days without a check-in) stay in the policy; when every relay answers, the Devices page
counts them, and **Remove from the draft…** lists them before it takes them out. When that would be more
than half of all assignments, it is not offered: a relay may have lost its device list.

Relays and apps take a signed policy of at most 256 KiB, room for about 4,000 assigned devices. A draft
that is larger is named as "Not publishable" in the top bar and cannot be published.

### Editor

**Policy → Draft editor** edits one layer at a time (technician profile, customer profile, or a
group). Every feature has a state control; the selected state is a filled segment (**Default**
quietly outlined, any other state filled in the accent colour). A feature set in this layer has a
bar on the left and the badge **Changed from default**; one whose rule differs from the
live policy also has **Not published**. The **All / Changed only / Not published** switch filters
the list. The EN/DE switch only changes the labels.

The right column, **Effective draft**, shows what a device gets from the draft: pick "Any device
without a group" or a specific device. Locked features have a lock icon, hidden ones are struck
through. The machine policy layer is not part of the preview.

### Live policy

**Policy → Live policy** is read-only and shows what devices get now:

- every relay's public `GET /api/policy`, verified with this app's admin key: serial, issue time,
  **Verified** or why not (for example "Signed by a different admin key"; a policy signed with a
  previous admin key this Manage was built with is shown and marked, see
  [Changing the admin key](#changing-the-admin-key)), **Live** / **Behind**;
- **Draft compared with live**: the changes Publish would make, in plain words
  (`Technician profile · Allow clipboard sync  off → on`);
- **Effective live values** per profile for a device without a group (`policy::resolve`), with the
  source of each value (**Default** or **Profile**), lock/hidden icons, and the draft's value where
  it differs.

### Publish

**Publish…** (top bar) opens the review sheet: the list of changes (devices
that make the same move are one line, **Show the … devices** lists them), the relays with a reachability
check, and a warning if the policy names a relay that is not in the relay list. **Publish** then:

1. reads the live policy of every relay again and refuses when it is not the one the changes were
   compared with ("Not published: the live policy is not the one you reviewed …"), for example
   because another key holder published in the meantime. The sheet then shows the changes against
   the new live policy: what the other publish changed is listed as undone by yours. To keep it,
   make the same change in the draft, or load the live version from [History](#history) and make
   your own changes again. The same happens when Tether Manage notices the new policy while the
   sheet is open: Publish waits until you press **I reviewed the changes again**;
2. validates the draft and signs it with the admin key;
3. gives it a new serial: the highest serial of every policy a relay serves that verifies with this
   app's admin key and every serial published from this PC, plus one (devices reject a serial lower
   than the last one they accepted). What a relay merely reports (`/api/admin/status`
   `policy_serial`) or serves unsigned or signed by another key does not count, so a malicious
   relay cannot push the serial to its maximum and end publishing for good. A serial that would
   overflow is refused with an error;
4. uploads it to every relay (`PUT /api/admin/policy`) and reads each relay's `GET /api/policy`
   back: a relay shows ✓ only when it serves the new serial.

**Minimum version.** The sheet warns when `update.minimum-version` of a profile or group is above
the release its update channel offers, for Windows and macOS each (no release, a lower version, or a
halted one): devices below it cannot start or accept sessions until a release reaches it. It is a
warning only: devices may get their version another way (`update.enabled` = `N`). Publish waits until
the check has answered (at most about 10 s with a silent relay).

**Different policies with the same serial.** When two key holders publish at the same moment, each
relay keeps the policy that reached it first. The bar and the Live tab then name the relay that
serves another policy with the same serial, and **Bring … up to date** is not offered, because
neither policy is the newer one. **Publish…** works even without changes in the draft: the sheet
lists the changes compared with each of the policies, and publishing brings every relay to one.

After publishing, the sheet counts how many devices active in the last 24 h already report the new
serial, refreshed every 30 s for 10 minutes. Devices fetch the policy every
`policy.refresh-minutes` (default 15), or every minute with `policy.fast-apply`: for a rollout you
want to watch, turn Fast apply on, publish, and turn it off again later. On a device,
`tether --policy-refresh` fetches it immediately ([cli.md](cli.md)).

If a relay was down or missed a publish, the top bar shows **Bring N relay(s) up to date**: it
copies the newest signed document any relay serves (verified with this key) to the relays that
are behind, unchanged.

### History

**Policy → History** lists every version the server keeps (the last 50) merged with the copies on
this PC ("on the relay" / "only on this PC"); the live one is marked. **Load into draft** replaces
the draft with an old version; nothing is published until you press **Publish**.

Versions published from another PC can be loaded too: Tether Manage downloads the signed document
from the server (`GET /api/admin/policy-history/<serial>`) and only uses it if its signature
verifies with an admin key this app trusts: the vault's, or without the vault (a policy editor who
is signed in) the ones compiled in and the one remembered on this PC. An older version loaded this
way counts as a stale draft ([Proposals](#proposals)).

On a new PC with no draft, the editor starts from the newest policy any relay serves, again only if
this admin key signed it. It starts empty only when every relay answers that nothing is published.
When the live policy or the draft file cannot be read, the Policy page says why, nothing can be
edited, and it tries again every 30 seconds. **Start from the live policy** replaces a draft file
that is not readable; **Start with an empty draft…** asks first, for relays that serve a policy
signed by a key you no longer have.

## Health monitoring agent

This section is about a Tether Manage built with `TETHER_HEALTH_AGENT=1`, together with apps built the
same way ([health.md](health.md#the-build-switch)); no agent is supplied with Tether. The normal
build has no **Health monitoring** area. When a policy already contains the two features, it shows
"Also set in this layer, not managed by this build of Tether Manage and kept as it is: …" and signs
them unchanged. Deleting a group still revokes its grants when you publish; one that a relay refuses to
revoke is tried again with the next policy you publish.

The policy features `health.agent` and `health.enrol-grant` let Tether on Windows install, keep
current and remove the health monitoring agent ([health.md](health.md#installing-the-agent-through-tether),
[policy.md](policy.md#the-health-monitoring-agent-healthagent-healthenrol-grant)). Give every
relay the relay update of release 0.7.0 first (tether-api and hbbs; a relay has it when
`GET /api/team/config` answers `200` or `404 no sign-in configured`, not `404 not found`): a relay
without it refuses a policy that uses them (the message above), and it would refuse the grant and the
proof anyway.

In the editor's **Health monitoring** area of a layer (technician profile, customer profile or a
group):

1. Set **Monitoring agent installed and removed by Tether (Windows; manual: as before)**
   (`health.agent`) to `on-request`,
   `install` or `remove`, usually **Locked**.
2. In the row below (`health.enrol-grant`) type a customer reference into **Customer (optional)**
   if the layer is one customer (1 to 32 letters, digits, dots, underscores or dashes), and click
   **Create grant**. The grant cannot be typed in: Manage makes it with this vault's admin key
   (`make_token` with label `policy:<layer>`, 365 days, `tether_proof`) and puts it into the draft.
   The row shows a badge, the grant's id, its expiry, the customer (or "no customer") and "made on
   another PC" when this PC's journal does not know it.
3. Publish.

A group without a grant of its own uses its profile's grant ("no grant of its own: uses the
profile's grant"); clients resolve the two features per feature, group over profile. Manage
refuses to publish ("Not publishable") a profile, or a group over its profile, that resolves to
`on-request` or `install` without a valid grant, for example "Group monitored: health.agent is
install, but its enrolment grant has expired. Create or renew the grant in this group or its
profile (Health monitoring), or set health.agent to manual or remove." `manual`, `remove` and Off
need no grant. A grant longer than the 1024 characters the feature holds is refused at creation
("Use a shorter customer reference or group name.").

| Badge | Meaning |
| --- | --- |
| Valid | Verifies with this vault's admin key, not expired, not revoked here |
| Expires in N days: renew | Valid, fewer than 60 days left; after unlocking Manage also says "Health monitoring: renew the enrolment grant of … on the Policy page, then publish." |
| Replaced by a newer grant (not published) | Renewed in the draft; the old grant stays valid everywhere until the new policy is on every relay |
| Expired | New installs and re-enrolments with it fail (`401 enrollment token: expired`); blocks publishing |
| Revoked | Revoked from this PC; blocks publishing |
| Does not verify with this app's admin key: renew | Made with another admin key (for example before a key rotation); blocks publishing |
| Not valid | Junk, or an ordinary enrolment token without `tether_proof`; blocks publishing |

**Renew** makes a new grant (the customer is kept unless you change the field) and puts it into the
draft. After you publish, the old grant is revoked on every relay (`POST /api/admin/status/revoke`)
only once **all** relays serve a policy without it, so no relay is left where machines would still
try the old one. Until then the row says "Old grant <id> is still valid: it is revoked on every
relay once all of them serve the published policy. The new policy is missing on <relays>."; the
publish result and **Bring N relay(s) up to date** revoke it when the last relay catches up, and
**Revoke again** finishes what a relay refused.

**Revoke** (after a confirmation) revokes the grant, and every older grant of that layer not yet
revoked everywhere, on every relay at once: new installs and re-enrolments with it stop; installed
agents keep working. The draft drops the grant and sets that layer's `health.agent` to `manual`
(nothing installed is removed); publish it, since until then "The published policy still has the
revoked grant, so machines keep trying to enrol with it". Relays that failed are listed with
**Revoke again**. Expired grants are not sent (a relay answers `400 exp has passed`).

What the journal does on its own: a draft saved with a grant that was renewed but revoked nowhere
makes that grant current again (loading an older version from History brings its grant back).
Deleting a group revokes its grants at the next publish or sync. **Loading an older History version
that lacks a group marks that group's grants revoked too**: to bring the group back, load or
recreate it and **Renew** its grant. A pending revoke of a deleted group is listed once at the top of
the Health monitoring area.

Custom apps cannot carry the two features (their signed profile has no serial and cannot be
revoked): the Custom apps page does not offer them, removes them from an older app's settings when
you edit it, and the backend refuses them ("A custom app cannot set health.agent …").

An old Tether Manage does not know the features: a policy that uses them is "Not publishable"
there. Publishing the agent itself stays `tools/monitor-publish`
([updates.md](updates.md#device-status-agent-monitorjson-and-enrolment-tokens)); Manage has no
screen for `monitor.json`.

## Devices

The list is built from heartbeats (`POST /api/heartbeat`) and read from **every** relay, merged by
install uuid (newest `last_seen` wins), because a device heartbeats to whichever relay it uses. A
relay that does not answer is named above the list. A computer for which two relays know different keys shows every
Tether ID reported for it, and a warning: anybody who knows a uuid can report it, with an own key, to a relay that has
not met the computer. The technician app sends a heartbeat after each
policy check from its main window process; TetherQS after each policy check. Builds without an
admin key send none.

Filters (combined): search (ID, uuid, IP, version, OS, group), **All / Active today** (last
heartbeat since 00:00 local time on this PC), OS family (from the OS string: Windows, macOS, …),
app version, profile, group (or "No group"). The line above the table counts shown devices, active
today, and devices not yet on the live policy.

| Column | Meaning |
| --- | --- |
| ID / uuid | Tether ID and the install uuid (one per config folder) |
| Profile | `technician` or `customer` |
| Version | App version |
| OS | Operating system and build |
| Policy | Policy serial the device applied: **Current** = the live serial, **Stale** = older. From 1.0 also the [access list](#who-may-connect-to-which-computer) the computer reports, and how strict it is |
| Last seen | Time of the last heartbeat |
| IP | Address the server saw (behind a proxy: the proxy's public address) |
| Group | Assignment in the draft (publish it from the top bar) |

The server keeps at most 50 000 devices and drops entries older than 180 days.

### Device keys

Every relay remembers which key belongs to an ID. After Tether or the system was reinstalled a device
asks for its old ID with a new key, and the relay refuses it. Tether then shows **ID refused** and a
code of 16 characters, keeps its ID and asks again every 30 seconds. The card **Device keys** on this
page lists such devices (it is hidden while there are none):

| Result | Meaning |
| --- | --- |
| refused | The relay does not let the device use the ID |
| accepted now, would be refused | Same machine and IP, another key: accepted while the relay only counts ([deployment.md](deployment.md#changed-device-keys-host_keys)) |
| same key on another machine | A copy of the device (a cloned disk), or somebody else |
| allowed, waiting for the device / allowed | You allowed it; the device comes back within about a minute |
| allowed, but the app took a new ID | You allowed it, but TetherQS, a Tether before 0.7.2, a copy, or a device refused while another one with the ID was online does not ask for this ID again by itself. On Tether run `Tether.exe --set-id <id>` as administrator (0.7.2 or later) |

**Allow this device…** (keys unlocked): compare the code with the one the device shows, by phone or on
its screen, then allow it. From then on only that device can use the ID. If a device with this ID is
online at that moment, it is probably a different one: let the new one take a new ID (its button **Use
a new ID**). The approval is signed with the admin key and sent to every relay; a relay that was away
is named, and **Send to all relays** brings it up to date. "needs the relay update": the relay runs a
version before 0.7.2. "has no admin key": hbbs on that relay has no `ADMIN_PUB_KEY`, so it ignores
approvals ([deployment.md](deployment.md#changed-device-keys-host_keys)).

When the device is **Ready** again, ask for the first line of its fingerprint too (Tether: Settings › Security). From 1.0 the
app of every technician who connected to this computer before stops once and asks for that line
([encryption.md](encryption.md#a-known-computer-with-another-key-10)). The device shows its fingerprint about half a minute after the
approval. The code of the device cannot replace the line.

To replace a PC and keep its ID: switch the old one off, install Tether with unattended access on the
new one, run `Tether.exe --set-id <id>` there as administrator, then allow it here.

## Sessions

The session audit log ([api.md](api.md), "session audit log"): what the hosts reported about
incoming connections, read from **every** relay (`GET /api/admin/audit`, newest 5000 per relay
and range) and merged; a relay reads its log for one reader at a time, and Tether Manage asks a busy one
again. A relay answers at most about 8 MiB of records and marks a cut answer with
the header `X-Audit-Truncated: 1`; the Sessions page then says "<relay> sent only the newest
records (answer cut by size); pick a shorter range". A host posts to the first relay of its build, and
from 0.7.0 to its other relays while that one does not answer, so every relay of the apps (also those
in the policy's `servers.list`) belongs in this server list. Records are
deduplicated by their nonce (else host + connection + action + time), so a record two relays have
is listed once. A relay that does not answer, or runs a tether-api without the audit log (404), is
named above the list.

Filters: **24 h / 7 days / 30 days / 90 days** (read from the relays again) and a search over host
ID, technician ID and name, IPs and path (spaces in IDs ignored). **Export CSV** saves the rows
shown (UTC times; cells a spreadsheet would run as a formula are prefixed with `'`).

| Column | Meaning |
| --- | --- |
| Time | When the relay received the record (server clock); hover: the relay that logged it |
| Host | Tether ID of the computer that was connected to, and its OS if it heartbeats |
| Technician | Name and Tether ID the viewer presented (filled in on every row of the connection from its login record) |
| IP | Technician address as the host saw it (through a relay: the relay's); hover: the address the host posted from |
| Action | Connected (connection opened), Session started (logged in; a badge names the kind unless remote control; **full rights**: a terminal with the rights of the system), Files sent to / received from the technician with folder or file and count (hover: up to 10 names), Disconnected, Alarm (e.g. blocked by the IP whitelist) |
| Duration | On Disconnected: time since the connection opened |

The records are posted without a device key: anyone who can reach a relay can add rows. Read
them as a log of what hosts reported, not as proof (SECURITY.md). Retention on the relays: 90 days
and 1000 MB (`AUDIT_RETENTION_DAYS`, `AUDIT_MAX_MB` in `/etc/tether/api.env`).

### Monthly report

From 1.0. **Sessions › Monthly report** lists the sessions of a month with time, computer, technician, ticket number,
outcome, note and duration, for one customer or all, and saves them as CSV. It needs relays from 1.0. The notes come from
the technicians' apps ([Notes after a session](#notes-after-a-session)); without them every session counts as "without a note".

- **Customer** is the customer reference: the one the relay knew for the computer when the note was written, else what the
  technician typed, else the one the relays know now. Sessions without any stand on top of the list as **No customer**.
- **A session** is everything under one session number on one computer: reconnects and file transfers beside it are one row.
  It belongs to the month of its first login, in the time of this PC (as a service: of the browser). Attempts that were refused are left out.
  The report reads a week further on both sides of the month: a session is wrong only when it goes on for longer than that.
- **Duration** is the time with at least one connection: what ran side by side counts once, breaks do not count. "at least"
  means that the end of a connection was not reported (the computer was switched off, or the session still runs or ran for
  more than a week after the month).
- **Notes**: per person the newest one counts, also when it was corrected after the month; notes of several people stand
  below each other. "no session record in this month" means that there is only the note, with its own time: the session is
  from an earlier month and its note was corrected in this one, or the computer reported to no relay of this list. Such a
  note is not counted as a session; check the earlier report before you bill it.
- **The CSV** has one line per session or such note (times of this PC, notes of several people separated by `|`) and also the author of the
  note, the customer as typed, the relay and `session_record` (`yes` or `none in this month`). It is separated by commas: an Excel that expects
  semicolons (German Windows) shows all in one column when you double-click the file, so open it with **Data › From Text/CSV**. A `'`
  stands before text that a spreadsheet would run as a formula. The export is recorded on the relays like the one of the log.

**A red line "This report is incomplete: …"** names what is missing, and the file name then ends in `-incomplete`:

| Reason | What to do |
| --- | --- |
| A relay did not answer, or broke off | **Refresh** when it is back |
| "runs a version before 1.0" | Update that relay |
| "no longer keeps session records / notes from the beginning of this period" | The month is older than the relay's retention, was removed under an earlier, shorter one, or the log was off then. A relay updated from 0.8 or older knows this only from its oldest file on. Export every month once it is over; with 90 days the last full month is there |
| "refused session records of this period …, or cannot read some" | The log was full or the disk was (`tether_api_audit_refused_total`), or an address had used its share of a day; an empty file `<day>.lost` in the relay's `audit` folder names the day. Or a file there cannot be opened (its owner after a restore), or has a damaged line |
| "more session records … than one report can hold", "… in one second than it can send" | At most 200 000 records per relay (three per session) and about 45 000 sessions are read; with several relays each has an equal share of the 45 000. So many mean that somebody floods the log: see the relay's metrics. One address is enough to do that within a day, as anyone may post records; it costs only the relay it posts to, whose newest records are still in the report. That relay's part of the month stays incomplete: block the address in front of the relay |
| "more notes than one report can hold" | About 35 000 ordinary notes since the beginning of the month, each relay with an equal share, and 500 000 records of the team audit log |
| A warning of the team audit log (records not shown, the log no longer continues) | Look at [Team activity](#team-activity), which has the buttons for it |

What the report cannot know: records a computer could not deliver, and what somebody deleted from a relay's `audit` folder.
It is a working list for billing, not proof: times and computers are what the
customers' computers reported, without a signature. It shows how long each technician worked; in Germany the works council
normally has a say in that.

### Notes after a session

From 1.0, off until you switch it on. After a session Tether opens a small window for the technician: ticket number, outcome (Solved, Still
open, Follow-up needed), note and customer. **Save** stores the note on a relay under the technician's name; **Close without a
note** and the X leave the session without one, which the report shows. The session itself has already ended by then: closing its window
ends it at once, whatever happens to the note.

To switch it on: update the relays, every Tether Manage and the apps, publish a [signed team document](api.md#team-technician-endpoints)
(a plain roster is not enough), then set the policy `session.note` for technicians, for everybody or first for one group.
Tell your technicians before: administrators read these notes, and nobody can delete one before the log's retention ends.
Agree on it with the works council or the data protection officer where that is required.

- **Customer**: shown when Tether has loaded a health list in which the computer has a customer reference. Else the technician types it, and
  Tether suggests it again for the same computer on that PC. Letters, digits, dot, hyphen and underscore, at most 32.
- **One question per session**: a file transfer beside it is not asked about, nor is a connection without a login.
- **Not saved**: the window stays open with the text and the reason. Tether tries every relay before it says so. Nothing is kept on the PC.
- **Later, or to correct**: open the computer in Advanced mode, **Load organisation log**, **Note…** at your own session. The new note
  replaces your earlier one in the report. This needs the right to read session history; others can write only when the session ends.
- After quitting Tether, or a crash, no window comes. A forced update waits while a note window is open. Closing the window, quitting
  Tether from its menu and installing an update by hand do not wait: text that is not saved is gone.
- The window does not take the keyboard while another session or note is in use; its taskbar button flashes instead. Only the **Save**
  button saves, not Enter.
- **Connected by IP address or host name** instead of ID: the report finds the session by its number, the computer's ID included. The relay
  does not know the customer then, so the technician types it.

## Team activity

Status: built and tested against test relays and a mock provider, not run end to end with a real
window or real relays ([what was checked](sign-in.md#what-was-checked)).

What staff did, read from the team audit log of **every** relay (`GET /api/admin/team-audit`,
[api.md](api.md#team-audit-log)) and merged newest first: sign-ins and refused sign-ins, summary
and host reads, software lists and searches, links, removals, exports, and every Tether Manage
action (publishes, proposals, revocations, tickets, refused attempts). Every Tether Manage role may
read it (and the keys without a sign-in); team members with `audit` do not (it is staff personal
data). The records stay on the relays; "this PC keeps only each relay's last chain head".

Filters: **Last 24 hours / 7 days / 30 days / 90 days**, Person ("Name, user name, oid or key id"),
Device ("Tether ID or uuid"), Customer, Event ("e.g. sign-in, report, search, policy-publish").
Columns: Time, Relay, Person, Event, Device, Detail, Result; "admin (signer not named)" under Person is a
request signed with the admin key alone, which names nobody ([Team](#team), "Who signed"). On events that technicians' apps
cause too (device list, removal, session audit, export) it stays "admin", because an entry may have that name; records an app reported about itself
carry a badge ("Reported by the person's app, not seen by the relay"). **Export CSV…** saves the
rows shown (cells a spreadsheet would run as a formula are quoted) and is itself recorded on the
relays, as is the Sessions export.

**The stored chain head.** Each record carries the hash of the record before it. For each relay,
Tether Manage keeps the newest record it checked (`team-audit-heads.json` in its data folder: the
hash and the time, nothing else) and at the next read checks, over the exact bytes the relay sent,
that every record since then follows the one before it, up to the relay's current head. Only a
checked chain moves the stored head.

**Only checked records are shown.** Each relay is read once, unfiltered, from an hour before the
period (or before the stored head's time, if that is earlier); the filters are applied in Tether
Manage to those very lines. Shown and exported are only the records that chain to the stored head:
back from the stored record itself (each record's hash is the `prev` of the next, so a record
changed, removed or inserted before the stored head breaks the chain there and nothing at or before
the break is shown), and on from it as far as the check found the log continuing (after a break
nothing is shown, as it is not known which side was changed). At the first read, with no stored
head, the chain back from the newest record read. Records of the period that are left out are
counted: "<relay>: N records of this period are not shown: they do not chain to the point this PC
checked, so they may have been changed, removed or inserted." With more matching records than the
limit (2000) the newest are shown. A long period reads more pages: if the record after the stored
head is not among them, use **Read further back**. What the warnings mean (in the browser they say "this service" instead of "this PC"):

| Warning | Meaning | What to do |
| --- | --- | --- |
| "<relay>: the log no longer continues from the point this PC last read (<head>…): records were removed or rewritten since. Compare with a copy kept elsewhere (the relay's journal), then accept the new state." | The records after the stored head were changed, removed or rewritten, or the relay's log was restored from a backup | Compare with the relay's journal (or the SIEM that receives it) and find out who could write the relay's data folder. **Accept the relay's state…** takes the rewritten log as the new starting point for good (it asks first) |
| "<relay>: too many records since the last read to find where the log continues from the point this PC last checked (<head>…); that point is kept. Read further back, or accept the relay's current state." | More records since the last read than one check reads (10 pages of 5 000) | **Read further back** (100 pages); accept only with another reason to trust the relay |
| "<relay>: the log continues as far as read, but more records since the last check remain; read again to check the rest." | Checked part of the way; the stored head moved as far as checked | Read again |
| "<relay>: the log shows a line does not follow the one before it (changed, removed or inserted) (<day> at byte <n>)." and the like | The relay's own check of its files found a break, an unreadable or cut line, or newest lines that are not the ones it wrote last | As for a rewritten log; a cut line can also come from a crash of the relay |
| "<relay>: records were dropped (…)." | The relay could not write some records (queue full, log at its size cap, write error) and says how many | Check the relay's disk and `TEAM_AUDIT_MAX_MB`; the requests themselves were served. For **This service**: its disk and `AUDIT_MB`; changes were refused meanwhile |
| "This service: the lines last checked here are older than the log is kept (AUDIT_DAYS) (…)." | Nobody read the log for longer than it is kept. Only for the service's own log, whose age limit is known here; a relay that removed old days still gives the first warning | Nothing. The check starts again from the lines there are |
| "<relay>: the relay found a gap in its chain at start (…)." | At start its files no longer reached the head it had written | As for a rewritten log |

The chain shows a change only to someone who kept an earlier head: whoever controls a relay can
rewrite its whole log after the last head anyone kept, or stop logging. Tether Manage keeps one head
per relay on the PC where it read; forwarding each relay's journal to a separate SIEM keeps a copy
the relay cannot change ([SECURITY.md](../SECURITY.md#team-access)). The check reads from an hour
before the stored head's time, so a record answered more than an hour after its request came in
would read as a break.

## Team

Tether Manage › **Team** edits the **signed team document** the relays admit staff by
([api.md](api.md#team-technician-endpoints), "The signed team document"; security:
[SECURITY.md](../SECURITY.md#team-access)): "The signed team document: staff sign-in, what each
directory role may do, the deny list, and key entries for services and break-glass." Key holders
and policy editors read it; a key holder signs and publishes it (**Sign and publish…**), a policy
editor proposes changes (**Propose…**, [Proposals](#proposals)).

The page loads the document from every relay (`GET /api/admin/team`), checks its signature, shows
the newest and names a relay that serves an older one ("<relay> serves an older team document.
Publish to bring every relay to the one below.") or does not answer. Unpublished changes are kept
while Tether Manage is open; **Reload from the relays** asks before it discards them. As with the
policy, publishing is refused when the relays serve a newer document than the one the changes were
compared with; the review then lists the changes against that one. A relay that serves another
document with the same serial is named, and the review lists the changes against that one too.

- **Staff sign-in**: the provider's settings (issuer, tenant, audience, client id, scope) and
  **Sign-in only**; what to enter: [sign-in.md](sign-in.md#the-team-document-in-tether-manage).
- **Directory roles**: app role values of the directory and what each grants: team permissions
  (`write`, `audit`, `sbom`, `agent`, customers) or one Tether Manage role ([Sign-in and
  roles](#sign-in-and-roles)). **Add the standard roles**, **Add role**. Grants of a person's roles
  add up; with no roles nobody can sign in.
- **Deny list**: object ids (`oid`) refused a sign-in; their sessions end on each relay as soon as
  it gets the document.
- **Key entries**: apps that work with their own key instead of signing in: services (the bridge,
  scripts; **Service entry**, which keeps working with sign-in only), break-glass technicians, and
  the technicians of the old roster until everyone signs in. Columns: Name, Fingerprint (first 16
  hex digits of the key's SHA-256, e.g. `630D-CD29-66C4-3366`), write, audit, sbom, agent,
  Customers, Service. **Add key entry**: paste the public key the app shows under Team, with a
  name, and compare the fingerprint with the one the person reads out from their app (on the
  phone, not through the channel the key came by). A new entry gets `sbom` and every customer
  (`*`), nothing else; with Tether Manage roles it gets only these.

### Tether Manage roles of a key entry

From 0.8.0 a key entry can have one or more [Tether Manage roles](#sign-in-and-roles), for a person who
works in Tether Manage with an own key, a local account of the [service](manage-service.md#accounts), instead of signing in with the organisation's
account. Such an entry reads, operates and proposes on the relays exactly as a signed-in person with these roles; it
never signs or publishes. It has no team permission (the switches and customers of its row are off), so a technician needs
another entry. It has no end date: it works until a document without it is published, so give Operator and Key holder
sparingly. With **Sign-in only** it works only as a service entry.

Set the roles in **Add key entry**, or later with **Manage roles…** under the name. The review marks them as security-relevant;
Key holder needs the tick for the KeyHolder mapping. To take the person's access away, remove the entry: one without any role
is a technician entry, which sees the device list and the shared tags and can create invitations, so the dialog does not save
an entry whose last role was taken away.

**Update first, then publish the first such entry.** Versions before 0.8.0 do not know the field and refuse the whole document:

1. Update **every relay** to 0.8.0. An older one answers 400 and keeps its old document, so removed people would still have
   access there. The review names the relays that are too old.
2. Update **every copy of Tether Manage**, on every key holder's and policy editor's PC. In an older one the Team page no longer
   opens once every relay has the new document; an update makes it work again. Tether Manage cannot see
   which copies exist, so the review of the first such document waits for your tick.
3. Then publish the entry, and publish again until **every relay** has it. While one relay still serves the old document
   (it was offline, or it refused the new one), an older Tether Manage opens that one and can publish it with a higher serial. That
   undoes the new document on every relay it reaches: the entry, but also people removed or denied in it.
   The apps (Tether, TetherQS) need no update.

To go back to an older version, first publish a document without such entries
([updates.md](updates.md#mixed-versions-and-the-order-of-updates)).

### Permissions, plain roster and who signed

| Permission | Allows (relay-enforced unless marked) |
| --- | --- |
| (member) | Host list, health summary, reports and history, shared tags (read) |
| `write` | Change the shared tags; link and unlink agents, allow a claim, remove a device |
| `audit` | Read the session audit log of one device at a time |
| `sbom` | Software lists and the software search (the app hides them without it) |
| `agent` | Install or remove the health monitoring agent in a session (checked by the technician's app; the remote computer decides by its own policy). Has an effect only in apps built with [the switch](health.md#the-build-switch) |
| customers | Only devices with these customer references (`4711`, `47*`; `*`: every device, also those without one) on every status route, in the summary and the search, and in the session history. The device list and the shared tags stay the whole team's |

**From a plain roster.** While the relays still serve the plain roster of a Tether Manage before
0.7, the page shows the document it becomes ("The relays still use a plain roster. Below is the
first team document it becomes (every entry keeps today's rights); signing and publishing it
switches the relays to signed documents for good."): every entry with `sbom`, `agent` and every
customer, and the review lists every entry and role as added. Once a relay has accepted a signed
document it refuses plain rosters (`409`), also after a restart. A relay without the relay update of release 0.7.0
(`GET /api/team/config` answers `404 not found`) refuses the signed document: update the relays first ([sign-in.md](sign-in.md#release-order)).

The review before publishing lists the changes in words, security-relevant ones first, and needs a
tick for a change of the sign-in settings or of a KeyHolder mapping ([Proposals](#proposals)). It shows every added,
replaced or removed key with its fingerprint, in the same form as the table. A name that gets another
key, a new one or one of another entry, reads "<name>: key replaced, <old fingerprint> → <new fingerprint>" and is
security-relevant. A document with an added or replaced key needs a second tick: that you compared the fingerprint with
the person. A change of roles or permissions alone does not need it. The
review, and the policy review, shows values without format characters (direction marks and
overrides, zero-width) and line separators; names, the sign-in settings and policy text values
that contain them are refused anyway (by Tether Manage and the relays), so a value cannot read as
another one. Only the texts people read (`customer.title`, `customer.welcome`, `recording.consent-text`) may
contain the two joiners (U+200C, U+200D) that some scripts and joined emoji need; the review marks such a
change "(contains invisible joiners)". The serial is one above the highest live one and above this PC's own newest. The result is shown per relay as for everything else:
"Each relay only knows the document it was given: a relay that does not get this one keeps the old
entries and roles." A removed key entry, and a person on the deny list, is locked out at once on
every relay that got the document; a relay that missed the publish still lets them in, so publish
again until every relay has it.

What the admin signature does: other relays, technician apps and Tether Manage can check the
document against the admin key, so nobody can hand them a forged one, and a relay never goes back
to a lower serial by a publish. What it does not do: whoever can write a relay's data folder or its
`ADMIN_PUB_KEY` decides who is a member on that relay; the relay itself enforces the permissions,
so it must be trusted.

**Who signed, in the team audit log.** A publish (policy, team document, server keys, releases,
download page, custom apps) is signed with the vault's admin key, so its record names the admin
key (`admin`), never a person. When a key holder is signed in, Tether Manage then removes the
proposal it published with the person's own session key: that `proposal-delete` record names the
key holder, the proposal (`kind`, `id`, `serial`), its author (`author`, `author_key`, `author_oid`) and
`same_person` (true: the key holder published their own proposal, with no second person checking it; null: not known, as when either of them used the admin key alone). A
**break-glass** publish (nobody signed in to Tether Manage, the keys alone) is recorded under the
admin key only, with no person named: who did it is known only from who holds the vault and its
passphrase.

Restoring a backup of a relay ([deployment.md](deployment.md#backup-and-restore); here `team/` in
`/var/lib/tether-api`): an older
`team.json` is in force again after the restart, and its serial becomes the floor (a document with a
serial between the restored one and the newest is accepted again), so publish the current document
afterwards from the PC that published it last. That PC keeps every team document it published
(`team/published/`): when every relay serves an older serial than its newest, **Team** loads this
PC's copy instead of the relays' and says so ("The relays serve team document serial M but this PC
published serial N: a relay lost its document or was rolled back to an older one … Below is this
PC's copy of serial N; sign and publish it to put it back. …"), changes and proposals are reviewed
against that copy and also against the live document, which another key holder may have published after
the rollback, and **Sign and publish…** is offered without a change. A publish takes a serial
above both the relays' and this PC's newest. Another PC sees only the restored document: publish
from the one that published last, or compare the members and deny list with what they should be. A backup from before any signed document (a `roster.json`, no `team.json`) brings that
plain roster back, and plain rosters are accepted again until the next signed document.

The bin in a technician's row removes them from the team document and the access list in one step. Where no access list
decides, a known password still opens a computer. All steps: [A technician leaves](technician-leaves.md).

### Who may connect to which computer

From 1.0 a second signed document, the **access list**, says which technicians may connect to which computers. Its card
is on the same page. Without a list nothing changes: whoever knows a password, or is accepted, gets in.

The computer decides, from its own copy of the list, on every way in: through a relay, directly or in the local network.
The technician's app proves its key for each connection ([encryption.md](encryption.md#7-what-each-side-knows-about-the-other)).
The proof comes on top of the password or Accept and never replaces them. Only a key holder in Tether Manage on the PC can
sign the list; the [service](manage-service.md) shows it.

- **Organisation**: the name on the Accept card, "Verified: Anna Berg, Example IT".
- **May connect to**, per key entry: **No computer**, **Everything**, or **Chosen groups**, which are the groups of the
  policy. `acme*` means every group whose name begins with "acme", so also "acmex"; the dialog shows what it covers now.
  A computer without a group belongs only to people with **Everything**, also a reinstalled one until you assign it.
  Someone who only signs in with the organisation's account needs a key entry too: add one with every right off.
- **Terminal**, a tick in the same dialog, off for everybody: the person may open a command line on the computers of their
  area where the policy allows it (`permission.terminal`, off). The review names it as security-relevant when you give it, and
  when the area of somebody who has it grows. The other half is [below](#allow-a-terminal).
- **Who gets in**, for computers with Tether and with TetherQS, with an own line for groups. The first line that fits counts:

| Setting | Listed, computer in their area | Everybody else |
| --- | --- | --- |
| **Everybody, as before** (`off`) | Password or Accept; the card says "Verified" | Password or Accept |
| **Listed staff; others after Accept** (`accept`) | Password or Accept | Somebody at the computer has to click Accept, also with the right password. Where only passwords are allowed (`security.approve-mode` = `password`) they are refused |
| **Only listed staff** (`required`) | Password or Accept | Refused before any password or question |

For computers without a user take **Only listed staff**. Where somebody sits in front of the screen, **Listed staff;
others after Accept** is enough, but that person can be talked into a click.

**Set it up in this order:**

1. Update every relay, then every copy of Tether Manage, then the technicians' apps, then the computers.
2. Publish the list with names and areas and **Everybody, as before**. Nobody is refused; the cards show who is verified.
3. Wait until the computers report it (the card and **Devices**), and look for people who still connect without "Verified".
4. Make one test group stricter, then the others. When a stricter list arrives, sessions that no longer meet it end.

**Before "Only listed staff" can be published** Tether Manage insists that the present list is on every relay and
that at least two keys may connect to everything. Keep the second one on a spare PC that is locked away: if the only
technician with such a key loses the laptop, no computer lets anybody in until a new list is published. The card says when such a key was last used at
a relay, and warns after 90 days. Taking keys away is always possible: with fewer than two left the review warns, and with none it asks for a tick.

**What it cannot do:**

- Computers before 1.0 check nothing. The card says how many there are. Technicians whose app is older than 1.0 cannot prove
  who they are, so **Only listed staff** refuses them.
- A change arrives at the next policy check, normally within 15 minutes (`policy.fast-apply`: one minute). Relays can hold it
  back but not forge it: a computer asks every relay, and technicians' apps bring the newest list along when they
  connect (up to 96 KiB; the card warns above that).
- What the computers report comes through the relays: a relay could invent it, and anybody can report a made-up
  computer. Reports without a signature, or with another key than another relay knows, are not counted.
- The policy bundle is limited to 256 KiB. By calculation, about 3,700 computers can be assigned to groups.

**If everybody is locked out**, publish a list with **Everybody, as before**. Computers fetch it over HTTPS, nobody has to
connect to them. A policy set on the computer itself (Group Policy) cannot change the list. If the admin key is lost
without a second one built into the apps, no new list can be signed; people who are listed keep their access.

### Allow a terminal

From 1.0. Nobody can open a terminal on any computer until both are published:

1. **Team > Who may connect**: publish an access list, with the tick **Terminal** for the people who need it. **Everybody, as
   before** is enough as setting.
2. **Policy**: switch `permission.terminal` on for a group of computers, such as `servers`. It works only where Tether runs with
   unattended access: the Windows service, on a Mac both launchd entries. TetherQS always refuses.

So "a terminal only on the servers" is one tick and one group. Everybody with the tick can then do in the background what the user signed in
there can do; with a Windows administrator's name and password, everything. Give it to few people.

- To take it away, remove the tick or switch the policy off. Open terminals end about a second after the computer has the change
  (next policy check, normally within 15 minutes).
- **Sessions** shows who opened a terminal, where, how long, and whether with **full rights**. Commands and output are not
  recorded. For that, switch on PowerShell script block logging on the computers by group policy.
- Where the signed-in user is the built-in Administrator or UAC is off, only the Windows login opens a terminal.
- What remains possible: [SECURITY.md](../SECURITY.md#terminal-10).

## Releases

**Publish the latest builds** is the usual way to release: **Choose…** the build folder once
(e.g. `dist`, searched two levels deep, so `dist/windows`, `dist/quick` and `dist/macos` are
found; the folder is remembered). For each app and platform it shows the newest build in the
folder and the highest version the relays publish on the channel. **Publish N new builds…**
signs every newer build, uploads it to every relay (not mandatory, not forced, no minimum
version) and, on `stable`, then rebuilds the download page with its saved title and text. Its
review sheet sets the **Rollout** and **Security release** for all of them, as the form below
does (see "Rollout" there). A macOS technician build without its `.dmg` next to it is skipped
and marked. Use the form below for mandatory, forced or minimum-version releases.

While it publishes, the progress replaces the review (notes, rollout and the relay list can no
longer change, so they are hidden; Cancel stays at the bottom). It shows the build being signed, then one line per relay (**Relay 1 of
2 · host**, the file, a progress bar with MB sent and percent, "waiting for the relay to confirm"
once a file is sent, "files uploaded, waiting for the other relays" when it has them all): the relays get the files **at the same time**, so a slow or silent relay
does not hold up the others. Below that, every build × relay that has finished, failed ones with
their error as soon as they fail. The same progress shows for **Sign and publish** and **Publish
to missing relays**. The result lists per relay what it now publishes, or every error there.

**What the result shows.** Per relay, what actually happened, in order: files uploaded, then the
signed release index written (from here the release is **live** on that relay: devices from
0.5.24 on update from the index), then the legacy `latest.json`. A relay whose index was written
but whose `latest.json` write failed is **live with a warning** (a check mark, "Live (release
index)", and in orange "release index written, so it is live here; legacy latest.json not
updated: <error> Older apps (before 0.5.24) do not see this release yet; run Publish to missing
relays later"); it is never reported as not
published, and when every relay ended like that the publish is a success with warnings (the
result screen opens, not an error on the review screen). The summary line is "Published on every
relay", "Live on every relay. Some need attention", "Not every relay has it" or, after a Cancel,
what is live (below). For **Publish the latest builds** each relay row names every build that
went live there and, one line per build, every build that did not with the reason (failed,
skipped because the relay did not answer, cancelled); the summary names where each build is live.
A build that fails on every relay is split per relay: each row shows only its own relay's error.
The toast matches: "Released X to channel" only when every relay has it, otherwise "... on 1 of 2
relays only", "... some relays need attention", "Too late to cancel: X is live on 2 of 2 relays"
or "Cancelled after <build>".

**Cancel** stays available while publishing; only the button stops it (Escape and a click beside
the sheet do nothing while it publishes: a click to bring the window to the front once cancelled a
whole run). Until the first relay starts writing
the signed release index, it stops the publish: the uploads and copies in progress end at once,
and the steps after them (CDN, index read and check, index write) are not started. Nothing is
published (no release index, no `latest.json`; files that already went out stay unused until the
next publish or a clean-up), the result says "Cancelled. Nothing was published", and the remaining
builds are not started (also when Cancel is pressed just as the next build starts: all builds of
one press of Publish share a run id). Once an index write has started, the publish is not rolled
back (an index cannot be taken back: relays only take a higher serial, and a "rollback" would
itself be a new publish): it finishes the index and `latest.json` on the relays it reached, every
step bounded as below, then shows **"Cancel came too late"** with a **Cancel** line "Too late to
cancel: <release> is live on <relays>" (also when `latest.json` then fails or stalls: the index
made it live). To stop devices installing it, **Halt** it under Rollouts. The automatic clean-up
does not run after a Cancel, also when Cancel is pressed while it reads the relays: its
**Cleanup** line says "skipped: Cancel was pressed, so no old versions were deleted. The release
stays live". In **Publish the latest builds**, Cancel between two builds keeps the builds already
live and says so: "Cancelled after <build>; <build> is live on every relay. The builds after it
were not published." Publish to missing relays works the same way per relay:
a relay whose index write had not started gets "Cancelled. Not published on this relay"; one that
was already writing finishes and is named in the "Too late to cancel" line.

**A relay that stops answering during a publish** fails on its own, while the others go on:

| Limit | Value | When |
| --- | --- | --- |
| First answer of a read or a small write | 10 s | everything except the file transfer itself |
| Upload stalls | 30 s | the relay takes no data for 30 s while a file goes out |
| Answer after the upload | 30 s | after the last byte the relay checks the signature over the whole file and stores it; a 200 MB release took 1.0 s on a local relay (`apps/desktop/e2e/hang-e2e.mjs`), so 30 s leaves room for slow disks |
| Download (copy for Publish to missing relays, CDN re-read) | 10 s to the first byte, then 30 s without data | the next relay that publishes the file is tried; a relay that failed once is not asked again for the other files of that copy (a 4-file mac release with a stalling first relay: one 30 s stall, not four) |
| Whole transfer | 30 min | a slow link: about 1 Mbit/s for 200 MB |
| Cloudflare API (CDN) | 30 s to the answer, uploads as above | |

A relay whose release index cannot be read before signing (no answer, or an error) gets no files,
because they could not be compared with what it publishes: with one silent relay a publish takes
about 10 s longer and ends with that relay's error and the others published. One that goes silent
later costs about 40 s (30 s answer limit, 10 s for reading the release index). An index that no
trusted admin key verifies on a relay you publish to stops the publish before anything is signed.
**Publish the latest builds** leaves a relay that did not answer for one build (also when the build failed on every
relay) out of the next builds and the download page, listed there as "skipped (not reachable)", so
several builds cost that wait once. A left-out relay is only asked which version it publishes (at
most 10 s per build), not for the custom apps a custom download-page template shows. Ticking
"Publish to the others anyway" leaves only that wait.

**What devices get** lists every channel × app × platform with:

- **Latest**: the highest version uploaded to any relay (from `GET /api/admin/releases`);
- per relay, what its public `latest.json` publishes: **Published · latest**, **Older · 0.3.1**
  (devices on that relay get the older version), or **Missing on <relay>**.

**Publish to missing relays** copies the release from a relay that publishes it (artifact, `.dmg`,
signatures; nothing is signed again) to the others, and writes each one its own `latest.json`
pointing at itself. A relay whose release index is older also gets the newest signed index, but
only after it has every file that index names: the files of other releases it lacks (for example
everything published while it was down) are copied to it first (with their signatures), from the
relays with the newest index. If one of them cannot be copied, that relay gets neither the index
nor `latest.json` and its result says which file was missing: an index never points devices at a
file their relay lacks. If no relay publishes the latest version yet, publish it with the form; if
relays did not answer, the error names each of them ("not reachable (…)") instead of "No relay
publishes …".

When relays were left out of a publish ("Publish to the others anyway"), they get no
request but the version check before signing: not the publish, not the download page that follows it, and not **Clean up after each
publish**, which is skipped for that publish ("relays were left out …, so nothing was deleted
anywhere"), as with a relay that does not answer.

**Sign and publish a new release** signs a file with the updater key and, after the review sheet,
uploads it to every relay. One failing relay does not stop the others; the result shows each one.

| Field | Meaning |
| --- | --- |
| File | Windows: `Tether_<version>_x64-setup.exe` (technician, NSIS) or `TetherQS-<version>.exe` (customer). macOS: `Tether_<version>_universal.app.tar.gz` (technician; the `Tether_<version>_universal.dmg` from the same folder is uploaded with it) or `TetherQS-<version>-universal.zip` (customer). App, platform and version are filled in from the file name. |
| App | Technician app or customer module |
| Platform | Windows (`windows-x86_64`) or macOS (`darwin-universal`, Apple silicon and Intel) |
| Version | Must equal the version built into the file (`0.3.1`, `0.3.1-test`). A wrong version would make clients offer the update again after installing it, so Tether Manage refuses a file whose name or (Windows) built-in version is another one, and a file that shows none. It also refuses a version that is already published with other bytes, and asks for a tick before it publishes a version lower than the one in the newest release index (not when that one is halted). |
| Channel | 1–32 lowercase letters, digits or dashes. Devices use the channel from policy `update.channel` (default `stable`). |
| Release notes | Shown in the update card |
| Mandatory | Sessions are blocked on older versions until this one is installed |
| Minimum version | Versions below it are blocked, whether or not they can update; not while the release is halted. It cannot be above the release's own version ("The minimum version … is above this release (…)"): no device could reach it. |
| Forced | Installed without asking after `update.restart-seconds` |
| Rollout | How fast devices get it, signed into the release index (each device has a stable bucket 0–100 per release and installs once the ramp passes it). **Standard**: 1 % at once → 10 % after 1 h → 50 % after 6 h → 100 % after 24 h. **Fast**: 10 % → 100 % after 1 h. **Immediately**: everyone at once. **Custom**: the share at once (1–100 %), then the hours from publishing until 10 %, 50 % and 100 % (fractions allowed, e.g. 0.5; at most 720 h = 30 days; each step later than the one before; steps the first share already reaches are left out). The last choice is remembered for both forms (`settings.rollout`). **Everyone now** under "Rollout" in the release index list ends a ramp early. |
| Security release | Skips the rollout: every device gets it at once |

Upload order, so that clients never see a manifest pointing to a missing file:

1. the artifact, to `download/<channel>/<app>/<platform>/<file>`
2. `<file>.sig` (macOS technician: then the `.dmg` and its `.sig`)
3. `latest.json`, last. The current `latest.json` is read first; entries of other platforms for the
   same version are kept. Each relay's manifest points at that relay's own files.

macOS builds: [macos.md](macos.md).

**Releases on the first relay** lists what is under `download/`, one line per release (channel,
app, platform, version, number of files, size). Open a line for its files: installer or archive,
`.sig`, the TetherQS `.exe.gz`, and for the macOS technician app the `.dmg` with its `.sig`. Each
folder's `latest.json` has its own line. **Delete release** removes all of a release's files on
every relay after a warning; a single file can be deleted from the opened line. The relays refuse
to delete the published release (the version in the release index or `latest.json`),
`latest.json` and `releases.json`: Tether Manage then asks a second time (**Delete anyway**) and
only then sends the forced delete. The server refuses uploads that would leave less than 2 GiB
free.

**Rollouts** lists the releases of one channel's signed index with **Halt**, **Resume** and the
ramp controls (**Everyone now** asks "Offer … to everyone now?"). A control acts on the channel
of the table it is in, also when the channel field was changed since. When the new index did not
reach every relay, a sheet "… not on every relay" lists each relay's result: devices that ask a
relay marked failed still get its old release index, so do it again once that relay answers. Under the
ramp stands how many of the devices that checked in during the last 24 hours run the version or a newer
one, and how many report a failed update; **Devices** filters by the update state.
While a relay that may hold a newer index does not answer, or every relay serves an older one than
this PC published, Resume and Everyone now are refused;
Halt always goes out to the relays that answer (see "A relay that may hold a newer index").

### Cleaning up old releases

Every publish adds a version to every relay; nothing removes them by itself. Above the list:

- **Keep [2] older version(s) besides the published one** (0-20, saved in the settings).
- **Clean up after each publish** (off by default): after a successful publish Tether Manage runs
  the clean-up below with that number, without asking, and adds a **Cleanup** line to the
  publish results ("Cleanup: 3 old versions deleted, 104.7 MB freed per relay").
- **Clean up old releases…** opens the review sheet. Every relay computes its own plan
  ([api.md](api.md#release-clean-up-post-apiadminreleasesprune)); the sheet merges them by channel ›
  app › platform. A version is offered (ticked) only when **every** relay that has it would delete
  it; kept versions are greyed with the reason: in the release index (also a halted rollout),
  published (`latest.json`), newer than published, kept as an older version, download page, on the
  CDN (every version in this PC's `cdn-assets.json` is kept, the next CDN deploy needs it), or
  uploaded in the last 24 h. A version only one relay protects says on which. The top line shows
  what the ticked versions free per relay; **Select all / none** for the sheet and per folder.
  **Delete N versions** asks once. Tether Manage then computes the plan again and sends only the
  versions that plan still offers, and each relay checks again and deletes only what it would
  still delete (a version published in between is kept). The results show per relay what was
  deleted, kept or already gone. If the relays hold different release indexes the sheet says so:
  a lagging relay keeps its older version, so publish to the missing relays first.

**A relay that does not answer** (10 s) blocks the clean-up on every relay: the sheet names it
with its error, shows what the relays that answered would delete ("Would be deleted once every
relay answers") and offers nothing. Reason: a version is deleted only when every relay that has it
would drop it, and a silent relay's state is unknown; deleting on the others alone would leave
the relays different with no way to check. Run it again once the relay answers, or remove the
relay from the list. A delete sent anyway returns one result per relay ("not reachable" for the
silent one, "nothing deleted: … does not answer" for the others); **Clean up after each publish**
adds "Cleanup: skipped: … does not answer, so nothing was deleted anywhere".

Only whole versions are deleted; `latest.json`, `releases.json`, the download page and unknown
files are never touched. A relay without the clean-up (tether-api before it) answers "update its
tether-api first". Each relay logs every run in `/var/lib/tether-api/release-prune.jsonl`.

How clients handle these flags: [updates.md](updates.md).

## Download page

**Design: Standard (built-in) | Custom HTML.** Standard (the default) is the generated page described
here. Custom HTML publishes your own template with `{{tether.…}}` placeholders for links, versions,
sizes, checksums and notes: see [download-page.md](download-page.md).

Standard generates a self-contained page (no external resources, light and dark) and publishes it as
`https://<relay>/`. Settings: title, introduction (empty line = new paragraph), and which apps to
offer. The page has a Windows and a macOS section, each with one card per offered app: one
**Download** button for the file a person needs (Windows installer, macOS disk image, TetherQS),
all buttons at the same height. Signatures and updater archives are not on the page (they are for
the updater; see Releases).
A small inline script detects the visitor's OS
(`navigator.userAgentData.platform`, else the user agent), shows that section first and marks it
"Your computer"; the **Windows / macOS** switch shows the other. On a phone or tablet a line says that the
programs run on Windows and Mac computers. Without JavaScript both sections
are shown and the switch jumps to them. An app without a stable release for an OS shows "Not
available yet". The links point to the current **stable** release; **Publish** fails only if no
offered app has a stable release on any OS. When the current release is halted, the page links the newest
older one that is still on the relays, was not halted itself and is not below the release's minimum version. Republish the page after every release (file names
contain the version) and after changing the texts. **Publish…** opens the review sheet and
uploads the page to every relay; its links are relative, so each relay serves its own files
(publish releases to every relay first): a relay that lacks a linked file keeps the page it has, and the
result names the file. When only some relays took it, the message says so
("Download page published on 1 of 2 relays only"). The file names come from the relays' unsigned
`latest.json`: a release is linked only when the name there is exactly the name Tether Manage
publishes for that app, platform and version. The preview in Tether Manage shows the page without its
script (both sections); its links and the switch do nothing there, and **Preview** always redraws it.

## Custom apps

A custom app is a TetherQS download for one customer: their name, logo, accent colour, welcome text
and customer-module settings, signed with the admin key and appended to `TetherQS.exe` by the relay
when the private link is used ([api.md](api.md#custom-apps-branded-tetherqs-downloads)). The same
link serves macOS: a Mac browser gets the TetherQS zip with the app named
`<Name>-Support [<mac id>].app`, which fetches its signed profile at the first start
([macos.md](macos.md#custom-apps)). Nothing to do for the admin beyond publishing a macOS TetherQS
release in the app's channel; `<link>/mac` and `<link>/windows` choose a platform explicitly.

**New custom app**:

| Field | Meaning |
| --- | --- |
| Name | Window title / company name, and the download's file name (`<Name>-Support.exe`, `<Name>-Support.zip`). 1–64 characters. |
| Logo | PNG, JPEG, SVG or WebP; scaled in the app to at most 256 × 256 px and 96 KiB (PNG). Empty: Tether logo. |
| Accent colour | `#rrggbb`. Empty: the policy's `customer.accent-color`. |
| Welcome text | Up to 400 characters. Empty: the policy's `customer.welcome`. |
| Update channel | Which TetherQS build the link serves (default `stable`). |
| Link valid for | 1–366 days, default 30. |
| Settings | Customer-module features with the same editor as the policy. Order on the device: defaults < customer profile < custom app < group < machine policy. A custom app's setting is ignored for a feature the profile locks, so a custom app cannot switch on what the policy locks. |

**Review… → Create** gives the app a random id, a new 256-bit link token (`custom::new_token`),
signs the profile and stores it on every relay with the same token, so the link
`https://<first relay>/q/<token>` works on any relay. A copy (with logo and settings) is kept in
`custom/<id>.json` on this PC.

**The link is private:** anyone who has it can download the app until it expires. It is not listed
anywhere and cannot be guessed; unknown, expired and revoked links get the same "not found". Send
it only to the customer it is for.

The list shows logo, name, link (copy), expiry, downloads and status. **Edit** changes the app and
keeps the link (tick "Issue a new link" to replace it), **+30 days** extends the link, **New link**
replaces the token (the old link stops working at once), **Revoke** deletes it on every relay.
A relay that missed one of these is named under the status ("not on this relay", "still has another
link", "not revoked yet"); **Bring up to date** (after a revoke: **Finish revoking**) sends it this PC's copy with
the same link. A revoke that reached no relay changes nothing: do it again. If the app was revoked on another PC meanwhile, use **Revoke** instead.
Downloaded apps keep working after a revoke (on macOS: once started; a copy never started before
the revoke or a new link starts as plain TetherQS). Apps created on another PC can be revoked but not
edited (their settings are only on that PC).

## Diagnostics tickets

1. **Create ticket** with a note (who and what, up to 256 characters). Manage picks the code and
   opens it on every relay of the server setting at once. A relay that does not answer within 10 s
   is named in the error ("Saved on some relays, but not on: …"); the code is in the list and works
   on the other relays.
2. Read the 8-character code to the user. Codes avoid ambiguous characters (no I, O, 0, 1). It is
   valid for 24 hours and for one upload.
3. The user enters it in the technician app under **Settings → Diagnostics → Send to support**, or
   in TetherQS under **Help** (title bar `?`) **→ Send to support**.
4. The ticket shows the upload size and time, whichever relay the app sent it to (the list merges
   all relays, asked at once with a 10 s limit; a relay that does not answer is named above the
   table). The folder button next to an upload (**Open the upload**) downloads it from the relay
   that has it (it must start within 10 s and finish within 60 s), lists the files and shows
   `diagnostics.json` (indented; as it was sent when that would be more than 8 MiB of text);
   **Save zip…** stores the bundle.
5. **Close** when the case is done: no more uploads with that code, and the ticket moves to
   **Archived** (note, dates, size, **Open**), kept 90 days with its upload. **Delete** (asks
   first) removes a ticket and its upload from every relay for good, active or archived.
   Close and Delete act on every relay; when one fails, the result of each relay is shown.

**One upload per code, per relay.** Each relay takes one upload per code. The apps stop at the
first relay that takes the upload, and a relay that has the code but used, expired or closed ends
the attempt. A second upload is still possible: Manage opens the ticket on every relay, so when an
app reaches relay 1 first after another upload went to relay 2 (where relay 1 never saw it), relay
1 takes it too. Manage then lists both ("2 uploads, one per relay"), each with its own button,
and Close and Delete act on both. The relays do not tell each other about uploads, so this race
stays; it needs the same code used twice within its 24 h.

**A relay that does not answer** costs at most 10 s in every view and small write (ticket,
policy, team, server keys, download page, release index, clean-up): Manage asks all relays at once,
gives up on one that does not start answering within 10 s (a small write must finish within 30 s),
and shows each relay's result. Release file uploads and copies have their own limits (see
Releases: 30 s without progress, 30 s for the answer after an upload). The policy bar keeps the last live serial after a failed check, marked "earlier check;
checking again failed: …".

Active tickets: uploads are kept 7 days, a code without upload expires after 24 h ("Expired, no
upload") and leaves the list after 7 days. States and retention: [api.md](api.md#post-apidiagticket).
What the bundle contains: [troubleshooting.md](troubleshooting.md#export-diagnostics).
