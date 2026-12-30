# Changelog

All notable changes to Tether. Versions follow [Semantic Versioning](https://semver.org/);
from 0.6.0 Tether, TetherQS and Tether Manage share one version, kept in sync in each app's
`package.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` and `src-tauri/tauri.conf.json`
(`apps/desktop`, `apps/quick`, `apps/manage`).

## [Unreleased]

## [1.0.0] — 2026-12-30

Update the relays first, then Tether Manage, then the apps.

### Who may connect to which computer
- An access list, signed in Tether Manage, says which technicians may connect to which groups of computers. The computer
  checks it itself, also in the local network; the relays cannot let anybody in. It comes on top of the password or
  Accept. Off until a list is published: without one nothing changes.
- Three settings, for Tether, TetherQS and single groups: everybody as before; listed staff, others only after Accept; only
  listed staff. Computers before 1.0 check nothing.
- Tether Manage > Team: areas per technician, what a stricter setting means before it is signed, how many computers
  report the list. "Only listed staff" needs the present list on every relay and two keys for everything.
- **Remove technician** takes a person out of the team and the access list in one step. Computers refuse them, or ask for
  Accept, after their next policy check, and end a running session.
- The Accept card and the connection window say "Verified: name, organisation" for listed technicians, and when a
  computer is not in the person's area. For everybody else the warning stays.
- Tether: Settings > Security shows which computers you may connect to. A refusal names the fingerprint to give to your
  administrator.
- Relay: stores and serves the list (`PUT /api/admin/access`, `GET /api/access`) and keeps what the hosting process of a
  computer reports about it (`access` in the device list).

### Security fix
- When the user had switched **Transfer files** off in a session, a second connection under the same session number undid that for the
  first one: files could be transferred again without Accept. It took a changed technician's program that gets in by password or
  Accept. Fixed on the controlled computer, which needs 1.0 for it.
- TetherQS started twice at once (a quick second double-click) could stay open without the reservation of its ID. If a second
  Windows user of the same PC then started TetherQS with the same stored ID (both from 0.7.0 or older), both kept it, and a session
  could reach the wrong one of the two. The second start now waits for the first and hands over to it.

### Terminal
- A technician can open a command line on a computer with unattended access (Windows service, Mac). Off for everybody: it needs
  the tick **Terminal** in the access list for the person and the policy `permission.terminal` for the computer, in every
  mode of the list, also with the right password or after Accept. TetherQS always refuses.
- It runs as the user who is signed in there; with name and password of a Windows administrator of that computer with full rights
  (SYSTEM), which is also the only way where that user's programs all have full rights (built-in Administrator, UAC off). At the login window of a Mac it is refused.
- The card and the connection window say that a command line was asked for or is open, and whether with full rights. It ends with
  the connection, End session, the right or the policy, and when the user switches the technician's keyboard off.
- The session log names the person as in the access list and the account; commands and output are not recorded.
- Tether: button **Terminal** in a session and in Advanced mode, `tether --terminal <id>`. Links, titles and clipboard codes sent
  by the other computer do nothing; pasting several lines asks first; Ctrl+Alt+Home leaves the shell for the buttons
  ([docs/advanced.md](docs/advanced.md#terminal)).

### Changed key of a computer
- Tether remembers the key of every computer you connect to, from its first answer on. If another key answers under the same ID, it stops before it sends
  a password, in a new session, a file transfer and a reconnect. There is no "connect anyway": type the first line of the
  fingerprint that the computer itself shows (Tether: Settings > Security, TetherQS: Help). The first connection to a computer
  after the update is trusted as before.
- This happens after Tether or the system was reinstalled, a configuration was deleted, unattended access was removed, or when two Windows
  users run Tether without unattended access on one PC. Updates, restarts and unattended access that the same user installs later
  keep the key. Unattended access installed by another account (a deployment tool, another administrator) gets a new one: technicians who
  know the computer are stopped once, until they have typed the new line ([docs/mass-deployment.md](docs/mass-deployment.md#windows)).
- Computers and relays need no update for this. After **Allow this device** in Tether Manage, ask for that line too.
- With `HOST_KEYS=enforce` on the relays fewer computers change their key unnoticed. If your apps have 0.7.2 or newer for four
  weeks, switch before the technicians get 1.0 ([docs/deployment.md](docs/deployment.md#changed-device-keys-host_keys)).

### Policy
- A typing error in one rule of a Windows or Mac machine policy (a wrong `state`) no longer switches the whole machine
  policy off. That rule is left out and the log names it.
- Tether and TetherQS apply a policy also when a newer Tether Manage added a field they do not know, and the log names
  everything they left out.
- The relay refuses a policy or proposal with a rule or field it cannot read; it accepted such a rule without a word.
  Tether Manage does not open or replace a policy that a newer Tether Manage wrote with something it cannot read: publishing
  again would have deleted that rule for everybody.
- Tether applies a newer policy also when it cannot store it, for example on a full disk, as TetherQS did already. Before,
  it kept the old one. Both store it as soon as there is room again.

### Releases
- `scripts/release.sh` is the way into `dist/`: it writes down version, source commit and SHA-256 of the six files, scans
  them and copies them only when all passed. A flagged file is scanned again later, the same bytes; a second build of the
  same source is refused ([docs/release-checks.md](docs/release-checks.md#malware-scanners)).
- `node scripts/release-files.mjs version <x.y.z>` sets the version in all 14 places, and the check on GitHub compares all.

### Upstream RustDesk 1.5.5
The RustDesk core moved from 1.5.3 to 1.5.5. How, and what of Tether's changes stays: [docs/upstream.md](docs/upstream.md).
- The controlled computer waits up to 10 seconds for the last message to arrive, so the reason for a disconnect, also
  by the access list, gets through on slow connections; the session itself ends at once.
- Windows: the navigation, Windows and menu keys also work in VM consoles and games.
- Mac: the service accepts settings only from the program that runs as this user's Tether, and Tether's own channel only
  the same program (installed app).
- File transfer: a file that is already there is recognised as identical although the times differ by parts of a second.
- Nothing new is on by itself: camera, privacy mode and TCP tunnels stay refused, a terminal without right and policy too.
- Windows: a setting is no longer lost when another program (a virus scanner, a second part of Tether) has the settings
  file open at the moment of saving. No temporary files stay behind then. Texts in these files now stand in double quotes
  instead of single ones; both are read, but a script of your own that searches the files may need a change.

Checked on one Windows PC (2026-12-29): the tests of Tether (263), TetherQS (103), Tether Manage (170), `tether-trust` (90), hbb_common (120)
and the core (390, without upstream's `many_channels_echo_concurrently`, [docs/upstream.md](docs/upstream.md#moving-the-pin)). With the real programs:
`disconnect`, `connect-once`, `cm-window`, `keyboard`, `terminal`, `two-windows`, `invite-real`, `key-change`, `access`, `audit`, `keyrot` and
`video-watchdog`. In a VM with the installed Windows service, test builds with keys of their own: update from 0.8.0, changed key, 2FA,
who may change settings; before the last change to how settings are stored also access list, terminal, two monitors and blocked input. Speed with two monitors: [docs/performance.md](docs/performance.md#two-monitors-at-once-100).
With the release files in the VM (2026-12-29): real sessions 11 of 11, two Windows users at once 6 of 6, 60 double starts of TetherQS,
the Windows service up to the uninstallation.

**Known: virus scanners.** The Windows files are not code-signed, and some scanners take `tether.exe` 1.0.0 and its setup for malware
(2026-12-30: Microsoft, Kaspersky, Rising, Sophos, Symantec, Antiy-AVL, Trapmine; it changes from scan to scan). Microsoft Defender with cloud protection removed the installed program,
its service and its shortcuts in our test VM. We found nothing in the setup that does not belong to our build and take it for a false alarm; the
vendors have not confirmed that. No Defender alert was seen right after publishing. Update a few computers first, best not ones you can only reach through Tether.

Not checked, because Defender removed the program: with the release files uninstalling, the silent and the administrator's
installation, the silent update from 0.8.0 and blocked input (passed with builds just before). Also not checked: the apps on a Mac, two physical monitors.

### Source code
- The network settings (`netpolicy.rs`) and the fetching of signed documents (`documents.rs`) exist once for both apps.
- The files Tether adds to the RustDesk core and relay are normal source in `patches/<name>/` instead of parts of the
  `.patch` files. `scripts/make-patches.sh` finds new ones by itself ([docs/upstream.md](docs/upstream.md)).

### Two monitors at once
- A remote computer with several monitors: a new button in the session toolbar shows another monitor in a second window.
  Both windows are live, take mouse and keyboard and belong to the same session: one password, one Accept, one log entry.
  Closing the second one ends only its picture, closing the first one the session.
- Only the technician's Tether has to be 1.0. The remote computer needs no update ([docs/getting-started.md](docs/getting-started.md#two-monitors)).
- A recording has one file per monitor. A remote computer can no longer make Tether write files, or start decoders, for monitors that it
  does not have.
- A click arrives at the pixel that was meant. On a Windows computer it was one pixel to the left and above everywhere, so at the edge of
  a monitor it could land on the one beside it. The remote computer needs 1.0 for this.
- Two people signed in on the remote computer: after a lost connection the second window sometimes stayed without a picture, and a
  single window sometimes went back to the first monitor. Fixed in the technician's Tether.

### Session notes and the monthly report
- Tether Manage > Sessions > **Monthly report**, also in Tether Manage as a service: the sessions of a month with time, technician, ticket number,
  outcome, note and duration, for one customer or all, with CSV export. A red line and the file name say when a relay lacks
  records of the month; what a computer could not report to any relay is not known.
- The CSV exports of Tether Manage also defuse a formula inside a text, after a semicolon or line break.
- Relay: stores the note a technician writes about a session in the team audit log (`POST /api/team/session-note`), where
  nobody can change or delete it before the log's retention ends; the journal gets only its hash. `GET /api/admin/audit`
  takes `until`, so a whole period can be read, and says when the relay removed, refused or cannot read records of it. A log
  line cut by a crash or full disk no longer swallows the next one.
- Tether: when a session ends, a small window asks for ticket number, outcome, note and customer. Off until the policy
  `session.note` is on; it needs relays from 1.0 and a signed team document. The session ends at once when its window
  closes, before the question. A note that no relay could store stays in the window with the reason.
- Tether, Advanced mode: **Note…** at your own sessions in a computer's organisation log adds a forgotten note or replaces one
  ([docs/management.md](docs/management.md#notes-after-a-session)).

### Invitation links
- Choosing how long an invitation is valid no longer creates one at once.

## [0.8.0] — 2026-12-27

Update the relays first, then Tether Manage, then the apps.

### Policy and passwords
- Tether and TetherQS ask every relay for the policy and the server key list; the newest signed one counts. A relay that
  is down or has an older version no longer holds back a change.
- When no relay answers, the check is repeated after a few seconds and then at growing intervals, so a computer that
  starts before its network has its policy soon after the network is up.
- The one-time password also changes when the last remote session ends. A password read on the screen during a session
  does not work afterwards; a dropped session still comes back by itself.

### German and accessibility
- The whole technician app is in German and English: home, host list, Settings, updates, health, recordings, tray
  menu, file dialogs, notifications, the administrator prompt and the Mac menu bar. It follows the system;
  Settings > Appearance > **Language** changes it for this user. Dates and numbers follow the language.
- Switches, selections and buttons can be seen in Windows contrast themes, in all three apps.
- Screen readers are told about a connection request and which device is selected in the host list.
- ID suggestions work with the arrow keys and Enter; the menu of a recent device closes with Escape.
- Error messages in the main window no longer start with an internal word such as "busy:".

### Sessions
- **Session options** in the toolbar switch sound, clipboard and file copy and paste during a session, and show the
  remote pointer. A view-only session always shows it.
- **Block remote mouse and keyboard** for Windows PCs with Tether installed. Off until the PC allows it in
  Settings > Security or by policy `permission.block-input`, which is now off by default. The menu shows what the PC
  reports. The block ends with the connection, when a second technician connects, and after five seconds without a
  sign of life from the technician's app.
- Lock and restart have texts that fit a Mac, with a note about FileVault.
- `--view-camera` and `--terminal` are refused with a message. Hosts always refuse TCP tunnels;
  `permission.tunnel` only affects versions before 0.8.0.

### TetherQS
- After a restart the technician started, TetherQS can open once more with the same ID and a new password, if the
  customer switches on "Open TetherQS again after the restart" (Windows). No start entry stays behind.
- The switch "Block my mouse and keyboard" is gone; it had no effect there.
- Links stay readable with any brand colour.

### Company networks
- Proxies that want a Windows sign-in (Negotiate, NTLM) work with the Windows account. No password is asked for or
  stored. If a sign-in is missing and not possible, Tether and TetherQS say so.
- Of several proxies in the settings or a PAC file, the first one that works is used.
- Mac: automatic proxy configuration (PAC files) is supported; a file that cannot be read is reported.
- User name and password in a proxy address may be percent-encoded.
- After a change to a network with an inspecting proxy, the system's certificate check is used without a restart.

### Tether Manage
- The released apps trust two admin keys, the one in use and a second one kept offline. When the first is lost or stolen,
  policies and releases can be signed with the second.
- Devices: assign all devices shown to a group in one step, filter by update state, and remove assignments of devices
  not seen for 180 days or listed by no relay from the draft.
- Rollouts shows how many devices run a release and how many failed to update.
- A policy over 256 KiB is named before publishing, with what takes up the room.
- A key entry on the Team page can have Tether Manage roles instead of team permissions, for people without an
  organisation sign-in. No role signs or publishes. Update every relay and every copy of Tether Manage to 0.8.0
  before you publish the first such entry, and publish until every relay has it.
- The review of a team document shows the fingerprint of every added, replaced or removed key. A name that gets another
  key is marked as security-relevant with both fingerprints. Publishing a new or replaced key needs the confirmation that
  you compared the fingerprint with the person.
- Team activity shows "admin (signer not named)" for changes signed with the admin key alone.
- One author can have at most 3 open proposals of each kind. The record of a removed proposal names its author.

### Tether Manage as a service (optional)
- Tether Manage can also run on a small Linux server of your own, for several people in a browser
  ([docs/manage-service.md](docs/manage-service.md)). It holds no signing keys: policies, team documents and releases
  from it are proposals that a key holder signs with Tether Manage on a PC.
- Local accounts: a one-time link, a password and an authenticator app. An account can do nothing until a key holder has
  added its key to the team document with Tether Manage roles. Every person works in a separate process.
- Its own audit log. Sign-ins and changes are refused when they cannot be recorded. Signed marks of the log are kept on
  the relays, `audit-check` compares a copy with them, and Team activity shows it as "This service".
- `server/manage/install.sh` installs and updates it, on a server of its own or beside a relay. It opens the page only
  for the networks you name, makes a daily backup and keeps the program before an update.
- In every Tether Manage: "Start from this" loads a waiting policy or team proposal as your own draft, a proposal a relay
  cannot read is listed and can be removed, and you are told when another proposal of the same kind is waiting.
- In every Tether Manage: removing a proposal says which relay refused, and only its author and key holders see the button.
  A busy relay is asked again instead of showing an error. The CSV of Team activity has the key id as a new last column.
- One person can make at most 300 changes, exports and opened support files an hour in the service, so nobody can push
  older days out of its log.

### Relay and operation
- Optional TLS on port 80 for networks that block 443 (`TLS_PORT_80=on` in `install.sh`, off by default).
- Install and update restart the HTTPS front end at once. The connection tracking limit also holds after a reboot.
- A relay ends the connection of a client that stops reading its answer.
- Every release has a ready-made relay archive for Linux x86_64. The Helm chart checks its settings for several
  relays.
- Monitoring works with one relay or more, also on Debian and Ubuntu. Alerts go to Telegram and/or a webhook, a
  watchdog address reports when the monitoring node itself is down, and device health alerts are optional.
- The apps and the relay archive contain the licences of the third-party software in them, C libraries included.
- Docs: an operator guide without assumptions about one installation, a page about mass deployment, and one table
  with the order of updates.

## [0.7.2] — 2026-12-27

Update the relays first, then Tether Manage, then the apps. Publish a policy with `security.user-settings` only
after that: an older relay or Manage does not accept it. After the update, set a new permanent password on Windows
PCs that several people use, and check the group of shared PCs once.

### Two-factor sign-in
- Connecting with a password to a computer that has two-factor sign-in on works: the session window and the file
  transfer window ask for the 6-digit code. Before, the session ended with "2FA Required".
- A wrong code is asked for again, also on a fast network, and a failure to send it is shown.

### Tether as a Windows service
- The password, two-factor sign-in, permissions, approval and server settings belong to the PC. Changing them needs
  an administrator: Windows asks once per change. Picture quality, codec, microphone and the one-time password stay
  free. See [docs/unattended.md](docs/unattended.md#who-may-change-the-settings-windows).
- Policy `security.user-settings` lets standard users change them as before, for PCs with
  one user. It works for the whole profile or by machine policy; a group can only turn it off.
- The service no longer gives its device key, password data or two-factor secret to the windows of signed-in users,
  and old copies in their profiles are removed.
- When another administrator's credentials were typed, a question names the change. It opens in front and can be
  answered with the keyboard.
- A change is refused with a message when the service does not answer. If the service is installed but stopped,
  Tether says that the PC is not reachable; Settings starts it again.
- A PC with the service has one device id in Tether Manage, whoever is signed in. Installing the service again keeps
  its ID, password, two-factor sign-in and trusted devices.
- Uninstalling with "Delete the application data" also removes the team sign-in from the Windows credentials.
- Tether and TetherQS check their own program file before they ask for administrator rights, and the app and its
  helper check each other. Three upstream fixes for that helper are included.

### Device keys
- Relay: when a device registers a known Tether ID with a different key, the relay counts and lists it. With
  `HOST_KEYS=enforce` it refuses the change until an administrator allows that device; the default `count` accepts it
  as before.
- Tether Manage > Devices shows IDs whose key changed. **Allow** lets one device, named by its device code, use the ID
  on every relay. Relays without an admin key are named.
- If a relay refuses this computer's ID, Tether says so and shows the device code for the administrator, or takes a
  new ID on request. TetherQS takes a new ID by itself and says so.
- `tether --set-id` also accepts the numeric IDs a relay gives out.
- Heartbeats are signed: the device list no longer changes on unsigned reports about a device that signs its own.

### Tether Manage
- After a change of the admin key, the policy, the team document and the server key list can be published again with
  the new key; what the previous key signed is marked and listed in full. The steps are in
  [docs/management.md](docs/management.md).
- The passphrase of the keys can be changed under Keys. The page says what a key backup does not contain.
- A policy or team draft remembers which live version it was started from. If somebody publishes in between, the
  proposal is marked stale, the proposer is told, and publishing it needs an extra tick. A draft saved by an earlier
  version is kept and counts as stale until it equals the live policy.
- The file address and SHA-256 values of a release proposal are shown as not verified; before signing, the key holder
  confirms that the file matches the SHA256SUMS of the build run.
- Uses the system proxy with its exceptions (Windows settings, automatic detection, PAC, `HTTPS_PROXY`, `NO_PROXY`),
  also for the staff sign-in.
- A new installation has no relay set and contacts no server until you add one. Settings that cannot be read are
  reported and not overwritten.
- Custom apps shows which relay missed a change and brings it up to date with the same link. A revoke that reached no
  relay is reported as an error.
- Publishing from a second PC keeps the files on the download CDN that another PC put there.
- A policy editor without the keys can load older policy versions that were published from another PC.

### Downloads and relay
- While a release is halted, private links and the standard download page go back to the newest version that was
  published and not halted itself, or say that there is none.
- The download page is not published to a relay that lacks one of its files.
- A private link opened on a phone says what to do; expired links and errors show a short page in English and German.
- nginx: updates and people have separate download budgets, also per address, so a rollout does not block customers.
- Prepared copies of custom apps are removed when nobody needs them any more.
- Uploads without a valid key proof and large audit log reads have limits of their own. TURN keeps a small share of
  unauthenticated requests per source address.
- Monitoring: the signalling dashboard shows changed device keys.

## [0.7.1] — 2026-12-25

Update the relays first, then the apps. Publish a policy with `connect.invitations` only after that: an older
relay does not accept it.

### Invitation links (optional, off by default)
- ID and one-time password stay the way to connect and work as before. A technician who switches on
  Settings > Security > **Invitation links** also gets **Invite customer**: a link that works for one computer and
  a limited time (1, 4 or 24 hours). The customer opens it, starts TetherQS and reads out no numbers; Tether shows
  when that computer is ready. The customer still accepts every connection. See
  [docs/invitations.md](docs/invitations.md).
- Policy "Invitation links" (`connect.invitations`): not set, each technician decides; Locked, on for everybody;
  Off, not available, and the relay refuses new invitations and ends open ones.
- A session opened from an invitation is held to the computer that used it. If another computer answers, Tether
  ends the session and says so.
- TetherQS takes the code from the name of the downloaded file (Windows) or typed under **I have an invitation
  code**, in German and English.
- Relay: the invitation page `/q/i`, its API, audit events and metrics. Only a hash of a code is stored.

### Connection and messages
- Tether and TetherQS show Ready only while the computer is registered at a relay. Without a connection they
  say Offline within seconds and come back by themselves; when the app's own background process does not
  answer, they say that instead of blaming the network.
- Connection errors say whose side they are on and what to do. Try again is offered where it can help, also
  in the file window.
- A copy that failed is reported. Messages stay long enough to be read in Tether, TetherQS and Manage.
- Windows: a `tether://` link or shortcut that is refused says why in the main window.
- Tether (Settings > Security) and TetherQS (Help) show this device's own fingerprint in the same form as the
  technician's session window, so two people can compare them, for example on the phone.
- Manage: a lasting notice when the policy draft could not be saved.

### German
- The session window, the file transfer window and the connection window on the computer being helped are in
  German on a German system. The host list and Settings stay in English.

### Session window
- **Type clipboard text** also works in console windows (Command Prompt, PowerShell, Windows Terminal) when the
  remote computer has 0.7.1. It uses the keyboard layout of that window; the limits are in
  [docs/keyboard.md](docs/keyboard.md).
- The shared clipboard works in all open sessions at the same time and keeps working when one of them closes.
- A copy of more than 4 MB no longer holds up the session: it is not sent, and a notice says to send it as a
  file. If only the picture or the formatting is too large, the text still arrives.
- Windows: copies made by programs such as PowerShell `Set-Clipboard` are sent once and no longer disturb the
  program that copies.
- When a computer cannot decode the picture as fast as it arrives, Tether asks the other side for fewer
  frames and goes back to the full rate when it can. Switching the monitor asks for a new picture only once,
  and a codec change made because the picture stopped lasts for that session only.
- The sound follows when the remote computer switches to another output device. On a Mac the sound permission
  is called "Microphone", because that is what is sent.
- Opening the chat puts the cursor in its field. Keys typed while a question is open, in the chat or in the
  Health filter no longer reach the remote computer.
- A touch or pen drag no longer leaves a mouse button pressed. With "Original size", a finger now drags on the
  remote computer instead of scrolling the picture.
- The quality menu shows the image quality saved for that computer.
- In small windows the password, error and Mac help pages scroll, and the keyboard note no longer covers
  toolbar buttons.
- A slow or unreachable folder no longer freezes the windows of the app.

### TetherQS
- Several Windows users signed in to one PC can run TetherQS at the same time, each with their own ID and
  password. If two users had the same ID, the one who starts second gets a new one and a message says so.
- If an updated version does not start, the previous version comes back and says so, also when the window is
  closed or Windows signs out meanwhile. That version is not installed again by itself until TetherQS is
  restarted. This applies to updates from 0.7.1 on.
- When an update is required or incoming sessions are turned off, TetherQS refuses before the login and tells
  the technician and the customer why. A required update counts from the start, also offline.
- Policy, update and custom app requests use the same network fallbacks as Tether.
- "Allow admin access" can no longer start two restarts at once.

## [0.7.0] — 2026-12-25

### File transfer
- Deleting a link to a folder on the remote device removes only the link, never the files it leads to
  (before, those were deleted). The dialog says that it is a link. The remote device needs 0.7.0 for
  viewers of older versions; a Windows device on 0.6.x answers such a delete with an error.
- A delete applies to the folder that was shown when its dialog opened, also when another one loads.
- A lost connection is shown and the window reconnects by itself. Interrupted transfers are queued
  again, and a file that arrived in part goes on where it stopped. A file that replaces an existing
  one starts again from its beginning. Overwrite answers are kept.
- Files that did not arrive are named (in use, no permission, a read error half way, a link, a file
  you chose to keep); the other files of the folder still arrive. A full disk ends the transfer with its
  reason. The green check means that every file arrived.
- With a remote device on 0.6.x a download still ends at the first file the host cannot read, and the
  green check can appear although a file was left out: update the remote device.
- Hidden files and empty folders inside a copied folder are copied too.
- A slow connection no longer ends a transfer after 3 seconds without an answer.
- Deleting many files reads the folder once, and what could not be deleted is named. Delete dialogs
  start on Cancel and show the full path and the computer. Folders with thousands of files open
  quickly.
- Copy and paste of files to a Mac: a paste that could not be completed is reported and leaves no
  incomplete file.
- Session log: transfers of files with unusual or very long names are recorded (needs the new relay).

### Unattended computers
- `--set-password` warns when the computer, by policy or in its Settings, does not accept the
  permanent password.
- Windows computers with Tether's service install updates themselves while no session runs and nobody
  has Tether open (Macs follow later): same signed release index, staged rollout, halt and policy as the app.
  The old version comes back when the new one does not keep hosting. Computers with an older
  version need 0.7.0 installed once by hand or with your deployment tool.
- `tether --set-password` sets the permanent password from standard input, for scripts run as
  administrator, with documented exit codes ([docs/unattended.md](docs/unattended.md)). It replaces
  `tether --password <password>`, which is refused.
- When the policy does not allow a permanent password, the computer itself refuses a new one, whichever
  program asks.
- A forced update opens the main window for its countdown when Tether is closed to the tray.
- Installing the service from a deployment script no longer leaves an invisible Tether window behind.

### TetherQS in German
- TetherQS speaks German on a German system and English on any other: the window, the Accept card,
  recording and administrator prompts, errors, update messages and the macOS permission questions.
- Texts your organisation has set (title, welcome text, recording question) are shown exactly as
  written, also when they repeat the built-in wording. To get the German version of a built-in text,
  set the feature back to Default in Tether Manage.

### Recording
- A recording that starts while another one is being collected for upload is uploaded too.
- TetherQS always shows a consent question; with the policy text off or empty it is the built-in one.
- Tether no longer freezes while a recording uploads, and a new recording can start meanwhile. Finished
  uploads are remembered after each file.
- If the file cannot be written (folder not available, disk full), the session says so and the REC sign
  goes. With recording set to "always" the session shows "Not recorded" until recording runs.
- A recording is also saved and uploaded when the other person took a while to allow it. On a Mac a
  running recording is no longer picked up, uploaded or deleted.
- TetherQS: "Recording allowed" has a switch to stop the recording, and questions of several technicians
  come one after the other. A double click on Allow answers one question only.

### Sessions, hosts and team
- Keyboard > **Type clipboard text** types your clipboard into the remote computer, for example a
  password at the sign-in screen (up to 4,096 characters; not in console windows yet).
- With several relays, switching between them no longer removes names and tags. **Remove hosts** says what
  happens for your team. **Remove from recents** can be undone for 10 seconds.
- Settings and lists are written to disk completely before they replace the old file; an empty host
  list file is reported instead of being replaced by a new list.
- Session log: when the first relay does not answer, a computer sends its records to its other relays.
  The log of a host is read from every relay, and names a relay whose records could not be read.

### Relay
- Running `install.sh` again with `ADMIN_PUB_KEY` keeps the other settings in `/etc/tether/api.env`.
- `tether-backup restore --replace-live` always saves the present state first, also when the server key
  is missing or the peer database is damaged, and replaces nothing if that fails.
- Helm chart: `api.env` passes more settings to tether-api. Values must be quoted (`"off"`).
- A release proposal must name its files with their SHA-256.
- Daily backup of the server key, settings and data (`tether-backup`, the newest 14 are kept) and a
  restore that refuses to replace a running relay without `--replace-live`
  ([docs/deployment.md](docs/deployment.md)). A restored relay offers no releases until they are
  published to it again. The update script makes a backup first and stops when that fails.
- `install.sh` works again on a machine that never had a relay, and keeps settings added to `server.env`.

### Tether Manage
- When the relays went back to an older team document, the review also lists the changes against the
  document they serve now, and publishing needs that review.
- Local copies of team documents signed with another admin key are not used, and the Team page says so.
- Nothing is signed for a release proposal that names no files.
- Window title, welcome text and consent question may contain joined emoji and the joiners Persian and
  Hindi need; the review marks a change that contains them.
- A policy or team document that another key holder published since you reviewed yours is no longer
  replaced unseen: the review shows your changes against the new version. Relays with different
  documents are named.
- The policy draft no longer starts empty when a relay does not answer or the draft cannot be read.
- Warns when a minimum version is above what the update channel offers.
- Refuses a release file that does not match its version, other bytes under a published version, and an
  index signed by an unknown key. A version lower than the published one needs a tick.
- Importing a key backup keeps the previous keys as a file and says first what the backup lacks.
- The recording setting says that "always" still asks and does not cover unattended sessions.

### Health monitoring
- Installing, upgrading, enrolling and removing a health agent **through** Tether, TetherQS and Tether
  Manage is only in builds made with `TETHER_HEALTH_AGENT=1` and is off in the normal ones: it has not
  run on a real Windows machine yet. Health data in the host list does not need it.
- No agent is supplied; [docs/health.md](docs/health.md) says so and describes what an agent of your
  own must do.
- `monitor-publish halt` and `resume` stop and continue one published agent or check-pack version. A
  halt goes to every relay that answers within 20 seconds and names the others.
- A computer that stops reporting is left out of **Needs attention** and the notifications when all
  products found on it are clients (most likely it was switched off).
- Notifications held back by the one-hour limit are shown after the hour if the state is still there.
- New alert `MonitorIndexExpiringSoon`, 7 days before `monitor.json` expires.

### Development
- The `desktop` workflow, started by hand, builds every file of a release from one commit and offers
  them with their SHA-256 sums. It publishes and signs nothing.
- Getting started: a route without a build PC, with GitHub Actions in a fork.
- One result, `checks`, for every pull request; new: browser tests, layout audit, Rust tests on macOS,
  SCTP and TURN crates, Helm chart, alert rules, and the relay against the last release
  ([docs/ci.md](docs/ci.md)). A weekly check for known advisories, a monthly one for upstream releases.
- The workflows use no signing keys, and every action is pinned to a commit.

### Security fixes (2026-12-06)

From a security review (eight reviewers, every finding checked by an independent verifier, every fix
re-reviewed). Tests pass; nothing here was tried on a real machine, a real Mac or behind a real Caddy.

- **Release upload (high):** a person with any sign-in role could publish files under `/download/`
  as the admin by signing out during the upload. The relay now remembers the session that verified
  the upload and refuses it; the audit record names the person.
- **Request heads:** the relay refuses a request head over 8 KiB per line, 100 headers or 64 KiB in
  all (`431`); the Caddyfiles cap heads at 32 KB. Before, a few dozen large requests could push the
  relay past its memory limit.
- **Device nonces:** each device key gets 20 signed requests a minute; at most 100 000 device nonces
  are kept, and at that bound only devices enrolled within the hour or holding many live nonces are
  refused; a refused enrolment keeps no nonce and every new-key attempt counts against its address.
- **Staff audit log:** after 600 audited events an hour per person, further events are folded into
  counts (a write that changes something keeps its own record), so one person cannot push old days
  out of the size-capped log.
- **Software lists:** an upload takes a slot of the global budget only after its signature
  verified; device uuids starting with `summary` are refused.
- **Desktop:** switching "Transfer files" off ends running file transfers (also in TetherQS, and
  the core refuses file actions and stops running reads while the permission is off); closing the
  connection window ends the session for good (the resume ticket is forgotten) on Windows and
  Linux, macOS unverified; Tether records the identity of the agent it installed and leaves an agent
  another program put in its place alone.
- **Tether Manage:** refuses to re-sign a release index or team document older than what this PC
  last published, even when every relay serves the older one; Team activity shows only records the
  chain check covered; format and line-separator characters are refused in names, sign-in settings
  and policy text (documents stored before still load).
- **Docs:** the Helm chart's `externalTrafficPolicy: Cluster` without `trustedProxies` turns every
  per-IP limit into one limit for all clients.

### Device health

- **Health of supported machines in the host list.** A relay can now store health reports from a
  monitoring agent, a separate program that is not part of Tether: a device enrols once with a
  short-lived token an administrator creates (`scripts/status-token.sh`), signing the enrolment
  with its own key, then signs every report with it (`Tether-Sig: device-v1`; an enrolment without
  it gets `401 enrolment needs the device's signature`, so enrolling proves possession of the key
  being pinned). The host list shows a health dot and Health,
  Products and Agent columns, finds hosts with `health:`, `product:`, `version:`, `role:`,
  `check:`, `agent:` and `since:`, and has a built-in view *Needs attention* (critical, not
  reporting, or in a link conflict). The host detail gains a Health section with the failing checks first, setup items,
  90 days of history, all checks and the raw report; a session window has a Health button; the
  export adds health fields and a CSV with one row per failing check. On Windows Tether notifies
  when a host turns critical or stops reporting, at most once per host and hour; a switch in the
  team dialog turns it off. Machines with an agent but without Tether appear as rows without a
  connect action. `role:` used to be a plain word that found tags; it now means the detected
  role (`#role:server` still finds the tag) in the search box; in tag rules all the new terms stay
  plain words as before, so shared rules tag the same hosts on older desktops.
  Needs the technician to be in the team roster. Report format, relay settings and operation:
  [docs/health.md](docs/health.md).
- **Relay (tether-api).** New routes `POST /api/status/enroll`, `POST` and `DELETE /api/status`,
  `GET /api/team/status[/<uuid>]` and `DELETE /api/admin/status/<uuid>`
  ([docs/api.md](docs/api.md#device-status-health-reports)). The relay paces the devices
  (`STATUS_TARGET_RPS`, default 10 posts per second), keeps heartbeats in memory, writes
  `seen.json`, the summary cache, the compaction of `status/keys.jsonl` and history trimming
  off the request path, caps enrolment (`STATUS_MAX_DEVICES`, default 20 000) and can switch the
  whole feature off (`STATUS=off`). A pin or revocation file it cannot read (`keys.jsonl`, `revoked.json`) locks only the status routes (503);
  sessions, policy and updates are not affected. New gauges `tether_api_status_hosts` and
  `tether_api_status_write_errors`; `/api/team/*` requests are now counted as endpoint `team`
  instead of `other`. Privacy and security: [PRIVACY.md](PRIVACY.md),
  [SECURITY.md](SECURITY.md#device-status-health-reports).
- **A second signed release index per channel, `monitor.json`,** carries the agent
  (`monitor/windows-x86_64`) and its check packs (`monitor-packs/any`). `releases.json` refuses
  these keys and `monitor.json` refuses Tether's, so the agent is never offered as a Tether update
  and Tether's release generation does not move (from 0.7.0 Tether reads it to install the agent,
  below). Publish with `scripts/monitor-publish.sh` (it runs
  `tools/monitor-publish`, which reads Tether Manage's key file); Tether Manage has no screen for
  it yet. The new `Caddyfile` and `nginx.conf` route `monitor.json` to tether-api,
  so they go out with it ([docs/updates.md](docs/updates.md#device-status-agent-monitorjson-and-enrolment-tokens)).
  It expires 30 days after a publish: `monitor-publish refresh` (`scripts/monitor-refresh.sh`)
  signs it again with a new expiry, the tool never publishes below the highest serial it ever
  published (`monitor-serials.json`), and `tether_api_release_index_expires_timestamp{index="monitor"}`
  shows the expiry.
- **Tokens can be revoked, Tether IDs are verified, devices can be removed.** An enrolment token
  now carries a random id (required; tokens without one are refused) and can be issued for one
  Tether ID (`--tether-id`): that token enrols one device, with exactly that ID. Tokens are
  revoked with `monitor-publish revoke` (admin route `POST /api/admin/status/revoke`, kept in
  `status/revoked.json`; a revoked token gets `401 token revoked`); devices that enrolled with it
  stay until removed. A Tether ID that a device names with any other token is only a claim: the
  host list shows the agent on a row of its own with "Claims to be …" and **Link to this host**,
  which a team member with `write` confirms once (`POST /api/team/status/<uuid>/link`; the relay
  records who and when, and the detail shows it with **Unlink**, which also dismisses the claim
  until a member chooses **Allow a new claim**). Nothing links by itself, and a report cannot
  change a link. Two devices linked to one Tether ID on different relays are shown as a **link
  conflict**, joined to neither. Pins from before this change keep their Tether ID only as a claim. **Remove from health monitoring…** in the Health section (members
  with `write`, `DELETE /api/team/status/<uuid>`) and `monitor-publish remove` remove a device on
  every relay; `monitor-publish devices` lists them (`GET /api/admin/status/devices`, paged) and
  `monitor-publish tokens` the issued tokens (a local journal without the tokens themselves).
  A bound token or a technician's confirmation is the word of a trusted person, not a proof by
  Tether on the machine ([SECURITY.md](SECURITY.md#device-status-health-reports)).
- **Customer reference.** An enrolment token can name a customer (`monitor-publish token
  --customer 4711`, or the 4th argument of `scripts/status-token.sh`; 1 to 32 characters
  `A-Z a-z 0-9 . _ -`). The relay sets it on the device that enrols with the token, also on one
  that is already enrolled (the journal says so). As every enrolment is signed with the device's
  own key, a token holder who knows another device's uuid and public key can neither move it nor
  create a pin for it. A token without one changes nothing, and a device
  cannot name it. The team summary, the host detail and `GET /api/admin/status/devices` return
  it; the host list has a Customer column, the search term `customer:` and the field in both
  exports; `monitor-publish devices --customer` lists one customer's devices. A relay from before
  this refuses a token with a customer: update tether-api first. Once a token with a customer has
  been used, an older tether-api can no longer read `status/keys.jsonl` and locks the status
  routes (503). It groups devices inside one
  deployment and is not a security boundary
  ([docs/health.md](docs/health.md#customer-reference),
  [SECURITY.md](SECURITY.md#device-status-health-reports)). Separate organisations need separate
  deployments: [docs/several-organisations.md](docs/several-organisations.md).
- **Software list on the relay (tether-api; off by default).** With `STATUS_SBOM=on` a device can
  upload the list of its installed software as one JSON document (`PUT /api/status/sbom`,
  device-signed; `DELETE` removes it, also while the feature is off, so a list stored earlier does
  not come back when it is switched on again) and team members read it
  (`GET /api/team/status/<uuid>/sbom`: the stored bytes, `Content-Type:
  application/vnd.cyclonedx+json`, `ETag`). The relay checks only that the document is a JSON
  object (so valid JSON that is deeply nested or not CycloneDX is stored as it is), writes it
  to `status/<uuid>.sbom.json` before the `204`, and applies, in this order: the switch (`404`),
  `Content-Length` (required, `411`; at most `STATUS_SBOM_MAX_KB`, default 512, `413`), the key
  lookup (`401` for a uuid not enrolled here), one accepted upload per device per hour, a global
  budget (`STATUS_SBOM_RPS`, default 2 per second, `429` with `Retry-After`), then the body, the
  signature (a refused one, or a body that does not arrive, gives its slot back and counts against
  the IP; 60 such failures a minute make `429` for that address on every device-signed status
  route) and the JSON check (`400` and `507 store full` after a valid signature use the device's
  hour); the total is capped by `STATUS_SBOM_MAX_TOTAL_MB`
  (default 2048, `507`). The file goes with the pin (removal, 180 days without a report). Records and files are matched at
  start and at most hourly, on a thread of its own (a list lost from `seen.json` by a hard stop is
  rebuilt from the file; one journal line per pass). A device
  may upload before its first report. The answer to a post carries `"sbom": true` when the
  feature is on, the team summary a host's `sbom: {at, sha}`, and `/metrics` has
  `tether_api_status_sbom_files` and `tether_api_status_sbom_bytes`. The technician app shows
  it in the host's Health section: a Software part with the programs in a table and a filter, and
  the device's manufacturer, model, serial number and memory; **Export SBOM** saves the document
  exactly as the relay holds it as `<host>-<yyyy-mm-dd>.cdx.json` (a document over 1 MiB is
  neither shown nor exported; when the app cannot read one it says so and still offers the export)
  ([docs/health.md](docs/health.md#software)).
  `tools/load/status-run.sh` can now upload lists for every simulated device
  (`STATUS_SBOM=on`). Operation: [docs/health.md](docs/health.md#the-software-list); wire:
  [docs/api.md](docs/api.md#put-apistatussbom-device-signed); what it holds and who can read it:
  [PRIVACY.md](PRIVACY.md), [SECURITY.md](SECURITY.md#the-software-list).
  Checked: the relay's integration tests (`server/api/tests/status.rs`, on Linux under WSL) and a
  short load run (made before both rounds of review fixes to the upload checks and the rebuild of records,
  and not repeated after them) of 5 000 devices for 240 s, once without and once with uploads at the default
  budget, on a developer PC under WSL ([docs/scaling.md](docs/scaling.md#tether-api)): 478 of 480
  uploads accepted, two `429 busy`, no `5xx`, memory about 15 MiB. Not checked: the run at
  20 000 devices with uploads, a relay on a real server, an upload by a real agent against a
  real relay (none was tried), and the 40 to 80 KiB per machine and 1.2 GB at 20 000 machines, which stay an
  estimate. The short runs failed two of the generator's own criteria (RSS at the end against a
  30 s warm-up, p99.9 of the probes against a noisy baseline), with and without uploads; they
  are not a pass.
- Checked and not checked: to be filled in at release.

### Software search in the host list

- **Find every computer that has a program.** New search term `software:<text>[@<version
  prefix>]` in the host list, quotes for spaces (`software:chrome`,
  `software:"garnet browser"@126`): hosts with an installed program whose name or publisher
  contains the text, as of each computer's last upload of its software list. It combines with every
  other term; hosts without a list, or that a relay could not answer for, match neither
  `software:x` nor `-software:x`. The desktop asks every relay on Enter or 800 ms after typing, one
  term after the other per relay, retries a busy relay up to 3 times, and says every outcome in a
  line under the search box, with a note that each search is recorded in the team's audit log.
  Saved searches with the term run when opened; in tag rules it stays a plain word
  ([docs/health.md](docs/health.md#searching-installed-software)).
- **Relay (tether-api): `GET /api/team/status/software?q=&v=`** and the switch
  `STATUS_SOFTWARE_SEARCH` (needs `STATUS_SBOM=on` and a signed team document in force at start and
  at each search). The relay now reads three fields of each software list (program name, version,
  publisher; no hardware identity) into a sidecar `status/<uuid>.sw`, written when the list is
  stored, removed with it, built for older lists by the start-up and hourly scan. Members with the
  `sbom` permission, within their customers; one `search` audit record per search with the term;
  one search at a time relay-wide (`429 busy`, not counted against the member), 6 a minute per
  member key, 60 s cache per scope, at most 2 000 hosts, 10 s budget. A device uuid `software` is
  refused at enrolment. Wire: [docs/api.md](docs/api.md#get-apiteamstatussoftwareqtextvversion-prefix-member-signed);
  what is read and who can search: [PRIVACY.md](PRIVACY.md),
  [SECURITY.md](SECURITY.md#the-software-list).
- **`check:<text>=crit|warn`**: the check must be in that state. With a `check:` term, hosts whose
  summary left failing checks out (`more_faults`) are counted under the search box.
- **Measured** (one PC, WSL2, static musl build under `MemoryMax=64M`, 20 000 devices each with a
  60 KiB list of 200 programs, 1 000 member desktops; [docs/scaling.md](docs/scaling.md#tether-api)):
  a search over all 19 900 sidecars takes 2.1 to 4.3 s (p50 about 2.7 s) against the plan's limit of
  5 s, growing with list size and fleet; building the sidecars for all lists at start took about
  350 s under load; peak memory 46.5 MiB against 42.1 MiB without the search. With one search every
  10 s the run **FAILED the load tool's own latency checks** for heartbeats and policy (heartbeat
  p99 3.29 ms against a limit of 3.03, p99.9 16.67 against 14.71); no `503` on device routes.
  Relay integration tests and the desktop's unit, Rust and mock end-to-end tests (Chromium) pass.
- **Not checked:** no real relay with real technicians and real software lists; the desktop's UI
  test was not run in WebKit (it does not run on the build PC); the desktop app itself ran only
  against a mock relay (the relay's tests replay the desktop's request, not the app).

### Staff sign-in, roles and the team audit log

- **Sign-in with the organisation's account (OpenID Connect; Microsoft Entra ID documented).**
  The desktop app and Tether Manage sign in through the system browser (authorization code with
  PKCE, redirect `http://localhost:<port>/`) and post the access token, signed with the app's own
  key, to every relay (`POST /api/team/session`). Each relay checks the token itself (RS256 against
  the provider's keys, `ver` 2.0, issuer, tenant, audience, client, time, no groups overage) and
  opens a session bound to that key for at most the token's life and `TEAM_SESSION_MAX_MINUTES`
  (60). The refresh token only in the OS credential store; renewal five minutes before the end;
  sign-out on every relay. The relays need outbound HTTPS to the provider (no proxy). Off until a
  team document with sign-in settings is published. Set-up for a tenant administrator and residual
  risks: [docs/sign-in.md](docs/sign-in.md).
- **Signed team document** replaces the plain roster: admin-signed, serial must rise; per member
  `write`, `audit`, `sbom`, `agent`, `customers`, `service`; directory roles mapped to permissions
  or Tether Manage roles; a deny list; `oidc_only`; up to 2 000 entries. The relay enforces `sbom`
  and the customer scope on every status route, the summary (one cached summary per scope) and the
  search; a device outside a member's customers answers as unknown. `kid` in `Tether-Sig` selects
  one key ([docs/api.md](docs/api.md#team-technician-endpoints)).
- **Tether Manage roles** Auditor, Operator, PolicyEditor, Publisher, KeyHolder: signed-in staff
  read and operate through the relay's admin routes, store unsigned **proposals** (policy, team
  document, release with file names and hashes only) for a key holder to review, sign and publish;
  the keys stay in the key holder's vault; the review lists security-relevant changes first. The
  Team page is the team document editor; new **Team activity** page with a chain check per relay
  ([docs/management.md](docs/management.md#sign-in-and-roles)).
- **Team audit log** on every relay (`team-audit/<day>.jsonl`, hash chain, journal copy; 90 days /
  2 GB): sign-ins, reads, searches, changes, every admin change, with person, time, device,
  customer and IP address, never contents ([docs/api.md](docs/api.md#team-audit-log),
  [PRIVACY.md](PRIVACY.md)).
- **Load**: the summary is also served gzip-compressed (20.3 MB plain, 1.76 MB gzip at 20 000
  devices) with a weak ETag that ignores `last_seen` churn; no-`kid` signature checks outside the
  state lock. Measured at 20 000 devices and 1 000 desktops under `MemoryMax=64M` (one PC, WSL2,
  loopback): heartbeat p99 0.91 ms against 0.84 ms without members, peak RSS 40.3 MiB, one
  unexplained 10 s stall in a repeat run ([docs/scaling.md](docs/scaling.md#tether-api)).
- **Bounds against anonymous sign-ins** (final review): a refused sign-in keeps no nonce; tokens
  refused before their own signature verified count against the source address; `sign-in-refused`
  records without a verified person are capped at 60 a minute relay-wide. The nonce set holds at
  most 100 000 (then `503`) and is appended to `nonces.log` per request instead of rewriting
  `nonces.json` under the lock. One proposal list (`429`, `Retry-After: 1`) and one team-audit read
  (`429`, `Retry-After: 2`) at a time; proposals listed without parsing their documents, a release
  proposal at most 64 KiB, an unreadable one listed and deletable by id; `GET /api/admin/devices`
  recorded as `device-list`.
- **Checked**: relay tests with the mock provider `tools/oidc-mock` (every refused token shape,
  sessions, deny list, `oidc_only`, Manage roles at the admin routes, audit records); desktop and
  Tether Manage unit tests against the mock and stand-in relays; one run by hand of the desktop
  code against the mock and two real relays (debug builds, WSL); one TLS key fetch by hand from
  Microsoft's public endpoint.
- **Not checked**: no real Entra tenant (registrations, group assignment, MFA, Conditional Access,
  real lifetimes, key rollover); the real Windows Credential Manager and macOS Keychain (tests use
  an in-memory store); no test of the desktop sign-in or of Tether Manage in a real window with a
  real browser; no load run with signed-in sessions. The list of checks a real tenant must pass:
  [docs/sign-in.md](docs/sign-in.md#what-was-checked).

### The health monitoring agent through Tether (only in builds with `TETHER_HEALTH_AGENT=1`)

- **Tether installs, upgrades and removes the agent (Windows).** Two new policy features:
  `health.agent` (`manual` default and exactly as before, `on-request`, `install`, `remove`) and
  `health.enrol-grant` (the layer's grant). With Tether's service its LocalSystem `--server`
  process installs the organisation's signed agent from `monitor.json` at its next policy check
  (staged rollout), raises an agent it installed that stays 48 hours below the index's
  `minimumVersion` with the agent's `upgrade`, enrols it again when the relays forgot it (at most
  once a day, and once per new grant) and removes it with `remove`; failures back off 1 h, 6 h,
  24 h. It runs only the `monitor/windows-x86_64` entry of an admin-signed, unexpired, not halted
  index at or above its serial floor, verified (size, SHA-256, minisign, trusted comment) into a
  SYSTEM/Administrators-only folder and verified again through a write-denying handle right before
  it runs; nothing from the network reaches a command line. A removal on the computer
  (*Settings › Apps*) or by a technician is never undone by policy; agents installed by hand are
  touched only by `remove`; a machine policy `health.agent` = `manual` blocks everything. State in
  `%ProgramData%\Tether\health-agent.json`, a read-only copy for Settings beside it. macOS ignores
  the features ([docs/health.md](docs/health.md#installing-the-agent-through-tether),
  [docs/policy.md](docs/policy.md#the-health-monitoring-agent-healthagent-healthenrol-grant)).
- **Linked by proof, not by a person's word.** A grant is an enrolment token with `tether_proof`
  (`make_token(…, tether_proof, admin)`; never with `tether_id`; at most 1024 characters). The
  enrolment carries `tether_proof`, Tether's signature over `"tether-agent-link-v1\n<id>\n<uuid>\n<pubkey>"`;
  tether-api asks hbbs for the ID's key (`GET /peer-pk/<id>` on the health port, loopback and
  `PEER_LOOKUP_FROM` only, IDs of 6 to 16 `A-Za-z0-9_-`) outside its state lock (setting
  `HBBS_PEER_URL`, default `http://127.0.0.1:21122`, plain HTTP, 2 s, at most 4 lookups at once)
  and links the pin with `linked_proof` (stored as `linked_token` `proof:<grant id>`, so a 0.6
  relay can still read `keys.jsonl`). New answers: `400 tether proof required`, `401 tether proof
  does not match`, `409 tether id unknown to this relay` (both counted against the IP), `503 tether
  proof unavailable`, `503 tether proof needs HBBS_PEER_URL`. The host list says "Health linked by
  Tether on that computer" ([docs/api.md](docs/api.md#post-apistatusenroll-token-and-device-signature)).
- **In a session.** **Remote actions › Health monitoring agent…** asks the remote computer and
  installs or removes the agent there (session message `Misc` 1001/1002, only with control, one at
  a time, at most every 10 s); the host's connection window says what the technician did, and the
  session audit log gets an `alarm` record of type 30 (`running` followed by the outcome when it
  takes longer than 3 minutes). An old host answers nothing ("too old" after 10 s).
- **Without Tether's service, and TetherQS.** Only on a technician's request or the person's click
  on the home card (policy `install`): Tether's window asks first, then the Windows elevation
  prompt starts the verified agent, which checks its own copy in `%ProgramFiles%\Tether Monitor`
  against the signed index it gets over a named pipe before it creates its service. No prompt by
  policy alone; refused for a session where Windows would not prompt, for 10 minutes after a no,
  where `customer.elevate` is off (TetherQS) or the machine policy says `manual`. The agent is
  linked to the asking program's Tether ID (TetherQS: its own).
- **Tether Manage.** The Health monitoring area makes the layer's grant (365 days, optional
  customer, journal `health-grants.json`), shows its state, **Renew** (the old grant is revoked on
  every relay once all of them serve the new policy) and **Revoke** (every relay at once; the layer
  goes to `manual`), refuses to publish `on-request`/`install` without a valid grant, reminds after
  unlocking when fewer than 60 days are left, and explains an old relay's `400 unknown feature`.
  Custom apps cannot carry the features. Loading an older History version without a group marks
  that group's grants revoked ([docs/management.md](docs/management.md#health-monitoring-agent)).
- **Order.** Relays first (tether-api and hbbs; an old relay refuses a policy with the features,
  the grant and the proof), then the agent 0.2.0 or later to `monitor.json`, then Manage and the
  apps, the policy last ([docs/updates.md](docs/updates.md#relay-deploy-notes),
  [docs/deployment.md](docs/deployment.md#update-the-agent-through-tether-070)). Security and privacy:
  [SECURITY.md](SECURITY.md#installing-the-agent-through-tether), [PRIVACY.md](PRIVACY.md).
- **Checked:** unit and integration tests on this PC: `tether-trust` (token flag, proof, features),
  hbbs's lookup and tether-api's proof enrolment against a stub hbbs (Linux under WSL, whole relay
  suite), the desktop backend (the manager and the elevated path with fake processes, services,
  downloads and pipes; one real named pipe and one real locked file), TetherQS's backend, Tether
  Manage's backend and front end, the desktop front end (vitest) and the mock end-to-end host list
  (Chromium). **Not checked:** nothing has run on a real machine yet: no real service install,
  upgrade or removal, no real Windows elevation prompt, no TetherQS install, no session round trip
  between two machines, no relay with a real hbbs; no macOS or Linux build of the new code (the
  Linux check stopped at a missing system package); the vendored core's own tests could not be
  built here, so the session message's logic is tested from the desktop crate; WebKit e2e not run.

### Instances: two organisations' Tether on one PC

- **`TETHER_INSTANCE`**, an optional build value (1 to 16 characters `a-z 0-9`), builds a
  technician app that installs beside the default one or beside another instance: with `north`
  it is `Tether-north` (`tether-north.exe`, identifier `app.tether.desktop.north`, link scheme
  `tether-north://`) with its own device ID, settings folder, Windows service, firewall rule,
  machine policy key (`HKLM\SOFTWARE\Policies\Tether-north`, macOS `net.tether.app.north`) and
  recording folder. Unset, the build is unchanged. It must be built together with the
  `--config` that `scripts/instance-config.sh` prints; the `desktop` workflow (repository
  variable `TETHER_INSTANCE`) and `scripts/build-macos.sh` do both and rename the files to the
  usual `Tether_<version>_…` names. The installer hooks name the app through `${PRODUCTNAME}`
  only (`scripts/check-hooks.sh` in CI). Limits: of two builds on one PC only the one started
  first gets direct connections (both use TCP 21118 and UDP 21119), `tether://` links open only
  the default build, an existing install cannot become an instance, and each organisation
  publishes only its own build
  ([docs/several-organisations.md](docs/several-organisations.md#two-organisations-on-one-pc)).
  A release build also checks that the Tauri product name matches the instance (`Tether` for
  none, `Tether-<instance>` otherwise) and stops with a message when it does not. Checked: the
  unit tests with and without the value, refused values, three real Windows bundle runs
  (none installed): `north` with its `--config` built `Tether-north_0.6.3_x64-setup.exe`;
  `north` without it stopped at the product-name check; the default build with north's
  `--config` stopped at it. Not checked: installing it, two builds side by side, the service and firewall
  rule on a real PC, updates, the macOS build.

## [0.6.5] — 2026-12-25 (not published)

### Fixed
- Sessions to a Mac no longer show a second, late mouse pointer in the picture: only your own is
  left. Newer macOS versions drew the pointer into the picture although Tether asked for one without
  it. From macOS 15 on Tether captures the screen with ScreenCaptureKit, which leaves it out. The Mac
  needs the update; the computer you connect from does not.
- Mac: **Stop Sharing** in the menu bar ends the sessions. They do not reconnect by themselves.

## [0.6.4] — 2026-12-24

### Security
- Deeply nested JSON from another computer or in a diagnostics upload is refused with an error
  (serde_json 1.0.157).
- Direct connections: malformed packets are refused with an error, and the memory and computing time
  the other side can use up are limited. WebRTC library updated: damaged encrypted records are
  refused and only AES-GCM is offered.
- Clipboard: requests from the other side are answered only for copied files, and only while file
  transfer is allowed. A refused paste ends at once. With **Use clipboard** or **Transfer files** off,
  a computer no longer offers its copied files. With **Use clipboard** off it also ignores files copied
  on the other side.
- A host ignores permissions that arrive through a server or relay: only its own settings and policy
  count. Switches changed before Accept share no clipboard or cursor data.
- Switching **Transfer files** off ends running transfers, in Tether and TetherQS. A new file transfer
  from that session then needs Accept, also when the technician logged in with a password; a computer
  that allows only passwords refuses it.
- Closing the connection window ends the session for good, now also on a Mac, where the session ran on
  without a window: a reconnect needs Accept or a valid password.
- Windows: Tether, TetherQS and Tether Manage load system libraries from the Windows system folder
  only.
- From RustDesk: the display recovery after privacy mode writes display settings only, unrequested
  clipboard data is refused, sound plays only during an accepted call, very large wheel movements are
  limited.

### Fixed
- Copy and paste works again after a reconnect to a computer that had switched it off before.
- File transfer shows an error when the other computer has switched it off, instead of an empty list.
- Windows: a connection window that could not be started no longer blocks an automatic reconnect.
- Tether: switching **Transfer files** off on a request that still waits no longer declines it.
- Windows computers with somebody signed in over Remote Desktop: Tether asks which Windows session to
  show, also for file transfer. Before, there was never a picture.
  If the host cannot switch to it, or a reconnect lands in another one, Tether says so before it shows
  anything.
- After a reconnect the session returns to the monitor you were watching. Computers whose main
  monitor is not the first one show a picture at once.
- A halted release no longer blocks older versions through its own minimum version; the minimum
  version in the policy still does.
- On Windows a "port unreachable" reply no longer pushes a direct connection onto the relay.
- Tether Manage: refuses to build a release index on an older one than this PC published, also when
  every relay answers. Halt still works, with a warning; for a release the relays' index does not
  contain it signs nothing (before, it signed the older index again and so lifted other halts).
- Tether Manage: **Publish…** on the Team page also works when only a relay's roster differs.

### Added
- Settings › About, TetherQS › Help and the download page link to the source code of the build
  (`TETHER_SOURCE_URL`, `TETHER_SOURCE_COMMIT`; `{{tether.source}}` for custom download pages).
- Docs: [A technician leaves](docs/technician-leaves.md).

### Relay hotfix (2026-12-24, from the 0.6.3 sources; no new app needed)

- **One message could stop hbbs or hbbr**: 64 KB of nested groups overflowed the stack in the
  protobuf library, without any login (RUSTSEC-2024-0437; protobuf 3.7.2).
- **hbbr passes frames on piece by piece** instead of putting each together in memory, so one client
  paired with itself can no longer make it hold gigabytes (200 pairs with 16 MiB frames that nobody
  reads: 48 MB in all). Both directions now run at the same time. Limits for data before pairing,
  connections per address (`MAX_CONN_PER_IP`) and receivers that stopped reading: numbers in
  [SECURITY.md](SECURITY.md); new metric `hbbr_limited_total`; `MemoryMax=70%` in both units.
- **hbbs refuses ids, uuids and keys over 256 bytes.** It stored them in memory and on disk, up to
  512 KB each, from anyone.
- **A caller can no longer set the permissions of a relayed session**: hbbs passed
  `control_permissions` from the caller on to the host, which applied them. This also protects hosts
  that are not updated.
- **hbbs keeps its UDP socket** when an answer cannot be sent. One datagram naming port 0 made it
  open a new socket and lose everything queued on the old one (registrations, STUN, TURN).
- **tether-api keeps accepting** after running out of file descriptors or threads; before, it stayed
  up and answered nobody until it was restarted.
- tether-api limits the request head (8 KiB per line, 100 headers, 64 KiB in all), Caddy 32 KB.
- hbbs answers over UDP only to a caller that has just asked for a UDP connection; before, a
  datagram could name any address for hbbs to send to.
- hbbs limits the WebSocket handshake like hbbr (64 KiB, 10 s) and takes connection offers up to
  8 KiB (the apps send less than 1 KiB).
- hbbr: two sides that arrive at the same moment always meet, and a pairing id used again keeps its
  full waiting time.
- **The session audit history can no longer be pushed out**: days inside the retention are never
  deleted to make room. A day may use half of the free space, an address a tenth of that; refused
  records are counted (`tether_api_audit_refused_total`, alert `AuditRecordsRefused`).
  `AUDIT_MAX_MB` is 1000 by default (was 50).
- **TURN: at most 16 peers and 16 channels per allocation** are stored; addresses the relay never
  sends to take no place. Two sessions to one host started in the same second keep their relayed
  path (each offer has its own credential). Bad datagrams no longer fill the log.
- Caddy 2.11.9 (security fixes since 2.10.2) in the installer, the Helm chart and the rollout.
- `scripts/deploy-relay-update.sh` updates exactly one relay per run, stops when hbbr differs and
  `HBBR=1` is not set, installs the hbbs and hbbr units too, checks the running programs and writes a
  `restore.sh` per run. Relays report the build they run.

## [0.6.3] — 2026-11-23

Six files in `dist/` (Windows setup and TetherQS signed; Mac files universal, as built by the
runner, SHA-256 equal on the Mac and the PC). Checked on them: Defender finds nothing in any of
the six; the Windows 0.6.3 viewer to the Mac running the universal 0.6.3 (picture, pointer where
it was sent); the build Mac's own swap to the universal build. The Windows files were built
before the last three commits, which change macOS-only code, the Mac job scripts and docs. Not
checked: VirusTotal (`scripts/release-checks.sh`, uploads the files), installing the Windows
setup over 0.6.2, TetherQS and Tether Manage 0.6.3 in use, `vm-e2e.mjs`, and what the first
entry lists.

- **Unattended access on macOS.** Settings → Unattended access → *Install as service* now exists
  on the Mac as on Windows: after an administrator prompt Tether installs a background service
  (a root LaunchDaemon and a LaunchAgent), hosts from it and reopens. The Mac is then reachable
  with the permanent password without Tether being open, from the moment a user signs in, and at
  the login window after signing out. `tether --install-service` does the same from Terminal
  (exit code 1 when cancelled); `tether --uninstall-service` removes it. Before, the row never
  appeared on a Mac in `/Applications`, and the core's own install wrote launchd files under
  names Tether does not look for, pointing to a `service` binary the app does not have. After an
  update the background processes notice the replaced app and restart from it once no session
  runs. Checked on the build Mac (macOS 27.2, arm64 test build): install and removal from
  Terminal with the administrator prompt, a session with picture and input through the agent, a
  replaced app with the service installed. Not checked: the login window (nobody was signed out),
  the *Install* button itself, a restart, an Intel Mac. Limits (FileVault after a restart):
  [docs/unattended.md](docs/unattended.md#macos).
- Mac build job: Homebrew no longer upgrades installed tools during a build (its download sandbox
  fails inside the runner's sandbox, which stopped the build on 2026-11-23); the swap on the build
  Mac works with the service installed.

- Browser mock (website demo, `npm run dev`): a session shows the host that was clicked instead of always Design-Studio; Disconnect, Cancel and full screen work in a browser tab (they called the desktop window API). No change in the installed apps.

## [0.6.2] — 2026-11-12

Checked on these files: still page identical to the host's screen and identical again after a
forced restart of the video; `vm-e2e.mjs` 5/5; scrolling 117/151 ms (median/p95), 21 pictures/s
on the GPU-less test host; on the Mac the drag test 3/3 and a drag-select in the CloudBuddy
text field. Not checked: installing over 0.6.1 with the setup, the corporate-proxy route,
AnyDesk again on the same night (its numbers are from 0.6.1's comparison). Open: with exact
stills a Mac host's pure red and orange arrive one level off (254,0,0 / 255,127,1).

- **Exact still pictures.** What stands still on the remote screen for a second and a half is
  now shown with the host's own pixels: text, coloured text and photos become exact instead of
  "as good as the video codec gets", and stay exact while something else on the screen changes
  now and then (a cursor, a clock; the bands that move stay on video). Same still page as
  the AnyDesk comparison: the settled picture is the host's screen bit for bit (0.6.1: 39.5 dB
  brightness, 25.8 dB colour, photo 48.8 dB; AnyDesk 35.2, 26.6, 51.0 dB). Cost: about 1 MB per
  full page change instead of 0.45 MB, sent at the video bitrate over a few seconds; nothing
  for what moves. Needs host and viewer 0.6.2; not on hosts with a GPU texture encoder, not in
  recordings (docs/performance.md "Exact still pictures").
- **Latency: measured, not changed.** The earlier "30-60 ms behind AnyDesk" came from two
  meters that counted differently. Delay to first appearance on the GPU-less test host: 57 ms on
  the direct route, 73 ms through the relay; AnyDesk through its relay 67-68 ms. The host's own
  part before the network is about 6 ms (new log line `fluxrt capture/min`).
- **Stalls: explained, not changed.** A 2.3 s blackout on the TCP relay route gives a 4.3 s
  picture gap (TCP's retry timer), the same with the 0.6.1 viewer; the UDP routes do not have
  this. No video code is involved.
- Upstream RustDesk 1.5.3 (section below).

### Upstream RustDesk 1.5.3 (2026-11-11; in 0.6.2)

The vendored RustDesk core moved from 1.5.1 to 1.5.3 (`scripts/bootstrap.sh`), after a review of
all 89 open upstream pull requests and the 42 merged since the old pin. What was taken, what was
left out and why, and how to move the pin: [docs/upstream.md](docs/upstream.md).

- **macOS:** no crash at connect on Macs where the old `default-net` misread the network
  interface list (upstream 16954, carried on top of the tag).
- **Hosts** only dial a relay address they offered themselves, and relay uuids are checked
  (16858). Before, anyone who could reach hbbs could make a host connect out to a chosen address.
- **Windows service:** "Install as service" and uninstalling no longer fail where F-Secure blocks
  the installer's named pipe or `C:\Windows\Temp` is a junction (16889, 16871, 16908); uninstall
  removes the service also when the configuration sync fails (16865).
- **Windows pipes:** other local users can no longer create instances of Tether's main and
  service pipes, and a client checks who serves the pipe (16755, 16885, 16913). A new app
  therefore does not talk to a still-running service of an older version; the installer stops
  the service first.
- **Clipboard:** the owner marker is written first, so a failed write is not echoed back (16695);
  file sizes travel in the Windows file list, so pasting many files no longer asks per file
  (16240, open upstream).
- libsodium is initialised before first use (16974, open upstream).
- Glue code: `LoginConfigHandler::initialize` takes a login method; Tether passes the default
  (password login). Upstream's "request approval" is in the core but not offered in the UI.

Checked on builds of the merged tree (2026-11-11): `cargo test` in `apps/desktop/src-tauri` (72)
and the core's tests for the touched areas (104, among them upstream's relay-request tests and
our key-exchange tests); on one PC against a local hbbs/hbbr `disconnect-e2e`, `connect-once-e2e`,
`cm-window-e2e`, `keyboard-e2e` and `ft-multi` 5/5; in the VM with a release setup: update over
an installed 0.6.1 with its service running (service back on the new build, same ID), the app of
a standard user reading the ID and setting the permanent password through the service's pipe, a
session from this PC with that password (picture, connection window "Session active"),
`--uninstall-service`, `--install-service`, a second session, and the uninstaller leaving no
service behind. A Mac build for Apple silicon compiles and signs. Not checked: the Mac apps in
use, the Intel Mac slice, the F-Secure and Temp-junction cases themselves, pasting many files
through the clipboard, TetherQS with its portable service on the new core, the corporate-proxy
path.

## [0.6.1] — 2026-11-11

Checked on the 0.6.1 files: `vm-e2e.mjs` 5/5 (TetherQS and viewer 0.6.1, direct egress), the file
transfer checks through the UI, `mac-webview-drag-e2e.mjs` 4/4 (Mac host and Windows viewer
0.6.1), Tether Manage 0.6.1 starts and unlocks a test vault. Not checked: the installer itself,
the corporate-proxy path.


0.6.0 was published on 2026-11-11 (release index serial 53) with the macOS host fixes and the
review fixes below. What came after it that evening is 0.6.1 for all three apps: the file
transfer fixes and the picture and latency changes in the next two sections. A published
number is never built again: Tether Manage takes a version the relays already have as up to
date, and devices that installed it would not take a second file under the same number.

## [0.6.0] — 2026-11-11

### One version number for every app: 0.6.0 (published 2026-11-11), 0.6.1 (built)

From 0.6.0 on, Tether (technician app) and TetherQS on Windows and macOS and Tether Manage
(Windows only) carry **the same version**, and a release bumps and builds all of them together.
Before, the published numbers had drifted (Tether 0.5.35 on macOS / 0.5.33 on Windows, TetherQS
0.5.33 / 0.5.31, Tether Manage 0.5.15), and a Mac-only rebuild needed its own number (0.5.36 /
0.5.34 were built on 2026-11-11 and never published). Procedure: docs/updates.md "Release
procedure". 0.6.0 holds everything below under "Unreleased" plus the macOS host fixes.

Checked on the 0.6.0 files: the Windows viewer against the Mac host (WebKit drag e2e 4/4);
TetherQS 0.6.0 as host with the Tether 0.6.0 viewer on one PC (Ready, session with a picture,
direct, H.265); Tether Manage 0.6.0 starts and unlocks a test vault; TetherQS 0.6.0 in the bench
VM with `vm-e2e.mjs` (ready, connect, recording declined and allowed; direct egress, the
relay-outage part not run); the text drag in the WKWebView app itself on 0.6.0. Not checked: the
installer itself, the corporate-proxy path.

Against AnyDesk 9.8.3 (docs/performance.md "Tether 0.6.0 vs AnyDesk 9.8.3, repeated"): picture
better on luma and text (39.2 against 35.2 dB), AnyDesk better on chroma and photos; scrolling
latency through the relays 101-116 ms median against AnyDesk's 81 ms, cause not located.

Known limit: nothing enforces the rule. Tether Manage's "Publish the latest builds" takes the
highest version per app and platform from `dist/`, so a release with one platform's files
missing publishes the others without a warning.

### File transfer (2026-11-11; in 0.6.1)

- **Going up to the drive root failed.** From `C:\Users` the viewer asked the host for `C:` (no
  backslash), which Windows reads as "the current folder on C:"; the request timed out
  ("Timeout") and the remote pane stopped answering. Up now leads to `C:\` (`lib/paths.ts`,
  unit test).
- **Other drives could not be reached.** Up from `C:\` jumped to the home folder (remote) or
  showed an error (this computer). It now shows the list of drives, and opening one leads to
  its root (drive entries were also taken for files).
- **New folder** also on "This computer" (it existed for the remote side only). A creation the
  system refuses (no permission) is shown instead of doing nothing visible; a name that already
  exists there or contains `/` or `\` is refused with a message (the core would report an
  existing folder as created and create a whole path). No New folder while a pane shows the
  drive list or no folder yet.
- Checked through the UI against the bench VM (standard user), both panes: folders created,
  `C:\` and the drive list reached and a drive opened from it, "Access is denied" for
  `C:\Windows`, the two name messages.

### Picture and latency (2026-11-11; in 0.6.1)

- Relay connections over WebSocket no longer use Nagle's algorithm (as the other paths already
  did not).
- AV1 refines a still picture further (q 2-12 for its repeats): photo +1.4 dB, about 20-30 %
  more bytes per page change.
- Measured, not changed: 4:4:4 and the remaining latency gap to AnyDesk (docs/performance.md
  "Follow-up the same evening").

### macOS host (2026-11-11; in 0.6.0)

- **Text could not be selected by dragging in WebKit views** (seen in a WKWebView app's text
  field; local input and other windows were fine). The HID move Tether posts right before a left
  press (see 0.5.35, Screenshot-app drags) reached the app after the press, as a plain move with
  the button down, and WebKit then dropped the selection. The press now waits until the window
  server has counted that move, at most 30 ms (`patches/rustdesk.patch`, `hid_post.rs`;
  docs/macos.md "Drags: CGEvent and HID"; e2e `mac-webview-drag-e2e.mjs`).
- **Washed-out colours from a Mac host.** The screen was captured in the display's own colour
  space (Display P3 on a MacBook) and shown by viewers as sRGB: sRGB red (255,0,0) arrived as
  (233,51,35), green (0,192,0) as (86,189,56). The capture now asks for sRGB frames
  (`kCGDisplayStreamColorSpace`; docs/performance.md "Mac host: colours"; e2e
  `mac-picture-probe.mjs`).

### Review fixes (relays, apps, Tether Manage, tooling; relays deployed 2026-11-10, apps not released)

About 100 findings of a code review, fixed on branch `review-fixes`. What is still open is in
SECURITY.md "Known weaknesses" (W8, W14 to W18).

#### Upgrade notes
- **Order: relays first.** (1) First every relay: the new tether-api with `RELAY_HOST` set to the
  host name(s) entered for it in Tether Manage (`/etc/tether/server.env`, which
  `tether-api.service` reads now; `install.sh` writes it). (2) Then Tether Manage and the apps.
  (3) Last `TETHER_SIG_V1=off` in `api.env`. New apps sign admin and team requests with
  `Tether-Sig: v2`, which names the relay, and never fall back to v1: an old relay or one without
  the right `RELAY_HOST` answers them with `401` (Tether Manage then says "Update the relay first"
  or names the `RELAY_HOST` problem; the technician app says "This server must be updated before
  team features work with this version of Tether." or "The server is not set up for this version
  of Tether yet (RELAY_HOST)."). Until step 3 a captured v1 request can still be replayed at
  another relay within 300 s. A relay address in Tether Manage must be `https://host` with an
  optional port, nothing else.
- **Building the relay** needs `server/patched/turn` (`build-relay.sh`, the Dockerfile and
  `bootstrap.sh` copy it).
- **Docker:** the containers run as uid 65532. New: `sudo install -d -m 0700 -o 65532 -g 65532 data`
  before the first start. On an existing docker-compose relay run
  `sudo chown -R 65532:65532 data && sudo chmod 0700 data` before `docker compose up -d` with the new
  image; otherwise hbbs/hbbr cannot open their database and key and restart in a loop.
- **Proxy configuration with tether-api:** roll out the new `Caddyfile` / `nginx.conf` together
  with the new tether-api. tether-api closes an idle connection after 30 s; the proxies keep idle
  connections to it for 20 s only.
- **Kubernetes with `proxy.tls.secretName`:** the plain HTTP port answers only `/proxy-healthz` and
  redirects everything else to https (308). A load-balancer health check on that port must use
  that path, or check the TLS port.
- **Released viewers** that reload their session window are asked again (password or Accept) by a
  host with this change. A dropped connection still resumes.
- **Stock RustDesk clients** that register over UDP again with a new key but the same machine uuid
  (config wiped, reinstall) get `UUID_MISMATCH` and take a new ID. Tether clients register over
  the WebSocket and are not affected.
- **Macs with the old trust profile:** `certs/Trust Tether.mobileconfig` and
  `certs/tether-codesign-macos.cer` held a certificate no release is signed with. Remove the old
  profile and install the new one.
- `hbbs`/`hbbr` started with `-k _` (hbbr also with `-k -`) now exit when `id_ed25519` exists but
  cannot be read. Check owner and mode of the key files (`install.sh` corrects them).

#### Security
- **Relays: a UDP `RegisterPk` never changes a registered key** (`rendezvous_server.rs::register_pk`).
  Before, a datagram with a forged source address and a host's uuid replaced the host's key; after
  a second registration from the attacker's own IP the real host lost its ID. Over TCP/WebSocket
  from the same IP the upstream rule stands (W8, open). A UDP `RegisterPk` or `RegisterPeer` also
  no longer moves the signalling path or stored address of a host whose TCP/WebSocket connection
  is open (all Tether hosts); for a host registered over UDP (stock clients) it still can (W17).
- **Relays: the key check cannot be lost.** With `-k _`, a key file that cannot be read used to
  mean "no key check" and a new `.pub` was written beside it. Now the server exits. A new private
  key is created `0600`.
- **Relays, TURN:** the nonce table is bounded at 200 000 (patched `turn` 0.10.0 in
  `server/patched/turn`; upstream never removed unused nonces). Requests that are not
  authenticated share 50/s, also those with an expired credential from another address. Send
  indications and ChannelData are taken only from client addresses that authenticated (the 10 000
  most recent ones). At most 16 allocations per client IP (`TURN_MAX_ALLOCATIONS_PER_IP`).
- **Relays, hbbs:** every rendezvous write gives up after 5 s; a controller's punch socket has its
  own writer task and a queue of 64, so the main loop never waits; rendezvous messages up to
  512 KiB (TCP and WebSocket), SDP fields up to 64 KiB, `relay_server` up to 1024 bytes; the
  `RegisterPk` limiter table is pruned every 3 s and holds at most 50 000 source IPs.
- **Request signatures name the relay** (`Tether-Sig: v2 host=…`, `tether_trust::reqauth`). A
  request signed for one relay is refused by another. Tether Manage and the technician app follow no
  HTTP redirects.
- **tether-api:** a request that is not POST/PUT and announces a body, and any upgrade request, gets
  `400 unexpected request body` before anything is read. Each connection has a 30 s read timeout
  (patched tiny_http), so stalled requests and idle keep-alive connections are dropped. Release and
  diagnostics uploads have 4 slots each, so made-up release uploads no longer keep diagnostics
  uploads out (they can still hold the 4 release slots, W16). The signature time of an upload is
  checked against its start, and the nonce of a release upload is remembered for about 70 minutes,
  so a captured upload cannot be replayed as a slow one. `GET /api/admin/audit` answers at most about 8 MiB
  (`X-Audit-Truncated: 1`; the Sessions page of Tether Manage says which relay cut its answer). Per-IP limits count an IPv6
  client by its /64 and a mapped IPv4 address (`::ffff:a.b.c.d`) as that IPv4 address.
  `PUT /api/admin/policy` validates strictly. Caddy buffers request bodies up to
  600 KiB on `/api/*`, `/q/*` and the release index.
- **Core: the server and its key can no longer come from the exe file name, the environment variable
  `RUSTDESK_APPNAME` or a `custom.txt` beside the exe** (upstream custom-client mechanisms).
- **Core: the resume ticket no longer skips 2FA** and is tied to the session: valid while the
  connection runs (the old connection is closed when the new one is in) and for 120 s after it
  dropped, not after either side ended the session. The resumed connection keeps the permissions
  the host user last set.
- **Core: file transfer cannot reach Tether's own files by a detour.** It refuses to list, read,
  write, rename or delete the configuration (every user's, and the service's copy) and the
  installation. A folder above the configuration can be browsed but not downloaded as a whole,
  renamed or removed. This computer's own administrative shares (`\\localhost\C$\…`) are checked
  as the drive they are; other paths through its own shares or a device path are refused. Still
  open: a junction inside an allowed folder that points into the configuration is followed by a
  recursive download.
- **Both apps: no camera view and no remote terminal on a Tether host** (`enable-camera = N`,
  `enable-terminal = N`, forced). `allow-auto-record-outgoing = N` is now forced where the core
  reads it.
- **Desktop: the background service refuses new sessions** while policy `connect.incoming` is off
  or the policy's minimum version is above its own, also at the logon screen ("This device does not
  accept incoming sessions (set by its organisation)." / "This device must be updated before it
  accepts sessions."). Running sessions are not ended.
- **Policy:** a custom app can no longer unlock what the policy locks. The order stays defaults <
  profile < custom app < group < machine, but a custom app's setting is ignored for every feature
  the profile locks (off, locked or hidden). A policy that locks a permission off also takes it
  from running sessions and from sessions that resume, and a running file-transfer connection is
  closed when file transfer is locked off (both apps). `connect.chat` is enforced in both apps.
  TetherQS keeps a policy serial floor like the desktop app.
- **Updates:** a device below a release's or the policy's minimum version is offered the release
  whatever its place in a staged rollout (never a halted release; both apps). TetherQS never swaps its exe while a session
  runs ("The update restarts TetherQS: end the session first.") and checks a staged download before
  it counts as staged.
- **Desktop app shell:** commands that change the machine's security (permanent password, 2FA,
  options, installing the service, saving the hosts store and team tags) are accepted from the main
  window only. `cm_permission` takes known permission names only and cannot switch on what policy
  keeps off. `session_start` runs the same checks as `open_session`. Passwords up to 128 bytes, chat
  and typed text up to 4096.
- **Connection prompt (both apps):** Accept and Allow are never pre-selected. The request names the
  ID, says the name is not verified, and says what is asked for. Another request or a chat message
  never changes the shown request, and a waiting request is never shown by itself when the shown
  connection ends (desktop). A repeated recording request is shown at most once per
  10 s.
- **Diagnostics:** a proxy's user name and password no longer reach the log.
- **Team member key file:** generated only when missing (an unreadable file is reported, never
  replaced), written `0600` on Unix to a temp file and linked into place without replacing, so an
  existing key is never replaced.
- **Tether Manage:** refuses to publish a key list that lacks the key a relay signs with; refuses to
  publish, resume, offer to everyone or re-sign a release index on an older base while a relay did
  not answer or was left out (it remembers the last accepted serial per channel in
  `releases/<channel>.live`; the check starts with the first successful publish after updating
  Manage). A halt is never refused: it goes to the relays that answer, and the result names each
  relay that did not (halt again when it answers);
  the download page links a release only when the file name in `latest.json` is exactly the name
  Manage publishes; CDN credentials become active only after the passphrase was verified.
- **Deployment:** `tether-ddns.service` runs as a dynamic user with the token on stdin; the Docker
  containers run as uid 65532; the Helm chart has `proxy.trustedProxies` (strict) and
  `proxy.service.externalTrafficPolicy`, redirects http to https when `proxy.tls.secretName` is
  set, and gives the api container `RELAY_HOST`.
- **Tooling:** `scripts/bootstrap.sh` checks the upstream commits, not only the tags.
  `tools/vm/broker.ps1` runs scripts only when file and folder belong to Administrators/SYSTEM and
  nobody else can write them (`tools/vm/secure-broker.cmd`, run once as administrator, sets that up). CI keeps the signing secrets out of the workflow-wide environment.
  The trust scripts pin the certificate fingerprint and download over https only.
- **Known and not fixed:** Windows Mouse Keys and the On-Screen Keyboard get past the own-window
  guard (W18). The recording upload token is public and must be write-only (W15).

#### Fixed
- Desktop: file transfer asks before it overwrites a file. "Remember password" is off by default in
  both login forms. Permission switches show the connection's real state.
- Desktop: Ctrl+Alt+Home also moves the keyboard to the session toolbar (Tab, arrows and Enter work
  locally; Escape closes a menu, then gives the keyboard back to the remote computer; a click into
  the picture does too). The toolbar then shows "Keyboard: this window, Esc to return"; keys
  pressed in that mode are never sent to the remote computer. docs/keyboard.md.
- Desktop: a host list file that is damaged, cannot be read or was saved by a newer version is never
  overwritten (a banner above the list says so and what to do). Query nesting deeper than 200 gives
  "Too many nested brackets". Shortcuts act only when no dialog is open; a focused button keeps
  Enter and Space. Lock in "Open sessions" asks first.
- TetherQS: text on a brand accent colour is black or white, whichever contrasts more.
- Toasts shown while a dialog is open appear above it (all three apps).
- Desktop: group policy reaches the Windows service once the signed-in user has opened Tether.
- Policy: in the apps one rule never fails the whole policy. A rule with an unknown feature or a bad
  value is skipped and logged (`policy rules not applied`); a rule with a state or field from a
  newer Tether Manage is skipped silently; the rest applies. An unparsable `update.minimum-version`
  or `update.channel` is such a skipped rule (the channel falls back to `stable`); Tether Manage
  and the relay still refuse to publish one. One invalid rule in a machine policy or custom app
  no longer drops the whole layer. TetherQS applies the admin's recording consent text as soon as
  the policy arrives.
- Uninstall with "Delete the application data" removes `%APPDATA%\Tether` of the signed-in user and
  of the elevating administrator and the service's copy (other users' profiles keep theirs). The
  installer runs `sc`, `netsh` and PowerShell by full path.
- TetherQS: a new request appears above the running sessions' cards and Help closes.
- Tether Manage: rollout controls act on the shown channel and show which relay failed; a release's
  minimum version cannot be above its own version; publishing the download page says when only some
  relays took it; clean-up deletes only versions the freshly computed plan offers; the key vault is
  written with fsync before the rename; unpublished team roster changes are kept while Manage is
  open, and reload asks before it discards them; cancelling a key rotation after a relay switched
  asks first; "Save key files" refuses a folder that already holds another `id_ed25519` pair, and
  "Delete key files" deletes only a pair that is a server key of the vault.
- tether-api: a failed write of `nonces.json` no longer fails admin requests.
- `server/install.sh`: the nginx switch works on a fresh node and writes `server.env` only after
  the proxy configuration passed; the firewall rules go before the first REJECT rule; it ends with
  an error when a service does not stay up. `rotate-key.sh rollback` refuses a second run.
- nginx serves `releases-v2.json` through tether-api and has no `gzip_static` any more.
- `scripts/vtscan.py` reports ERROR (exit 2) when VirusTotal has no result.
- `certs/Trust Tether.mobileconfig` and `certs/tether-codesign-macos.cer` hold the release
  certificate. New: `certs/Remove Tether certificate.cmd` and `trust-windows-cert.ps1 -Remove`.

#### Changed
- Key rotation commands (docs/key-rotation.md and the ones Tether Manage prints): the new private
  key is staged in a 0700 folder in the login user's home (`~/tether-key`), not in `/tmp`, and is
  removed also when the switch fails.
- SECURITY.md and docs/encryption.md: W8 described as it is (the real host does not get its key
  back once the attacker registered from its own IP); new entries W14 to W18.
- CI runs the full desktop, TetherQS, Tether Manage and macbuild tests.

### Added
- **Copy and paste files between macOS and Windows** (Tether 0.5.35 and TetherQS 0.5.33 for macOS; 0.5.34/0.5.32 were already published without it; docs/macos.md
  "Files through the clipboard"). Copy files in Finder, paste them in Explorer on the other side, and the
  other way round, with the Mac as host or as viewer. Windows already did this; the macOS builds now include
  the core's `unix-file-copy-paste` (target-specific feature in both apps' Cargo.toml). Fixed on the way
  in the core: a Finder paste more than 30 s after the copy found nothing (the placeholder file was
  deleted and the fsevent watch for the paste stopped after 30 quiet seconds; both now last until
  the paste or the session's end, and the watch stops with them). Also fixed: after the watch had
  been stopped once, it never noticed a paste again until Tether restarted (`PasteObserver::stop`
  replaced the shared state the watch thread reads instead of clearing it).
  e2e `apps/desktop/e2e/mac-fileclip-e2e.mjs`.
- **Second release index `releases-v2.json` with xz copies** (Tether 0.5.33, TetherQS 0.5.31,
  Tether Manage 0.5.15, tether-api; docs/updates.md "Two index files", docs/api.md). The universal
  Mac files (36 and 27 MiB) are over the CDN's 25 MiB, and every build before these rejects the
  whole `releases.json` when an entry has a packed encoding other than gzip, so `releases.json` stays
  as it was and Manage writes the same index (same serial) as `releases-v2.json` too, with xz copies:
  TetherQS.exe (35 → 9 MiB) and, for macOS, an uncompressed twin of each artifact in the same
  container (`…-stored.zip`, `…_universal-stored.app.tar.gz`, stored zip entries / stored gzip
  blocks, signed on its own, installed exactly like the original) whose xz copy fits the CDN
  (TetherQS 17.0 MiB, Tether 22.2). New builds read both files from every relay and take the
  highest serial (v2 on a tie), unpack gzip and xz (`lzma-rs`) and skip encodings they do not know,
  so a stale or missing v2 costs nothing. tether-api serves `releases-v2.json` like the index
  (ETag, 404 at once when deleted on disk); Caddy routes both names to it.
  `scripts/release-index-v1.sh` goes back to the single `releases.json` (Manage marker file, v2
  deleted on the relays, 404 checked), `--on` switches v2 on again. TetherQS debug builds honour
  `TETHER_DEV_API` for updates (as the technician app) for the new e2e
  `apps/desktop/e2e/index-v2-e2e.mjs`.
- Code signing (self-signed `Tether Code Signing`, docs/code-signing.md): `scripts/sign-windows.ps1`
  signs the Windows release files before Tether Manage publishes them. **Custom TetherQS apps stay
  signed**: the relay (`tether-api`) now places a custom app's profile at the end of the exe's
  Authenticode certificate table (`tether_trust::custom::attach`) instead of after it, which left
  the download NotSigned. The copy is prepared file to file (no 35 MB in memory under `MemoryMax=64M`).
  TetherQS 0.5.30 self-update attaches its profile the same way, so a branded app stays signed
  after updating. macOS custom apps already kept the signature (only the bundle folder is renamed).
  **Deployed 2026-11-09:** `tether-api` on both relays (relay 2 first, SHA-256 `b9469ff0…83ee87`,
  previous binary kept as `/usr/local/bin/tether-api.bak-0.5`; service active, `/q/` answers).
  TetherQS 0.5.30 for Windows built with the production keys and signed (`dist/quick/TetherQS-0.5.30.exe`,
  Valid + DigiCert timestamp; a custom app made from it is Valid too). Published with Tether Manage the same evening (`latest.json` 0.5.30 on both relays, pub_date 19:51Z); the exe downloaded from both relays is identical to dist by SHA-256 (`26e57746…58ad55`) and `Valid`. The deployed tether-api binary makes a custom app from that exact file that is `Valid` as well (manage-e2e against local relays; the branding checks fail there by design, test admin key).

### Fixed
- Tether Manage 0.5.13: a release whose update file is over the CDN's 25 MiB limit (the universal
  Mac builds: TetherQS zip 27.2 MiB, Tether .app.tar.gz 36.3 MiB) failed to publish at all. It now goes
  to the relays only (index entry with the relay URL alone, as without a CDN), with a CDN warning in the
  result. `dist/manage/Tether Manage 0.5.13.exe` (built with the production admin key).
  Tether Manage 0.5.14: that CDN line is a neutral note ("27.2 MiB, over the CDN's 25 MiB per file:
  devices get it from the relays") and no longer lists those builds as live on the CDN. Mac 0.5.30/0.5.32
  were published that way (relays only). Universal Mac files are two full binaries (Intel + Apple silicon,
  85 and 69 MiB unpacked: the RustDesk core with aom, FFmpeg and libvpx linked in statically); xz would
  bring them under 25 MiB, but any new field or encoding in the release index makes every installed app
  reject the whole index (`deny_unknown_fields`, `packed.encoding` must be gzip), so the format stays.
- macOS releases were arm64-only: the runner job forced `MAC_ARCH=arm64`, and its output was
  published as `…-universal` (TetherQS 0.5.29, Tether 0.5.31: one Mach-O slice, CPU type ARM64),
  which the relays also offer to `darwin-x86_64`, so Intel Macs got an app they cannot run. The
  job now takes `MAC_ARCH` (`MAC_ARCH=universal` in `submit.sh` for releases); TetherQS 0.5.30 and
  Tether 0.5.32 for macOS are built universal (job `20261109T201929Z-8ab674a9`, 1 h 18 min with the
  first x86_64 build): both binaries x86_64 + arm64, signed with the unchanged requirement
  (`certificate root = H"bcf53642…"`, so installed Macs keep their permissions); on the build Mac
  `codesign --verify --deep --strict` passes for both, TetherQS starts natively and as x86_64 under
  Rosetta, and a renamed custom-app bundle still verifies. Files in `dist/macos/`, to be published with Tether Manage.
- macOS host: a remote drag (e.g. the screenshot-tool selection, Finder rubber-band) only registered
  a single point. `NSEvent.pressedMouseButtons` reflects physical, not injected, button state, so the
  injected moves went out as `MouseMoved` instead of `…MouseDragged`. The macOS input backend now
  tracks the buttons the remote is holding and emits the drag events (patches/rustdesk.patch,
  libs/enigo macos_impl.rs).
- macOS host (Tether 0.5.34, TetherQS 0.5.32): a remote drag in the **Screenshot app** (Cmd+Shift+5,
  "Capture Selected Portion") selected nothing: it stayed at "0 × 0". Cmd+Shift+4 and ordinary
  apps take CGEvent drags, but this selection grows only by the deltas of drags that arrive at the
  HID level (checked with an injector on the Mac: every CGEvent variant — event number, deltas,
  pressure, click state, HID source, session tap — drew nothing; `IOHIDPostEvent` drew the full
  rectangle). Left-button drags now go through `IOHIDPostEvent` with their real deltas, after a HID
  move to the press point right before the press (the pointer got there by CGEvents, which the
  HID side does not see; without it the rectangle stopped at about a third). Presses and releases
  stay CGEvents: a HID click did not reach the system's permission dialogs. Falls back to CGEvent
  when the HID path cannot be opened (`libs/enigo/src/macos/hid_post.rs`, two hooks in
  macos_impl.rs). E2E through Tether on the build Mac (`apps/desktop/e2e/mac-drag-e2e.mjs`,
  `mac-click-e2e.mjs`): Screenshot-app selection 604 × 391 for a 604 × 391 drag, Cmd+Shift+4
  region 1210 × 784 px, TextEdit double-click selects the word, drag selects the text.

## [0.5.31] — 2026-11-09
Tether (technician app) 0.5.31 (Windows) and TetherQS 0.5.29 (Windows, macOS), published 2026-11-09:
index serial 37 on both relays, files identical to dist/ by SHA-256 on both relays and the CDN (the
plain TetherQS .exe on the relays only, as designed). Tether 0.5.31 for macOS published the same day
(index serial 38, .app.tar.gz identical on both relays and the CDN, .dmg on the relays). hbbs on both
relays (re-register request, deployed 2026-11-09); Tether Manage 0.5.12 (installed 2026-11-09).

### Fixed
- Tether: `tether --connect <this device's own ID>` (and a `tether://connect/` link to it) was
  refused without any visible message. The main window now comes up with "That is this device's
  own ID: it cannot connect to itself.": in the running Tether, or in a Tether started for it when
  none runs (Windows, macOS); the command still prints it and exits 2 (docs/cli.md).

- TetherQS 0.5.29: its own ID. Up to 0.5.28 TetherQS and the technician app on the same PC got the
  same MAC-derived ID (with different keys); the relays let the last registration win, so a
  connection reached either app at random and the password did not match. A new TetherQS now
  starts with a salted MAC-derived ID. Only PCs that also run Tether with the same ID change their
  TetherQS ID, once, at a plain start (not on an update or admin-access restart, which keep the ID
  the customer gave out); every other TetherQS keeps its ID, and the technician app's ID never
  changes. docs/quick-support.md#id.
- hbbs: a host whose ID was taken by another connection that has since closed is asked to register
  again (`request_pk`, at most every 30 s), so the technician app is reachable with its own key
  again shortly after an old TetherQS that shared its ID quits or moves.

### Added
- Tether: video watchdog in the session window. When frames arrive but no picture is drawn for
  about 3 s (a decoder failing silently), the session switches to native decoding; if that draws
  nothing within 5 s, it asks the host for another codec (VP9, VP8 if VP9 failed). Each step is
  logged and shown as a short message. A still screen (no frames), the first-frame wait,
  reconnects and view-only sessions never trigger it (docs/performance.md). The requested codec is
  saved for that host like a manual choice, so the same failing decoder does not black out the next
  session; it can be changed back in the session toolbar.

## [Manage 0.5.12] — 2026-11-09
Tether Manage 0.5.12 (Windows); Tether stays 0.5.30, TetherQS 0.5.28.

### Changed
- Policy page: `customer.elevate` reads "Admin access for UAC prompts (Elevate button, technician
  requests)", matching TetherQS 0.5.28, where turning it off also refuses the technician's
  Request admin access.

## [TetherQS 0.5.28] — 2026-11-09
TetherQS 0.5.28, Windows and macOS (published 2026-11-09; index serial 32 on both relays, files
identical to dist/ by SHA-256 on both relays and the CDN, the plain .exe on the relays only as
designed); Tether (technician app) stays 0.5.30, Tether Manage 0.5.11.

### Changed
- TetherQS: policy `customer.elevate` off now also refuses the technician's **Remote actions →
  Request admin access**. Up to 0.5.27 it only hid the customer's own button, and a technician
  could still bring up the UAC prompt. The host now answers with the reason and opens no prompt;
  the technician sees "Admin access could not be requested: it is turned off by policy on that
  computer." (no technician-app update needed). The policy maps to the core option
  `allow-elevate`; label "Admin access for UAC prompts (Elevate button, technician requests)".
  Tested on the VM with Tether 0.5.30: policy off → message, no UAC prompt, session continues;
  policy on → prompt opens, No → "declined", session continues.
- TetherQS (macOS): Accessibility counts as granted only when macOS also lets the app post events
  (`CGPreflightPostEventAccess`, as Tether 0.5.30).

## [0.5.30] — 2026-11-08
Tether (technician app) 0.5.30, Windows and macOS (published 2026-11-09; index serial 30 on both relays,
files identical to dist/ by SHA-256 on both relays and the CDN, the .dmg on the relays only as designed);
TetherQS stays 0.5.27, Tether Manage 0.5.11.

### Fixed
- Tether (technician app): sessions to a host could be silently view-only. A "View only" session
  (Advanced mode, `--view-only`) switches the core's saved per-peer view-only option on and back
  off when its window closes; when the app quit or crashed instead, the option stayed on and every
  later normal session to that host sent `disable_keyboard`, so the host ignored all clicks and keys
  (file transfer and chat still worked, no "View only" badge). A session now sets the saved option
  to how it was opened at start, both ways, which also repairs hosts already stuck. Tested against
  a Mac with a stuck `view_only = true`: 0.5.29 ignored the click, the fix opened the Apple menu
  and Escape closed it; a View only session still refuses input.
- macOS host (Tether, TetherQS): a Mac whose Accessibility switch was on, but which macOS did not
  yet let post events (grant from an earlier build, or switched on after the app started), took
  pointer moves but silently dropped every remote click and key press, with no warning on either
  side. The permission check now also asks `CGPreflightPostEventAccess`, so the Mac shows the
  Accessibility warning and the technician gets the "input is ignored" message (docs/macos.md).
- **A UAC prompt on a TetherQS host no longer ends the technician's session.** While the customer's
  PC showed an admin prompt, the viewer turned the host's notice ("Please wait for confirmation of
  UAC...") into a red "Prompt" error screen with only Close, and ignored the host's message that the
  prompt was gone, so after Yes or No the session stayed blocked until the technician closed it.
  The same happened with the "elevated window in front" notice. Both are now a notice at the top
  of the picture while the session keeps running; when the prompt closes the notice goes and a
  toast says "Admin access is on", "Admin access was declined…" (No to Tether's own request) or
  "…answered or closed" (other prompts). New: **Remote actions → Request admin access** asks a
  TetherQS host for admin access (again after a No). Technician app only; TetherQS is unchanged.

## [0.5.29] — 2026-11-08
Tether (technician app) 0.5.29, Windows and macOS (published 2026-11-08, rollout Immediately; index serial 28 on both relays, CDN copies verified); TetherQS stays 0.5.27, Tether Manage 0.5.11.

### Changed
- Tether: toasts stay about 60 ms per character, so long messages no longer vanish after 1.8 s; the own-ID refusal reads "That is this device's own ID: it cannot connect to itself." (also fits Advanced, where nothing was typed).

## [0.5.28] — 2026-11-08
Tether (technician app) 0.5.28, Windows and macOS (built from f6c0a59; published 2026-11-08, rollout Immediately); TetherQS stays 0.5.27.

### Fixed
- **Tether no longer crashes on Disconnect when a start request arrives at that moment.** 0.5.27
  died (BEX64 0xc0000409, every tether.exe gone) when Disconnect was clicked in a session to the
  technician app's own ID. Cause: the single-instance window (a second start of Tether, a forwarded
  `--connect` or link, the connection window's "session started/ended") ran its handler inside
  the event loop while the closing session window was being torn down; its window call found
  Tauri's window table borrowed and panicked, and release builds abort on a panic. The loopback
  session hit it every time (its own "host session ended" arrives exactly then); a normal session
  only when a request lands in those milliseconds (reproduced in `apps/desktop/e2e/disconnect-e2e.mjs`:
  the viewer died on the first try). These requests are now handled on a worker thread in order.
  A panic is logged with its backtrace before the process ends.
- **Tether refuses a session to its own ID** with "That is this device's own ID…" (Connect box,
  `--connect`, links) instead of mirroring its screen into itself.
- **Tether Simple Home fits 1366×768 at 125 % and 150 %.** In the 911×464 window the "No sessions
  yet" card lay below the window and Recent tiles got a 51 px strip, with nothing to scroll.
  Under 640 px height the cards are denser and the page scrolls as a whole (DESIGN.md).
- **Layout audit uses the real work areas** (Windows 11 taskbar 48 px): 911×464 and 1093×566,
  1280×672, and flags content that lies wholly past the edge of a box that does not scroll
  (`cut-off`; it counted as hidden on purpose before). docs/ui-audit.md, round 4.

## [Manage 0.5.11] — 2026-11-08
Tether Manage only.

### Fixed
- **Tether Manage: a click beside the publish sheet no longer cancels a release run.** While
  publishing, Escape and a mouse click on the dimmed area around the sheet counted as Cancel; a
  click to bring the window back to the front (e.g. after taking a screenshot) cancelled the
  0.5.27 run during the macOS technician app upload (both relays logged a cancelled upload, HTTP
  400 "request body incomplete", 2.6 s into the file; the rest of the run was skipped and had to
  be started again). Now only the Cancel button stops a publish.
- **Tether Manage: the publish sheet shows the progress as its content.** The upload progress sat
  in the sheet's footer and squeezed the review above it, which stayed visible though it could no
  longer change ("Publishes to every relay and the Cloudflare CDN" was cut in half at its edge).
  While publishing the review is hidden and the progress takes its place; Cancel stays in view.
- **Tether Manage: the live policy check says when it could not check.** When no relay could be
  read, the bar said "Live: nothing published yet" (green), Status and relays "None published" and
  the Live policy tab "Nothing published yet"; a check that failed outright left the Live policy
  tab on "Reading the live policy from every relay…" for good. Now they say "could not check" with
  each relay's reason, a failed or incomplete check is asked again every 30 s until every relay
  answers, and an older, slower check no longer overwrites a newer one.

## [0.5.27] — 2026-11-08
Tether / TetherQS 0.5.27 (Windows and macOS), Tether Manage 0.5.10; relays: tether-api (diagnostics tickets, deployed 2026-11-08). Rollout choice for automatic publishing, dialogs fit the screen, no relay call can hang, layout fixes in all windows, diagnostics from every app (TetherQS Send to support) with close/archive/delete.

### Fixed
- **Tether Manage: a silent relay no longer freezes release publishing** (round 4 of the blind
  review, D1-D5). Release files go to all relays at once with one progress line per relay
  (before: one relay after the other, 30 min each, multiplied per build). An upload fails when the
  relay takes nothing for 30 s or has not answered 30 s after the last byte (a 200 MB release:
  the relay answered after 1.0 s locally); copies for Publish to missing relays and the CDN's
  re-read of older files must start within 10 s, stall at most 30 s, and try the next relay that
  has the file (before: first relay only, 30 min); Cloudflare API calls must answer within 30 s.
  **Cancel** (and Escape) now works while publishing and ends the uploads at once, publishing
  nothing. Measured with one relay that never answers: a publish ends after about 40 s with that
  relay's error and the other relay published (before: still waiting after 120 s).
- **"Publish to the others anyway" is honoured**: the relays that did not answer the check get
  nothing and are listed as "skipped (not reachable)" (releases, Publish to missing relays,
  policy, server keys, download page, custom apps, team; before: releases still wrote to every
  relay). Publish the latest builds also leaves a relay that did not answer for one build out of
  the rest.
- **Halt / Resume / ramp and index re-signing name a silent relay "not reachable"** instead of
  "the relay lacks …; use Publish to missing relays".
- **Clean up with a silent relay** shows which relay blocks it, with its error, what the others
  would delete, and one result per relay (before: one error, no plan). Nothing is deleted while a
  relay does not answer (docs/management.md, "Cleaning up old releases").
- **Tether Manage: no view or small write waits on a relay that never answers** (round 3 of the
  blind review; "all relay reads" in round 2 was not true). Opening a diagnostics upload asks only
  the relay that has it (or the first that sends it) and gives up when it does not start within
  10 s (60 s for the whole zip; before: every relay, 30 min). Create ticket, Close/Delete, policy,
  team, server keys, download page, release index and clean-up writes must start answering within
  10 s and finish within 30 s, and go to all relays at once with one result per relay (before:
  one relay after the other, 30 min each). The Keys page, the download page (preview, publish and
  "Then update the download page"; it read only the first relay), Diagnostics, Team, Custom apps,
  Bring relays up to date and the clean-up review read all relays at once with the 10 s limit;
  the macOS disk image facts for a custom download page come from the first relay that sends the
  file within 180 s. Only release file uploads and copies keep the 30 min limit. Measured with one
  silent relay: every call about 10 s (`apps/desktop/e2e/relay-timing.mjs`, 19 calls).
- **Diagnostics: "could not reach the support server" instead of "not valid"** when the relay
  that has the ticket is down and the other relay does not know the code (technician app and
  TetherQS; a `5xx` other than `503` counts as unreachable).
- **Tether Manage: both uploads of a code are listed**: each relay takes one upload per code, so a
  code used on one relay could be uploaded once more on the other and that upload stayed hidden.
  The ticket now lists every upload with its own Open button; Close and Delete act on all of them.
- **Tether Manage: Diagnostics table fits from 900 px** (Delete was past the card edge at 900×600
  and 911×512): note under the code, closed date under created, icon buttons with labels.
  An earlier error disappears after the next good load, and switching tabs quickly no longer shows
  the other tab's list. The policy bar marks the live serial as from an earlier check when a later
  check failed (it kept showing "Live: serial N" as if current).
- **Tether: "Send to support" and "Remove from recents" labels no longer cut** (Settings ›
  Diagnostics: the code field took the whole row and the label wrapped out of the button; the
  Recent "More" menu item wrapped onto a second line).
- **Nothing cut off at small window sizes** (all windows of Tether, TetherQS and Tether Manage
  checked at their default and minimum sizes, 1280×720 and 1366×768 at 125 % and 150 %, light and
  dark; [docs/ui-audit.md](docs/ui-audit.md), `tools/ui-audit.mjs`). A window larger than its
  screen shrinks to the work area and re-centres, so its title bar is no longer above the screen;
  the connection window is never placed above the top edge. TetherQS Help and the idle view
  scroll. Advanced: host list drops columns that do not fit, detail panel scrolls, selection bar
  wraps, status bar stays on one line, keyboard help scrolls. Session: toolbar fits a 640 px window,
  chat stays below the toolbar. File transfer and Manage tables: long host names and IDs no longer
  wrap or squeeze.
- **Tether Manage: dialogs fit the window**: every sheet is at most the window height; its title
  and buttons stay visible and the content between them scrolls (the publish sheet with a custom
  ramp, many relays and the upload progress went past the bottom at 1366 × 768 with 125-150 %
  scaling).
- **Tether Manage: "Live: checking…" no longer waits on one slow relay**: the live policy and the
  relay health checks ask every relay at once with a 10 s limit per request (before, one relay at
  a time with the 30 min upload timeout, so a relay that accepted the connection but did not
  answer kept "checking…" up for minutes); a failed check shows "Live: could not check (…)"
  instead of staying on "checking…".
- **Tether Manage: tables fit the window** (900 px minimum and up, no sideways scrolling that cut
  through buttons): platform and channel sit under the app, version and OS under the profile, IP
  under the host or last-seen time; Rollouts stacks Halt and Everyone now; "Publish to missing"
  (full text in its tooltip); a missing release reads "Missing" under its relay's column.
- **Tether Manage: one relay that never answers no longer stalls Rollouts, Devices, Sessions,
  Releases or a release-index publish**: every relay read asks all relays at once with the 10 s
  limit (uploads keep the long one), the publish skips a relay that did not answer, and Rollouts
  names the relay's error.
- **Tether Manage: custom ramp checks match the signer**: hours and percent are plain decimal
  numbers in the form and in Tether Manage's backend (`1e2`, `0x10`, `100.0` were accepted by one
  and refused by the other); with Security release on, an unfinished Custom ramp no longer blocks
  publishing (the ramp is not used).
- **TetherQS: the permission switches are always visible before Accept**: with the update and
  macOS banners on a small screen the list shrank to nothing; the card keeps its height and the
  window scrolls.
- **Tether: the main window fits short screens on every switch**: Simple and Advanced view size
  their minimum against the screen's work area (without the taskbar) every time, never larger
  than it (1366 × 768 at 150 % pushed the window past the screen after switching back to Simple);
  a full-screen or maximized session window is no longer resized at start.
- **Full names on hover** wherever a name is cut with "…" (technician in TetherQS and the
  connection window, hosts in Advanced, recent devices, file names); the Advanced search hint is
  shorter so it fits at 911 px (full hint in its tooltip). Session keyboard menu scrolls in a
  short window.
- **Tether Manage: a release whose index was written is reported as live** (round 6 of the blind
  review). When a relay took the signed release index but its legacy `latest.json` write failed,
  the relay was reported as not published, and when that happened on every relay the publish
  failed with an error while devices were already updating. Now that relay is live with a warning
  ("legacy latest.json not updated ... run Publish to missing relays later"), the publish is a
  success with warnings and the sheet shows the result. Same for Publish to missing relays.
- **Cancel after the index write always says it was too late**: "Too late to cancel: <release> is
  live on <relays>", also when `latest.json` then stalls. Cancel during the automatic clean-up
  skips it and says so (the release stays live); before, it was ignored.
- **Publish the latest builds: Cancel at a build boundary names the build that went live**
  ("Cancelled after <build>; <build> is live on every relay") instead of "Not every relay has it"
  with only the cancelled builds listed. Each relay row lists every build live there and every
  build that is not, with the reason; the summary says where each build is live.
- **Relays that go silent on a whole build are skipped for the remaining builds and the page**
  (reported as skipped), and each relay row shows only its own error, not every relay's.
- **A custom download-page template no longer contacts a left-out relay** (`custom_list` takes the
  publish's skip list).
- **The publish toast matches the result**: no "Released X" after a too-late Cancel or with failed
  relays.
- **update-e2e refuses a client or Manage exe older than the last code commit** and defaults to
  the `update-e2e` cargo target (judge 5's one failure came from an old prebuilt client).
- **Tether Manage: Publish to missing relays never half-publishes** (round 5 of the blind review).
  A relay behind on the release index got the newest index without the files of other releases
  it names (three relays: relay 3 served an index pointing at `TetherQS-0.9.1.exe` it lacked).
  Now every file the index names that the relay lacks is copied to it first, with its signature;
  if one cannot be copied the relay gets neither index nor `latest.json`, with the reason.
- **Copies ask a failing source once**: a relay that stalls or fails is not asked again for the
  other files of the same copy (Publish to missing relays, CDN re-read). A 4-file mac release
  with a stalling first source: one 30 s stall instead of 120 s.
- **Cancel is honoured between every step of a publish**, not only during uploads: after the
  uploads, after the CDN step (a cancelled CDN upload is no longer treated as a CDN failure while
  the relays still publish) and before the release index is written. Once an index write has
  started the publish finishes and says so ("Too late to cancel: … is published on …; halt it
  under Rollouts") instead of reporting a plain success. A Cancel pressed while Publish the latest
  builds starts the next build is no longer lost (one run id per press of Publish instead of a
  reset at the start of each build).
- **A relay left out of a publish gets no request**: Clean up after each publish is skipped
  for that publish (it asked the left-out relay for a plan and could have pruned it), and the
  download page after it is built from the published relays only.
- **Every relay silent: errors name each relay** ("No relay answered: … not reachable (…)")
  instead of "customer/windows-x86_64 is not in the release index", "No relay publishes 0.9.1
  yet" or "No relay serves a policy".
- **Opening a diagnostics upload without a chosen relay shows every relay's answer**, the ones
  that answered first ("not on this relay") before a silent relay's timeout (before: only the last
  error).

### Added
- **`--diag-upload <code>`** for `tether` and `TetherQS`: Send to support from the command line
  ([cli.md](docs/cli.md)).
- **Tether Manage: rollout for "Publish the latest builds"**: its review sheet now has the
  Rollout (Standard / Fast / Immediately / Custom) and Security release controls of the Sign and
  publish form, so the one-click publish no longer always uses the Standard ramp.
- **Tether Manage: custom rollout ramp**: the share of devices at once, then the hours until 10 %,
  50 % and 100 % (validated: rising, up to 30 days), signed into the release index like the
  presets; clients follow it unchanged. The last rollout choice is remembered.
- **Diagnostics could not be sent with two relays.** The apps sent the upload only to the relay
  they had used last (after an update check: the last one of the list) and stopped at its `404`,
  and Tether Manage listed the tickets of its first relay only: the upload went to relay 2 and
  stayed "Waiting", or a code that one relay did not know was "not valid". The technician app and
  TetherQS now try every relay in turn (on to the next after `404` or `503`), and Manage merges the
  ticket lists of all relays and shows where the upload is.
- **Relays: an upload cut short is no longer stored.** A client that went away before its
  `Content-Length` arrived left a truncated diagnostics zip and a used-up ticket; now `400` and the
  ticket stays open (release uploads were already safe: their signature covers the whole body).
  A used, expired or closed ticket answers `404 ticket not open` (unknown: `404 not found`), so
  the apps stop there instead of uploading a second time to another relay.
- **TetherQS: Send to support** in the Help view (Windows and macOS, policy `diagnostics.upload`):
  the ticket code from Tether Manage uploads TetherQS's diagnostics (its logs of the last 24 h and
  its config with passwords, keys and tokens redacted; same zip and 2 MiB limit as the technician
  app, shared code). `TetherQS --diagnostics <out.zip>` writes the same archive.
- **Diagnostics tickets: close, archive, delete** (tether-api `POST /api/admin/diag/<ticket>/close`,
  `DELETE /api/admin/diag/<ticket>`, `GET /api/admin/diag?archived=1`, a `state` per ticket:
  open, uploaded, expired, closed). Tether Manage: **Close** (no more uploads, kept 90 days with
  the upload under **Archived**) and **Delete** (after a question, for good) on every relay, with a
  result per relay.
- Upload messages for expired and closed codes, and "server busy" when every relay is at its
  upload limit.

## [0.5.26] — 2026-11-08
Tether / TetherQS 0.5.26 (Windows and macOS), Tether Manage 0.5.9 (built with TETHER_ADMIN_PUB_KEY); relays: tether-api and hbbs (deployed 2026-11-08). Audit fixes (client and relay) and the shortcut ledger.

### Fixed
- **Sessions started together no longer slow each other down**: the extra 800 ms a session waits for
  WebRTC over TURN before taking the relay now depends on that session's own peer offering a TURN
  candidate, not on any session in the process (Advanced mode opening several at once, or screen
  and file transfer together).
- **macOS: `tether --connect <id>` while Tether runs** opens the session in the running Tether
  (one Dock icon, one session list), as on Windows; only a single-instance socket owned by the same
  user gets the request.
- **Relays: `process_cpu_seconds_total` and `process_start_time_seconds`** use the system's clock
  tick rate (`sysconf(_SC_CLK_TCK)`) instead of assuming 100 (hbbs/hbbr).
- **TetherQS (macOS custom apps)**: a profile that cannot be cached is logged instead of ignored.
- **Mac build runner**: after a restart it kills a lost job's process group only if the group
  leader is still that job's process (start time), not a process that reused the pid.
- Shortcut ledger reviewed (PONYTAIL-DEBT.md): 5 fixed, 2 markers removed, 4 kept with triggers.
- **Tether Manage: a relay only gets a release index whose files it serves** (devices there would
  have fetched files the relay does not have, HTTP 404). Before publish, Halt, Resume, ramp and
  re-sign, Manage checks every artifact and gzip copy of the new index on each relay; one whose
  upload failed or that misses an earlier release keeps its old index and is reported with the
  missing files ("use Publish to missing relays").
- **Tether Manage: release index after an admin key rotation.** Manage verifies the relays' indexes
  with its own key and the `TETHER_ADMIN_PUB_KEY` list it is built with, so the first publish with a
  new key keeps the other releases and the serial stays above the devices' floor. An index no
  trusted key verifies stops the publish with an explanation instead of being replaced.
- **Pre-release versions compare like semver** (`0.5.0-test.9 < 0.5.0-test.10 < 0.5.0`) in the
  apps and in Tether Manage (Releases list, Devices version filter use the same order).
- **Staged update downloads are cleaned up**: every update check deletes `update-*.staged` files
  other than the current candidate's (the Windows installer ends the app before it could). TetherQS
  writes the staged file atomically.
- **Download page and halted releases**: custom templates leave halted releases out; the Standard
  page refuses to build while its version is halted; after Halt on `stable` Manage reminds you to
  publish the download page again.
- **TetherQS with `update.enabled = N`** still reads the release index: a release minimum version
  blocks sessions as in the technician app, and a stale "update required" no longer blocks after
  updates were turned off.
- **Packed downloads decoded by a proxy**: the size limit for the gzip URL is the larger of the
  packed and the plain size, so a body already decoded on the way is not cut off.
- **Relays: tether-api no longer runs out of memory at 50 000 devices.** `devices.json` is written
  straight from the device map and the device lists (admin, team) through a temp file: 40 MB peak
  instead of 85 MB with 16 team lists at once (MemoryMax 64M, [docs/scaling.md](docs/scaling.md)).
  Custom-app profiles are read from `custom/<id>.json` when needed instead of kept in memory.
- **Relays: a failed release-index rename keeps the old serial** in tether-api (it was updated
  before the file was in place).
- **Relays: `install.sh` keeps `RELAY_SERVERS`** from `/etc/tether/server.env` on a re-run (it
  fell back to this host alone, dropping the other relays of an HA setup).
- **Kubernetes: per-IP limits per client again.** The chart's proxy sent `/api/*` to tether-api
  directly, which trusts `X-Forwarded-For` only from loopback, so every client counted as the proxy
  pod; `/api/*` now goes through the api pod's Caddy ([docs/kubernetes.md](docs/kubernetes.md)).
- **Server CI** builds and tests what the deploy bundle contains (`scripts/build-relay.sh`,
  `scripts/test-relay.sh`, tether-trust) and packages tether-api and the Caddy, nginx and sysctl
  files; it also runs on changes to `crates/`, `patches/`, `vendor/`.

### Security
- **Technician app: `session_policy_get` returns only the values the session window needs**
  (`connect.reconnect-minutes`, `recording.mode`); the recording upload token is no longer readable
  from the webview.
- **TetherQS: custom app profile fetch** reads at most the profile size limit instead of the whole
  answer first.
- **Relays: one request could stop tether-api.** tiny_http allocated the whole declared
  `Content-Length` to discard a body tether-api refused, so a `Content-Length` larger than the
  machine's memory aborted the process (also through Caddy, which forwards the header). tiny_http
  is now patched (`server/api/patched/tiny_http`): at most 1 MiB is discarded, and a refused body
  is not read at all (read side shut, `Connection: close`).
- **Relays: slow uploads can no longer take all of tether-api's workers.** Release and diagnostics
  uploads (streamed to disk, up to 200 MiB) run at most 4 at a time (more: `503`, `Retry-After`),
  are refused before their body is read when they cannot succeed (no admin keys, no `Tether-Sig`
  or a timestamp outside ±300 s, bad path, no open ticket), and any body averaging under 16 KiB/s
  after 30 s is cut off (`408`). Before, 32 uploads sending a byte every 25 s held every worker for
  about 55 minutes and every heartbeat got `503`; now heartbeats keep 28 workers (measured, 83 of
  83 answered). The release signature check (over up to 200 MiB), audit log queries and preparing
  a `/q/` copy no longer run under the state lock.
- **Relays: hbbs bounds what it queues for a host.** Messages for a host's WebSocket/TCP signalling
  path were queued without limit and written without a timeout, so a host that stopped reading
  plus a flood of requests for it grew hbbs's memory without bound. Now 64 per connection (more are
  dropped) and a 5 s write timeout that closes the connection.
- **Relays (nginx): request body limits.** `client_max_body_size` was unlimited for `/api/`
  (bodies buffered to disk); now 1 MiB, 201 MiB for `/api/admin/release/` and 3 MiB for
  `/api/diag/`, both unbuffered so tether-api's upload limits apply.

## [0.5.25] — 2026-11-07
Tether / TetherQS 0.5.25 (Windows and macOS), Tether Manage 0.5.8; relays: tether-api and Caddy/nginx config (deployed 2026-11-07). The signed release index is required from this release on (`REQUIRE_SIGNED_INDEX`).

### Added
- **Tether Manage: delete download page templates** you no longer need (bin next to the Template list,
  asks first). The template the published Custom page is built from cannot be deleted.
- **Tether Manage: custom download page templates** ([docs/download-page.md](docs/download-page.md)).
  Download page → **Design: Standard (built-in) | Custom HTML**. Standard stays the default and is
  byte-identical to before. Custom HTML fills your own HTML file at publish time: `{{tether.<app>.<os>.url|cdn_url|file|version|size|bytes|sha256|date|notes|minimum_version}}`,
  `{{tether.title|intro|relay|published}}`, custom-app links, and `{{#…}}` / `{{^…}}` sections for
  "not published". The release data comes from the signed `releases.json`. Values are HTML-escaped;
  unknown placeholders, unsafe positions (script, event handlers, non-URL values in `href`),
  `<base>`, external resources (unless allowed) and pages over 512 KiB are errors before publishing.
  Every chosen template version is kept in the data dir, with a sandboxed preview, a placeholder
  reference with copy buttons, and a downloadable starter template
  ([docs/examples/download-template.html](docs/examples/download-template.html)). A stable release
  publish rebuilds the page with the chosen design. No relay change.
- **Clean up old releases** (docs/release-cleanup.md): tether-api `POST /api/admin/releases/prune`
  (signed; dry run returns the plan, execute deletes only the listed versions the relay itself
  would still drop, recomputed under its lock; idempotent). Kept per channel/app/platform: the
  version in the signed index (halted or not) and in `latest.json`, newer ones, `keep` older ones
  (default 2, 0-20), versions on the download page, pinned versions, files from the last 24 h;
  only whole versions go, `latest.json`, `releases.json`, `index.html` and unknown files never.
  Log `release-prune.jsonl` and a journal line per run; `last_prune` in `/api/admin/status`;
  metrics `tether_api_release_bytes`, `tether_api_release_versions`,
  `tether_api_release_prune_*`, and two panels in the API dashboard's Releases row.
- Tether Manage › Releases: **Clean up old releases…** sheet (the relays' plans merged: a version
  is offered only if every relay would delete it; every CDN version is pinned), the "Keep N older
  versions" setting and the **Clean up after each publish** switch (off by default; the publish
  results get a Cleanup line).

### Changed
- tether-api refuses (`409`) to `DELETE` the published release's files, any `latest.json` and
  `releases.json` unless `?force=1`; Tether Manage asks a second time before forcing. Forced
  deletes are logged.

### Fixed
- Tether Manage › Releases listed `TetherQS-<v>.exe.gz` as a separate row labelled "latest.json"
  without a delete button; it is now part of its release.
- **Custom apps for macOS**: the private link `/q/<token>` serves a Mac browser the TetherQS zip
  with the `.app` folder renamed to `<Name>-Support [<mac id>].app` (the folder name is not part of
  the code signature: codesign and the Gatekeeper verdict unchanged, checked on the Mac); everything
  else gets the exe as before, `/q/<token>/mac` and `/windows` choose. TetherQS on macOS reads the
  mac id (SHA-256 of the token, 16 hex; never the token) from its folder name, fetches the signed
  profile from the new `/q/m/<mac id>`, verifies it with the admin keys, caches it and applies it
  like the Windows trailer; survives self-updates. `--print-custom-profile` diagnostic. Relays:
  tether-api, Caddyfile / nginx.conf / Helm (Content-Type of the prepared file from tether-api).
  Tether Manage: text only.

## [0.5.24] — 2026-11-07
Tether / TetherQS 0.5.24 (Windows and macOS), Tether Manage 0.5.7; relays: tether-api, hbbs, Caddy/nginx config (deployed 2026-11-07).

### Security
- **Update binaries bound to their signed version (W9 rollback)**: both apps now check the minisign
  trusted comment (`file:` and `version:` must be the offered ones). Before, neither did, so a relay
  could offer an older signed build under a higher version. The technician app installs exactly the
  bytes it verified (no second manifest fetch: the version checked is the version installed).
- **Signed release index (W9)**: `download/<channel>/releases.json`, signed with the admin key like
  the policy, names version, file, size, sha256, signature, URLs, flags and rollout. Clients verify
  every download against it (so relays and the CDN are untrusted), keep a serial floor per channel,
  and once they accepted an index never use the unsigned `latest.json` again (the next release
  requires it: `REQUIRE_SIGNED_INDEX`). Expiry after 30 days only warns.

### Added
- **Updates in about a minute**: tether-api counts a release generation (every index or manifest
  change) and answers heartbeats with `200 {"releases": G}`; hbbs pushes `ReleaseHint` (new
  rendezvous message, tag 1001, ignored by old clients) to every host on the WebSocket and once
  after registration; clients check after a random 0-60 s. Fallback polls are jittered.
- **Staged rollouts**: signed ramp per release (default 1 % → 10 % → 50 % → 100 % over 24 h,
  Fast, Immediately), stable bucket per device and release, policy `update.rollout`
  (early/default/late), security releases skip the ramp, **Halt / Resume** in Tether Manage ›
  Releases › Rollouts (devices re-check right before installing).
- **Forced updates never interrupt a session** (both apps): download in the background, install
  when no session or file transfer runs ("Will update after this session").
- **Download CDN** (optional): Tether Manage deploys the update files as Cloudflare Workers Static
  Assets (`tether-dl.thomas-schend.workers.dev`, free plan) on every publish; clients fall back to
  the relays. TetherQS.exe ships as a gzip copy (35 → 15 MB) on the CDN and from the relays
  (Caddy `precompressed`, nginx `gzip_static`).
- Settings › About and Diagnostics (technician app), Help (TetherQS): update state, rollout
  progress, "Update information is out of date".
- Metrics: `tether_api_release_generation`, `…_release_index_serial`/`…_expires_timestamp`,
  `…_devices_by_version`, `…_devices_update_state`, `…_release_downloads_total`, endpoint
  `release_index`; `hbbs_release_generation`, `hbbs_release_hints_sent_total`,
  `hbbs_release_hint_peers_notified`. Grafana API dashboard row "Releases"; alerts
  `ReleaseGenerationMismatch`, `ReleaseIndexMismatch`, `ReleaseIndexExpiringSoon`,
  `UpdateFailuresHigh`, `UpdateStale`.

### Changed
- TetherQS takes the highest version over all relays (was: the first relay with a release) and
  checks after policy changes. Both apps send `If-None-Match` per relay.
- Heartbeat: optional `release_serial`, `update_state`, `update_version` (sent only to relays that
  answer with a release generation).
- Relays: hbbs needs read access to `/var/lib/tether-api/release-generation` (group `tether-api`,
  `server/install.sh`).
- `scripts/make-patches.sh` includes `vendor/rustdesk-server/src/metrics.rs` (it was missing from
  `patches/rustdesk-server.patch`).

### Fixed
- **Unattended access: *Install as service* works on installed Tether (Windows)**. The installer wrote
  `InstallLocation` with quotes, so installing the service failed ("Installer path or name contains
  characters unsafe for cmd.exe", in a box titled "RustDesk Output") and `tether.exe --install-service`
  failed with exit code 0. The value is now unquoted (existing installs get it with the next update), the
  button only creates and starts the service (never the core's full self-install) and shows errors in
  Settings, the row is shown while the service is not running, `--install-service` exits 1 on failure.
- **The service honours the machine proxy**: as LocalSystem it has no IE proxy settings; it now also uses
  the WinHTTP proxy (`netsh winhttp set proxy`, GPO), so it is reachable behind a proxy-only network, at the
  logon screen too. Apps in the user's session are unchanged.
- **Settings made before installing the service are kept**: the permanent password, accepted passwords and
  2FA set before *Install as service* were not copied to the service (the core only imported a config older
  than the exe).
- **The viewer reconnects after *Restart remote computer*** instead of staying at "Restarting remote device".

## [0.5.23] — 2026-11-07
Tether / TetherQS 0.5.23 (Windows and macOS); hbbs and hbbr for the WebSocket bind (W5).

### Security
- **Key exchange version 0 refused outside WebRTC** (Tether and TetherQS): version 0 runs one key
  and one nonce sequence in both directions (keystream and Poly1305 key reuse, reflected frames).
  A Tether host now refuses a viewer that picks 0, and the Tether viewer refuses a host that offers
  nothing else ("This device uses an outdated, insecure encryption; update it"), so no shield is
  shown for such a session. WebRTC (DTLS, version 0 by design) is unchanged. Tether ↔ Tether is
  unaffected (both sides offer and pick 1); stock RustDesk viewers and hosts older than 1.5.1
  (no key exchange versions) are refused.
- **Legacy (non-multiplexed) port forwarding and RDP tunnels refused**: they call `set_raw()` after
  login, which removes the end-to-end cipher. A Tether host refuses them at login and the Tether
  viewer only uses the multiplexed, encrypted tunnel; stock RustDesk viewers' raw tunnels are
  refused.
- **Trust anchor locked**: while policy `settings.server` is off (the default), `key`,
  `custom-rendezvous-server` and `relay-server` are blanked in the core, so a value stored earlier or
  written into the config file is no longer used. The viewer refuses peers given as an address
  (`1.2.3.4`, `host:port`) or as `id@server` (except `id@public`), which bypassed the configured
  servers and their signed server key list, also from `tether://` links and the command line.
- **No plain `ws://` to a server**: rendezvous and relay WebSockets must be `wss://`; an IP endpoint
  (which became plain `ws://`) is refused. Loopback (`127.0.0.1`, `::1`, `localhost`) stays allowed
  for local test servers.
- **hbbs/hbbr WebSocket ports (21118/21119) listen on 127.0.0.1** (`WS_BIND`, default
  `127.0.0.1`): they take the client IP from `X-Forwarded-For`/`X-Real-IP`, which only the local
  Caddy/nginx may set. The Helm chart sets `WS_BIND=0.0.0.0` (its proxy is a separate pod). TCP/UDP
  21115-21117 are unchanged.

### Documentation

- New [docs/encryption.md](docs/encryption.md): how a connection is encrypted end to end, derived
  from the code with file:line references (identities and key storage, registration, rendezvous,
  key agreement and per-direction keys, transport paths, password challenge, who sees what), and
  what hbbs/hbbr can and cannot do. States plainly that hbbs holding the server key can
  impersonate hosts (no host-key pinning, no viewer identity key).
- SECURITY.md: a threat model (assets, trust boundaries, actors with mitigations and
  residual risks). Corrected: the rendezvous WebSocket is authenticated by TLS alone (the server
  key authenticates host keys, not hbbs); WebRTC sessions are protected by DTLS only, not by
  secretbox inside DTLS; TLS 1.2 or 1.3 (rustls defaults), not 1.3 only; `-k` compares a public
  key (configuration check, not authentication); "secrets at rest" are obfuscated with the
  machine uid, the device secret key is unencrypted; no app shows a device its own fingerprint;
  connecting by IP address skips the encryption check; hbbs/hbbr bind all interfaces and the
  installer opens 21115-21117/tcp and 21116/udp; what the relay stores; the update manifest is
  unsigned (rollback to an older signed build, blocking via `minimum_version`).
- README, user guide FAQ and architecture page: security wording matched to the code, with a
  pointer to docs/encryption.md.
- After an independent review: a "Known weaknesses" list (W1-W13, one status line each) in
  docs/encryption.md and SECURITY.md. Added or corrected: key exchange version 0 is reachable with
  non-Tether peers and broken (same key and nonces both ways); legacy port-forward tunnels run
  without the inner encryption; the exact trusted-key rule (`server_keys_for`) and that `key` /
  custom server are local options; plain `ws://` for IP endpoints; hbbs/hbbr WebSocket ports bound
  to all interfaces with client-chosen IP headers when reached directly; password-less ways in
  (resume ticket, file-transfer companion, trusted-device token, recent session); recording consent
  binds honest viewers only; offline guessing from a captured challenge response; keystroke timing;
  LAN lookup reveals the target ID; macOS direct listener not subnet-limited; machine uuid in hbbs
  logs; hbbr may create the server key; native-tls TLS versions; the h1 citation.

## [0.5.22] — 2026-11-07

Tether / TetherQS 0.5.22 (Windows and macOS), Tether Manage 0.5.6; relay parts as listed (hbbs, hbbr,
tether-api, Caddyfile, sysctl, monitoring).

Relays: scaling to 10 000 devices and 3 000 concurrent sessions ([docs/scaling.md](docs/scaling.md):
capacity model, load tests, architecture, cost, rollout). Server-side only; clients and wire
formats are unchanged and old clients keep working.

Relays: **nginx as an alternative HTTPS front end** to Caddy, after benchmarking Caddy (2.10/2.11,
tuned), nginx, HAProxy, Envoy and Traefik for Tether's load ([docs/proxy-benchmark.md](docs/proxy-benchmark.md)).
Caddy stays the default; `PROXY=nginx` switches a node.

### Added
- **`PROXY=nginx` in `server/install.sh`**: nginx mainline and its official ACME module
  (Let's Encrypt via TLS-ALPN-01 on 443, like Caddy) from nginx.org's signed repository (dnf or
  apt, patched by the OS's updates), `server/nginx/nginx.conf` with every Caddyfile route
  (`/ws/id`, `/ws/relay`, `/api/` with buffered bodies, `/download/`, `/q/` via
  `X-Accel-Redirect`, `/readyz/relay`, `/rendezvous/pubkey`, HSTS, HTTP→HTTPS), the same
  `tether-https.service` name with a graceful `reload` that keeps WebSockets, SELinux labels and
  booleans for the confined `httpd_t`, nginx-prometheus-exporter on 127.0.0.1:21125 (where
  Caddy's metrics are). Re-running with `PROXY=caddy` switches back. Per idle TLS WebSocket nginx
  needs 41 KB instead of Caddy's 111 KB (2.7×) and ~45 % less CPU; relaying costs about the same.
- Download budget in the nginx front: `/download/` and `/q/` share 32 parallel downloads × 512 KB/s
  per node (the manifest `latest.json` is exempt), so a release day cannot starve relayed sessions.
- Monitoring for nginx fronts: `deploy/monitoring/nginx/` snippets (`/_metrics/<job>` by source
  IP + bcrypt, `/grafana/` behind basic auth), installed by `deploy/monitoring/install.sh`
  according to the node's `PROXY=`; Prometheus job `nginx` (`REMOTE_PROXY=nginx` for the other
  node), nginx panels on the API dashboard, `TargetDown` covers it.
- Headroom alerts (`tether-headroom` group): egress, CPU and memory above 40 % (what still fits
  under 65 % after losing the largest location), a front above 15 000 WebSockets, listen-queue
  overflows; promtool tests.
- `tools/proxy-bench/`: front-end benchmark (`run.sh`, `summary.sh`, configs for every candidate,
  HAProxy as the uniform client-side TLS layer) and `e2e-nginx.sh`, the end-to-end test of the
  nginx front in WSL (ACME against Pebble, every route, WebSockets and relay-harness through it,
  graceful reloads, uploads, `/q/`, basic auth, metrics restriction). `tools/load/stack.sh`
  takes `FRONT=`.

### Changed
- docs/scaling.md: target architecture revised for failures with headroom: 8 × AX41 over FSN1,
  NBG1 and HEL1 (€472/month) carry the pessimistic peak at 53 % of port and CPU with a whole
  location down, with the step-by-step path from today's two nodes by device count. Relay CPU
  re-measured at 1 Gbit/s per node: 3.2–3.5 PC cores per relayed Gbit/s (was 4.4, from one
  0.5 Gbit/s run).
- Monitoring basic-auth hashes are bcrypt cost 5 (Caddy and nginx accept them; nginx checks them
  in the worker that carries the WebSockets). Existing hashes keep working.
- `ip_local_reserved_ports` now 21114-21126 (nginx `stub_status`).

### Fixed
- `tools/load/stack.sh` moved the bench Caddy's metrics port too (it took the production 21125).

### Added
- **Mac build runner** ([docs/mac-build-runner.md](docs/mac-build-runner.md)): builds on the Mac
  start from the PC through Tether file transfer alone, also while the Mac's screen is locked, for
  several projects at once. A user LaunchAgent (`tools/macbuild/mac/runner.py`, no sudo) runs only
  jobs signed with a registered sender's ed25519 key (`ssh-keygen -Y`, per-user and admin
  namespaces), refuses replays and expired jobs, and runs one job at a time, fairly across
  senders, with a log, status file, timeout, cancel, disk quota, retention, `caffeinate` and a
  per-job `sandbox-exec` profile that keeps senders out of each other's folders. Secrets (such as
  the signing p12) travel per job and are deleted when it ends. A step that must wait for an
  unlocked screen (replacing the running app) is deferred until the session is unlocked. PC client
  `tools/macbuild/macbuild.py` (keygen, register, submit, wait, log, fetch, cancel,
  update-runner); Tether's own Mac build as a job: `tools/macbuild/jobs/tether/submit.sh`
  (temporary keychain, designated-requirement check, dmg without the Finder AppleScript, app swap
  after unlock with rollback). Unit tests: `tools/macbuild/test_macbuild.py`.
- **Advanced mode** in the technician app for people with hundreds of machines
  ([docs/advanced.md](docs/advanced.md)): the home view becomes the host inventory: one list of recent, hand-added, imported and (with Team)
  organisation devices; virtualised, search under 2 ms per keystroke on 5,000 hosts; fuzzy search
  with `#tag`, field filters (`os:`, `ver:<`, `seen:<7d`, `is:online` …) and AND / OR / NOT;
  namespaced, coloured tags with bulk edit; tag rules; saved searches; pins, names and private notes;
  Ctrl+K command palette and full keyboard control (Enter connect, Shift+Enter files, Alt+Enter view
  only); open-sessions panel (Ctrl+Alt+Del, lock, restart); per-host session history; JSON/CSV
  import and export (notes left out unless chosen). Switched with **Hosts** on the home view or in
  Settings; loaded on demand, so the simple view starts as before. New policy feature `ui.advanced`
  (`off`, `available` (default), `forced`).
- **View only** sessions from Advanced mode (and `--view-only`, which was passed but ignored): the
  host refuses input for that session; the device's own view-only setting is restored afterwards.
- **Online status** for many IDs at once (batched hbbs online query). hbbs now also answers online
  queries on the `/ws/id` WebSocket path Tether clients use; without the relay update the list
  shows "Online status needs a relay update".
- **Team access** ([docs/api.md](docs/api.md#team-technician-endpoints)): each technician app has its
  own Ed25519 key; an administrator adds it to the team roster on the new **Team** page of Tether
  Manage. Members then read the organisation's devices (no IP addresses) and share tags, names,
  rules and saved searches (`/api/team/*`, signed requests, revision check with three-way merge on
  conflicts, size and rate limits); members with the audit flag see a host's session log.

- Relay monitoring ([docs/monitoring.md](docs/monitoring.md)): Prometheus metrics in hbbs
  (127.0.0.1:21123: online hosts by path, connections, registrations, RegisterPk results, punch
  holes, brute-force refusals, relay health / load / hand-outs, failover state and transitions,
  TURN allocations, traffic and drops), hbbr (127.0.0.1:21124: sessions by transport, pairing,
  waits and timeouts, relayed bytes, downgrades, blocks, draining) and tether-api (`/metrics` on
  21120 for loopback only: requests by endpoint and status, latency histogram, workers vs cap,
  busy and body timeouts, active devices, data dir size), all with process metrics; Caddy's
  metrics on 127.0.0.1:21125 with the admin API still off. `deploy/monitoring/`: installer
  (`install.sh target|monitor`), Prometheus (30 days) with alert rules and their promtool tests,
  Alertmanager (Telegram ready, off by default), node_exporter, blackbox probes of each node's
  public endpoints from the other node, six provisioned Grafana dashboards at
  `https://<monitoring node>/grafana/` behind Caddy basic auth plus Grafana login, and
  `/_metrics/*` on the other node for the monitoring node's IP and password only. Helm:
  `metrics.enabled`, `metrics.serviceMonitor.enabled`. End-to-end test
  `scripts/test-monitoring.sh`.

### Fixed
- **hbbs: hosts behind a busy NAT took minutes to come back after an hbbs restart.** Every
  WebSocket reconnect sends RegisterPk, and upstream allows 32 per source IP per minute. A
  RegisterPk that repeats a host's registered uuid and key now passes that limit (2 000 hosts
  behind 20 IPs: back in 5 s instead of ~200 s). The limits are configurable
  (`IP_BLOCK_PER_MIN`, `IP_BLOCK_IDS_PER_DAY`; `tether-hbbs.service` sets 300 and 5 000).
- **hbbs/hbbr: reconnect storms overflowed the listen backlog** (128): 18 040 SYNs dropped when
  10 000 clients reconnected at once. Now 8192 (with `net.core.somaxconn` 8192): none dropped.
- **tether-api: heartbeats of large sites were refused.** The limit of 30 heartbeats per IP per
  minute hit every site with more than ~450 devices behind one IP; it now applies only to devices
  the API does not know yet. The device list holds 50 000 devices (was 10 000).
- **tether-api: slow custom-app downloads (`/q/<token>`) blocked the API.** Each held one of 32
  workers for the whole download. With the new Caddyfile, tether-api prepares the file once and
  Caddy sends it (`X-Accel-Redirect`); old and new Caddyfile and tether-api work in any
  combination. Helm: the api pod's Caddy serves `/q/`.
- hbbs: the punch-request log (admin command `pr`) is capped at 10 000 entries instead of growing
  for as long as hbbs runs; no global lock per WebSocket ping.

### Changed
- **hbbr uses mimalloc** instead of musl's allocator: 30–38 % less CPU per relayed Gbit/s.
- `server/sysctl/90-tether.conf` (installed by `install.sh`): conntrack table, accept queues,
  UDP buffer for hbbs (`-M 8388608` in the unit), BBR, reserved service ports. tether-api unit:
  `LimitNOFILE=65536`.
- Helm: `examples/scale-10k.yaml` with measured sizes (the chart defaults are for small installs).
- `tools/load`: load generator (`tether-load`, built by `scripts/build-relay.sh`) and scripts for
  registrations, relay traffic, tether-api, downloads and restarts; results in
  `tools/load/results`.


## [0.5.21] — 2026-11-07

Clients: picture quality (colours, still-picture sharpening for AV1). Relays: the security fixes below,
deployed on both relays on 2026-11-06 (no client update needed for them).

### Security
Relay fixes from the code audit. They take effect when the relay's `hbbs`, `tether-api` and
Caddyfile are redeployed (Helm: the proxy ConfigMap and the hbbs/api images). Clients and wire
formats are unchanged.
- **hbbs: any client could take over a host's signalling path.** A connection that only named a
  host's ID (`RegisterPeer`) was kept as that host's signalling path, and its heartbeats moved
  the host's address to it, so punch-hole, relay and ICE messages for the host (with the
  controller's IP and TURN credentials) went to the attacker and the host looked offline. Now a
  connection becomes a host's path only when its registration is accepted: a `RegisterPeer` from
  the host's IP with a known key, or a `RegisterPk` that passes upstream's UUID/key checks. Only
  the connection that is the current path refreshes it.
- **hbbs trusted a client-sent `X-Real-IP`.** Caddy passed it through, so any client could pick
  the IP hbbs used for its brute-force blocker, IP-change tracking and same-IP checks. hbbs now
  takes the last `X-Forwarded-For` hop (the peer Caddy saw, set by Caddy itself), and Caddy
  overwrites `X-Real-IP` (read by hbbr) on every hbbs/hbbr route, in `server/caddy/Caddyfile`
  and the Helm proxy template.
- **TURN took rendezvous traffic from hosts behind the same NAT as a TURN peer.** Datagrams from
  any port of a peer's IP went to the TURN allocation for as long as it lived (up to 12 h): such a
  host's registrations were lost (it looked offline) and its UUID and key reached the TURN
  client. A controller could aim this at a host on purpose. Now only the exact address an
  allocation sent to within the last 5 minutes is routed to it, and nothing that parses as a
  rendezvous message is.
- **TURN request limits could be bypassed.** The cap on unauthenticated requests (50/s, each
  one makes the TURN library keep a nonce for an hour) skipped any request that merely carried a
  MESSAGE-INTEGRITY attribute; it now applies to every request whose MESSAGE-INTEGRITY does not
  verify. The first client address of a credential is recorded only for a verified request, and
  that table is capped (100 000 live entries) and pruned by expiry instead of growing without
  bound.
- **tether-api: one slow client blocked the whole relay API.** Requests were served one at a
  time with no timeout, so a client trickling a body, or a slow custom TetherQS download, held up
  every heartbeat, policy fetch, audit post and admin call. Requests are now served concurrently
  (up to 32, then 503); bodies are read and responses written outside the state lock; every read
  and write on a connection times out after 30 s and a body must arrive within 60 s plus
  64 KiB/s. Caddy reads API request bodies up to 512 KiB whole before passing them on. All size
  and rate limits are unchanged.

### Fixed
- **Wrong colours in the technician app with VP8/VP9/AV1.** The host converts the screen with the
  BT.601 matrix but the bitstream does not say so, and the app's WebCodecs decoder used BT.709:
  saturated colours were off by up to 30 levels (pure green 192 shown as 163, blue tinted
  green, reds lighter). The decoder is now told the host's matrix; colours match the remote
  screen within a level. This was the largest part of the picture-quality gap to AnyDesk
  (luma PSNR on the quality test page 32.5 -> 38.4 dB with this fix alone). Hardware H.264/H.265
  hosts are unchanged.

### Changed
- **Sharper still pictures with AV1 (GPU-less hosts).** When the remote screen stops changing,
  the host now refines the still picture with up to ten extra AV1 frames at the encoder's best
  quantizer range (upstream refined only VP8/VP9/H.264/H.265; AV1, which Auto picks on hosts
  without a GPU, kept the first, coarse picture). The refinement strength follows the bitrate the
  link allows (Balanced: full, a congested link: less), and the next change on the screen is
  coded at the normal quality again, so motion, latency and bandwidth under motion are
  unchanged. Together with the colour fix: 39.2 dB against AnyDesk's 35.3 dB on the same VM,
  at about the same bytes per page; see "Image quality vs AnyDesk" in `docs/performance.md`.

### Added
- Picture-quality bench: `tools/bench/quality.html` (deterministic test page), `quality-run.sh`,
  `quality-measure.py` (PSNR Y/Cb/Cr, SSIM, MS-SSIM, text sharpness and colour fringing against
  the host's own screenshot), `quality-table.py`, `quality-view.mjs` (Tether viewer canvas over
  CDP), `xgrab.py` + `udp-stamp.mjs` (a viewer on Xvfb in WSL, e.g. AnyDesk for Linux),
  `qgrab.ps1` / `qperf.ps1` (the VM's own screenshot; its bytes sent and CPU per second).


## [0.5.20] — 2026-11-06

### Fixed
- **TetherQS: with two connections the permissions could not be changed.** Both session cards
  were squeezed into the fixed 420x560 window, and each card's permission list shrank to a
  sliver (or to nothing with an update notice or "Allow admin access" shown), so no switch could
  be seen or clicked. With more than one session the cards now keep their full height and the
  list of cards scrolls; every switch sends the change for its own connection. The technician
  app's connection window (one tab per connection) was not affected; both are covered by
  `apps/desktop/e2e/cm-two-clients.e2e.mjs`.
- **Session toolbar popped up whenever the pointer touched the top edge**, covering title bars
  and tabs of the remote screen, so they could not be clicked. The hidden toolbar now comes back
  only from a small handle at the top centre (hover about 300 ms or click); it never appears
  while a mouse button is held, and it hides shortly after the pointer leaves it. Pin keeps it
  up as before; full screen and window behave the same. Clicks anywhere else at the top edge go
  to the remote computer.
- **Selection rectangles on the remote screen could not be moved (e.g. the screenshot tool, seen
  with the macOS technician app).** A drag that reached the top edge brought up the toolbar,
  whose bar then took the next press meant for the selection; and a quick drag sent its last
  position only after the release (moves wait for the next animation frame, which WebKit, the
  engine of the macOS app, often ran only after the button was up), so the remote side saw a
  click instead of a drag. Presses and releases now go out after the pending position, and the
  toolbar no longer appears during drags. Covered in Chromium and WebKit by
  `apps/desktop/e2e/viewer-mock.e2e.mjs` (mock mode, no Tauri).
- **macOS: minimizing the "Session active" window left the Tether main window on screen.** The
  connection window (`--cm` process) told the main window to minimize only once, when the
  session started. Now it does so every time the connection window becomes minimized during a
  session (yellow button, Dock click, session start); it checks the window every 300 ms, since
  macOS reports no minimize event. Windows is unchanged (the main window is hidden for the whole
  session there).

### Relays
- **Backup relays.** A `RELAY_SERVERS` entry may end in `|backup`
  (`<address>[|<health URL>][|backup]`). hbbs hands out healthy primary relays only, even when a
  backup is less loaded, and switches new sessions to the healthy backups only while no primary
  passes its health check (checked every 3 s, 2.5 s timeout; back to the primary on the first
  check it passes). Each switch is logged once at INFO (`relay failover: ...`); the hbbs admin
  command `rs` marks relays `primary`/`backup`. Existing entries are unchanged. Use:
  `RELAY_SERVERS='<hetzner>|https://<hetzner>/readyz/relay,<oracle>|https://<oracle>/readyz/relay|backup'`.
  See [docs/relay-ha.md](docs/relay-ha.md).

## [0.5.19] — 2026-11-06

### Fixed
- **Typing stopped working in sessions (Windows technician app 0.5.18).** With "Send system keys"
  on (the default), the session window threw away every key that came through the webview,
  trusting the keyboard hook to have sent it. When the hook was not catching keys - Windows
  silently removes a hook that answers too slowly, and turning focus away and back could leave a
  stale hook (rdev's `exit_grab` race) - nothing reached the remote computer, to Windows and Mac
  alike, until "Send system keys" was turned off. Now every key that reaches the window is sent
  (a key the hook took never gets there), the hook is installed once and kept, and it only takes
  keys while the foreground window of the active desktop belongs to that Tether: a second Tether
  (or one on another desktop) can no longer catch another window's keys. The hook also no longer
  asks Windows for the character of every key of every program (that could break dead keys such
  as ^ and ´ elsewhere); it asks only for AltGr characters towards a Mac, without changing the
  keyboard state. The keyboard end-to-end test now runs with the hook installed.
- **macOS: Accept needed two clicks.** The first click into an inactive Tether window only
  activated it. All windows of Tether and TetherQS now take that first click as a click.

## [0.5.18] — 2026-11-06

Tether / TetherQS 0.5.18 (Windows and macOS). Windows 0.5.17 was published before these
fixes were merged; macOS goes from 0.5.16 straight to 0.5.18 and gets everything in 0.5.17 too.

### Fixed
- **Host session: the app icon toggles only the connection window.** Clicking Tether on the
  taskbar or in the Dock during a host session restored the main window together with the
  connection window, and the next click minimized only the connection window, so the main window
  stayed in the user's way. Windows: the main window is now minimized and taken off the taskbar
  for the session (the connection window's button is the only Tether button), starting Tether
  again (pinned icon, Start menu) toggles the connection window, and the main window is back on
  the taskbar, minimized, when the last session ends. macOS: the connection window answers the
  Dock click before its restore animation (the main process gave up after 500 ms and opened the
  main window too), and the main process never opens the main window on a Dock click while a host
  session is active.

- **Keyboard only partly working after Alt+Tab, the Win key or Alt+Space.** A key whose release
  the session window never saw (focus taken by the local Alt+Tab, Start menu, PowerToys Run or
  Windows search) stayed pressed on the remote computer, and later presses of that modifier were
  dropped. Every held key is now released on the remote side when the window loses the focus.

### Added
- **Keyboard between PC and Mac.** Towards a Mac, Ctrl works as ⌘ (Ctrl+C, Ctrl+V…), the Win key
  as Control, Ctrl+Y as redo, Home/End as line start/end, Ctrl+arrows as word jumps, Alt+F4 as ⌘Q,
  and AltGr characters of German and other layouts (@ € [ ] { } \ | ~) arrive as typed. From a Mac
  the other way round (⌘ = Ctrl, ⌘←/→ = Home/End…). On by default when the platforms differ,
  per session in the new **Keyboard** menu of the session toolbar, which also sends ⌘⌥Esc (Force
  Quit) to a Mac. See docs/keyboard.md.

- **System keys go to the remote computer** (Windows technician app): while a session window is
  active, Win, Win+R, Alt+Space, Alt+Esc, Ctrl+Esc, Print… reach the remote computer instead of
  this PC (low-level keyboard hook, only while the window has the focus and no text field is
  active). Alt+Tab stays local unless **Keyboard → Send Alt+Tab** is on. Ctrl+Alt+Home gives the
  keys back to this PC until the next click into the picture. Turn off with **Keyboard → Send
  system keys**.

- **Viewer: sharpening.** The remote picture is scaled to the window and sharpened in one WebGL2
  pass (a luma unsharp mask with a noise gate, clamped to the neighbourhood so it cannot make
  halos or ringing; frames are uploaded from the decoder without a CPU copy). Toolbar → Image
  quality → **Sharpening**: **Auto** (default: only when the picture is scaled), **Strong**,
  **Off** (the previous 2D canvas path). Remembered per user on the PC. Without WebGL2, or when the
  GPU context is lost, the viewer falls back to the 2D canvas by itself. Measurements in
  `docs/performance.md` ("Sharpening"); fixture `apps/desktop/e2e/sharpen-quality.mjs`, session
  check `apps/desktop/e2e/sharpen-e2e.mjs`.

## [0.5.17] — 2026-11-06

Tether / TetherQS 0.5.17 (Windows only; macOS gets these changes with 0.5.18), Tether Manage 0.5.5;
on the relays hbbs, tether-api and the Caddyfile (deployed 2026-11-06).

### Security
- **Tether Manage: policy serial only from signed documents.** The next policy serial came from
  `/api/admin/status` `policy_serial`, which a relay can set to anything: `u64::MAX` overflowed and
  ended publishing for good. It now comes, like the server key list serial, only from policies a
  relay serves that verify with the admin key and from this PC's own `policy/published/*.json`,
  with an overflow check and a clear error.
- **Tether Manage: the saved server private key is readable by the current user only.**
  "Save key files…" creates `id_ed25519` with a protected ACL that grants only the current user's
  SID (0600 on unix), warns that it is the private server key, and offers **Delete key files**
  until it is deleted.
- **Tether Manage: "Every relay is switched" is checked.** hbbs reports the key it signs with
  (`/pubkey` on its health port, `https://<relay>/rendezvous/pubkey` through Caddy and the Helm
  proxy); Manage enables the step only when every relay reports the new key and names the ones
  that do not.
- **Rollback floor for the server key list.** Tether and TetherQS keep the highest accepted key
  list serial in `server-keys.serial`; deleting `server-keys.json` no longer lets an older, validly
  signed list back in.
- **Tether Manage: vault format version.** `keys.json` with server keys is written as format 2,
  which Tether Manage before 0.5.5 refuses to open (instead of dropping the server keys when it
  saves). Unknown fields are kept; a vault of a newer format can be used but is never saved.
- **Size limits while reading.** Tether and TetherQS read the policy and key list answers with a
  hard limit (stop after limit + 1 bytes) instead of reading the whole answer first.

### Relays
- hbbs (`patches/rustdesk-server.patch`) and the Caddyfile (`/rendezvous/pubkey`) must be updated
  for the switch check; until then Manage keeps the step closed for that relay. hbbr and
  tether-api are unchanged.

### Fixed
- Alt+Space in a session opened PowerToys Run / Windows search on the technician's PC.

- **No more freezes in ~3 s steps when the screen content suddenly gets heavy** (seen on a Mac
  host with H.265: a switch to full-screen noise or photos froze the picture 4 times for ~2.7 s).
  The host's video loop now treats a frame the connection has not taken within 1 s as a full
  link and halves the bitrate at once (without adjustable bitrate: the frame rate), instead of
  waiting seconds for the delay probes to confirm it (docs/performance.md).

- The host's start-up fast path doubles the frame rate per clean delay reply (up to the viewer's
  cap) instead of jumping straight to it, and only during start-up: a jump to 120 fps offered 8x
  the bytes to an unmeasured path (4 s of queue in the simulation, now 1.2 s), and a jump at any
  time undid the guard that keeps a frame rate which just congested from coming back at once.
  Clean links still reach 60 fps within about a second.

### Added
- The session shows when the person at the remote computer has turned off control of mouse and
  keyboard.

- Statistics overlay: draw time per picture and the sharpening in use. Debug measurement mode
  (`localStorage["tether.renderSync"] = "1"`): each draw waits for the GPU, so the draw time includes it.

- **Session audit log.** tether-api now accepts the connection, file-transfer and alarm records
  hosts post (`POST /api/audit/conn|file|alarm`; until now every session logged "Audit post
  dropped … 404") and stores them as daily JSON lines, 90 days or 50 MB (`AUDIT_RETENTION_DAYS`,
  `AUDIT_MAX_MB` in `api.env`), size- and rate-limited, deduplicated by nonce. Signed
  `GET /api/admin/audit?since=&limit=&device=` reads them newest first. Tether Manage › **Sessions**
  merges the records of every relay: time, host, technician, IP, action (with file paths),
  duration, search, 24 h to 90 days, CSV export. Unauthenticated telemetry: see SECURITY.md.
  Deploy: the new tether-api binary only (Caddy already routes `/api/*`). Regression check:
  `apps/desktop/e2e/audit-e2e.mjs`.
- Host log: one `fluxrt video/min` line per minute while video is sent (encode time avg / p95,
  fps, kbit/s, largest frame, key frames, frames not taken within 1 s / 3 s, QoS fps / ratio /
  target), so long sessions can be diagnosed from the host log. Replaces the 5 s `fluxrt encode`
  line.

## [0.5.16] — 2026-11-06

Windows and macOS. macOS: the server key rotation client (0.5.15 already had the AV1 change).

### Added
- **Server key rotation without reinstalling clients** ([docs/key-rotation.md](docs/key-rotation.md)).
  The admin key now also signs a **server key list** (`GET /api/server-keys`, cached as
  `server-keys.json`): Tether and TetherQS trust exactly its keys (without a list: the built-in
  `TETHER_PUB_KEY`), present its first key to hbbs/hbbr, and reject lists with a lower serial.
  hbbs and hbbr accept the keys in `KEYS_ACCEPT` besides their own (`/etc/tether/keys.env`, Helm
  `key.accept`), so relays can sign with a new key while devices still present the old one.
  Tether Manage › Keys › **Server key**: generate the new key (sealed in the vault), publish the
  list to every relay, count the devices that report it (heartbeat `server_keys_serial`), save the
  key files and the relay commands (`server/rotate-key.sh switch|retire|rollback`), retire the old
  key. Regression check: `apps/desktop/e2e/keyrot-e2e.mjs`.
- A viewer whose server key is not trusted, or not accepted, now says "Server key mismatch: …"
  instead of the generic "could not be end-to-end encrypted".

### Changed
- **Auto codec picks AV1 on more hosts without a GPU.** The one-time AV1 speed test allowed 90 ms
  per key frame and 30 ms per frame; a GPU-less 1080p host failed it and stayed on VP9 for good,
  although AV1 was smoother there in every stress phase (docs/performance.md). Limits are now
  400 ms / 50 ms and every host reruns the test once (`av1-test-2`). Measured on a GPU-less
  Windows host: scrolling p95 +475 ms -> +121 ms, no more freezes under full-screen changes.

### Upgrade order
1. Relays: new hbbs, hbbr and tether-api (the heartbeat accepts `server_keys_serial`).
2. Clients: this version on every device. Older versions cannot follow a rotation.
3. Only then rotate.

## [0.5.15] — 2026-11-06

### Fixed
- **Heavy screen changes stay within the bitrate.** Once the connection cannot keep up (quality
  lowered by the bitrate control), the VP8/VP9/AV1 encoders may now use their coarsest steps, so a
  photo or a full-screen change is coarse for a moment instead of producing multi-second frames.
  A VP8 session behind a TLS-inspecting proxy no longer drops into "Reconnecting" under heavy
  changes (docs/performance.md).
- **Mac hosts: smooth picture under heavy screen changes.** A Retina display is streamed at its
  logical size, which can be odd (1728x1117 on a 14" MacBook Pro). The viewer's hardware video
  decoders (WebCodecs) reject odd frame sizes, so every Mac session fell back to decoding in the
  app and shipping raw pictures (about 8 MB each) to the window. The Mac host now captures at even
  dimensions (1728x1116), so WebCodecs decodes Mac sessions again.
- **No more minute-long delay or viewer crash when the native decoder is used.** The fallback
  path sent every decoded picture to the window without waiting; under heavy changes the queue
  grew without bound (measured on a Mac: 67 s median delay, then the viewer quit). It now sends a
  picture only after the window drew the previous one (newest picture wins).

## [0.5.14] — 2026-11-05

Windows only (Tether and TetherQS); macOS stays on 0.5.13.

### Fixed
- **One connect could open two session windows to the same device** (Windows technician app,
  since the main window and `--connect`/`tether://` open sessions in the running Tether): a
  double-clicked Recent card, Enter pressed twice or a link opened twice each started its own
  session, and a window stuck on "Connecting…" could stay in front of the working one. A request
  for a device that already has a session window of that type (remote control or file transfer)
  now brings that window to the front. Regression check: `apps/desktop/e2e/connect-once-e2e.mjs`.

## [0.5.13] — 2026-11-05

macOS only (Tether and TetherQS); Windows stays on 0.5.12 (no Windows change).

### Fixed
- **A Mac could not be controlled by keyboard after a session started.** Since 0.5.12 the host
  minimizes its Tether windows when a session starts, but Tether stays the active app. The
  protection of Tether's own windows treated "Tether is the active app" as "a Tether window has
  the keyboard" and dropped every key from the technician (with the notice "The Tether window on
  the remote computer can only be used by the person at that computer."). Keys are now dropped
  only while the active Tether also has a window on screen.
- **Mouse and keyboard stopped reaching a Mac shortly after a session started.** macOS injects
  remote input on Tether's main thread; with every Tether window minimized (0.5.12) App Nap
  throttled that thread, so the first clicks worked and then nothing arrived. Tether now opts out
  of App Nap (`NSProcessInfo beginActivity`, user-initiated, latency-critical; idle system sleep
  stays allowed).

## [0.5.12] — 2026-11-05

### Fixed
- **Host windows during a session:** when someone connects, the main window now minimizes
  together with the connection window. On Windows the connection window has its own taskbar
  button, so a click on it restores and minimizes it (before, both windows shared one grouped
  button whose click only showed thumbnails, so neither could be minimized from the taskbar). On
  macOS a click on the Dock icon during a session toggles only the connection window (minimize
  when shown, restore when minimized, any number of times) instead of only ever restoring it.
  Chat, a new request and a recording request still bring the connection window back.
- **Tether Manage 0.5.4, Download page:** clicking inside the preview (the Windows / macOS switch or a
  Download button) no longer blanks it. Its relative links resolved against Tether Manage itself
  and navigated the preview frame away; they now do nothing in the preview. **Preview** always
  redraws the page, even when the texts did not change (before, it stayed blank until the page was
  left and reopened).

## [0.5.11] — 2026-11-05

### Changed
- **Main window:** the recordings list moved out of the main window into **Recordings**, opened
  with the new camera button next to Settings in the title bar (Settings-style dialog, same
  features: Play, Show in folder, Delete, Open folder, folder path, live updates). The main
  window no longer scrolls: This device and Remote device always sit side by side and only the
  Recent list scrolls.

### Fixed
- Session window: minimized from full screen (toolbar Full screen, then Minimize), it comes back in
  full screen when restored from the taskbar or Dock instead of as a normal window. A maximized
  window already came back maximized; an e2e (`e2e/session-maxrestore-e2e.mjs`) now checks both.

## [0.5.10] — 2026-11-05

### Fixed
- Host window: a second session (e.g. a file transfer next to the screen session) no longer
  brings the minimized window back on macOS. The published 0.5.9 builds were made before this fix.

## [0.5.9] — 2026-11-05

### Added
- **File transfer: select several files and folders at once.** Click, Ctrl/Cmd+click, Shift+click,
  Ctrl/Cmd+A and the arrow keys select in either pane; Upload/Download ("Download 3 items") and
  drag and drop send the whole selection, one job per item, two at a time with the rest queued,
  and the transfer list shows how many finished and the overall progress. Delete on the remote
  pane removes all selected items after one in-app confirmation (no browser dialog).

### Changed
- **The host window gets out of the way during a session** (TetherQS and Tether's connection
  window on the computer being supported): when a session starts it minimizes to the taskbar
  (Dock on macOS), never to the tray, so it can always be reopened; restored by hand it stays
  open. A new incoming request or a recording request restores it and brings it to the front.
- **Chat messages are always seen:** each message from the technician restores the host window,
  switches to the Chat tab, scrolls to the message and flashes the taskbar button (no focus
  change).
- **macOS: one Tether icon in the Dock.** The connection window on a controlled Mac no longer adds
  a second Tether icon while the main Tether runs; a click on the Tether Dock icon brings it back
  (also from minimized) and opens the main window if no window is shown. Details:
  [docs/macos.md](docs/macos.md#windows-and-the-dock).

### Fixed
- Tether's connection window kept showing Accept/Decline after the user accepted an incoming
  session; it now shows the active session.
- File transfer: a downloaded folder's file list no longer replaces the remote pane's listing
  while the download runs; a folder's progress bar uses the folder's total size.
- A cancelled transfer is shown as cancelled instead of staying "running".
- Deleting a folder on the remote device removes it with everything in it (before, nothing
  happened: the core only listed the folder's files). New command `fs_remove_empty_dirs`.

## [0.5.8] — 2026-11-05

Windows only (Tether and TetherQS); macOS stays on 0.5.7 until the next release.

### Added
- **Recordings are easy to find.** When a recording stops, a "Recording saved" card shows the file
  name with **Open** and **Show in folder**, and the upload status when recordings are uploaded.
  The main window lists all recordings (date, device, ID, length, size) with Play, Show in folder
  and Delete, the folder in use and **Open folder**.
- **Settings → Recording:** the recording folder with a folder picker (unless policy locks
  `recording.folder`), and the recording mode, upload target and retention set by policy.

### Changed
- Recording files are named `<date>_<time>_<device name>_<ID>.webm|mp4` instead of
  `outgoing_<ID>_<time>_display0_<codec>`. Older files are still listed, uploaded and pruned.
- TetherQS shows "Recording allowed" instead of "REC" once the user allowed recording.

## [0.5.7] — 2026-11-05

Re-release of 0.5.6 with the correct update-signing key; the code is the same as 0.5.6. The 0.5.6
files first published on the relays were built before these fixes and lacked:

- **The correct updater key.** They carried the key from before the 2026-11-04 key reset
  (`43DFAF08CF9D9DD2`; releases are signed with `1AD0C3FBDCA3B4EA`), so auto-update fails with
  "The signature was created with a different key". 0.5.5 and the published 0.5.6 for Windows
  cannot update themselves: install 0.5.7 once by hand (Tether and TetherQS alike); later updates
  install by themselves.
- **The Alt freeze fix** (a lone Alt from the technician no longer puts TetherQS into keyboard menu
  mode).
- **The WebRTC Disconnect fix** (Disconnect in TetherQS over P2P / Direct (LAN) no longer makes
  the technician reconnect).
- **The macOS window-guard fix** (clicks on Tether's own windows on a Mac host are blocked and the
  technician gets the notice).

## [0.5.6] — 2026-11-05

### Security
- **The technician can no longer use Tether's own windows on the remote computer.** Clicks, wheel
  and keys from a session never reach the host's connection window, TetherQS, the main Tether
  window or Tether Manage, so a technician cannot switch on their own permissions, approve a
  consent prompt (recording, admin access) or change settings. Checked on the host for every event
  right before it is injected (also in TetherQS's elevated helper): a press over a Tether window is
  dropped with its release; keys are dropped while a Tether window is in front, except modifiers,
  Alt+Tab, Win+Tab / Cmd+Tab, Ctrl+Alt+Del. Pointer moves still pass, local input is unaffected,
  always on. The technician gets a short notice. Details and limits: SECURITY.md.
- File transfer refuses to read or change Tether's own configuration (keys, password, permissions)
  and installation folder on the host.
- macOS host: same filter (tested on a Mac, see Fixed).

### Changed
- **Direct (LAN) on the same network, also behind a proxy and for TetherQS without admin
  rights.** A WebRTC session whose selected ICE pair runs between two private addresses
  (RFC 1918, link-local, IPv6 ULA) is now labelled **Direct (LAN)** instead of P2P; the viewer
  log names the pair (`WebRTC selected pair: ...`). Behind a proxy WebRTC is no longer switched
  off but runs LAN-only: no STUN/TURN server, only private host addresses, remote candidates on
  public addresses dropped, so nothing bypasses the proxy towards the internet and two PCs on one
  LAN still connect directly (both sides need this version; `network.direct = off` still turns it
  off). TetherQS without the `Tether QS` firewall rule gets its LAN path this way too: its own
  outbound ICE checks open the stateful firewall. The LAN lookup now also sends each adapter's
  subnet broadcast (Hyper-V / VPN adapters) and skips loopback.

### Fixed
- **macOS host: clicks on Tether's own windows are now actually blocked, and the technician gets
  the notice.** The Dock owns a transparent window over the whole screen (layer 20, above normal
  and floating windows), so the hit test always found the Dock and never a Tether window. The
  Dock's window is now skipped. The notice check also waits for the pointer moves queued before
  the click (macOS injects on the main queue), so a fast move-and-click is judged at its real
  position.
- **Updates work again: 0.5.5 builds carried an outdated update-signing key.** They were built
  with the key from before the key reset, so every update signed by Tether Manage failed with
  "The signature was created with a different key than the one provided". Install 0.5.6 once by
  hand; after that updates work again.
- **A lone Alt (or Alt+F4) from the technician no longer freezes a Tether window on the host.**
  Alt passes for Alt+Tab, but with F4 dropped Windows saw a lone Alt tap and put the window into
  keyboard menu mode, where its page stalled until the next key or click. The host now sends an
  unassigned key (VK 0xE8, as AutoHotkey does) right before such an Alt release, so menu mode never
  starts. Alt+Tab, Win and Ctrl+Alt+Del work as before; other windows still get a lone Alt.
- SCTP tests of the no-congestion-control sender failed on Windows: they tick the test bridge in
  1 ms sleeps, which Windows stretches to 15.6 ms, so T3-rtx fired before the SACKs arrived. The
  tests now request 1 ms timer resolution; the transport itself was not at fault.
- **Disconnect over WebRTC (P2P / Direct (LAN)) keeps the technician disconnected.** Clicking
  Disconnect in TetherQS ended a WebRTC session with "Reset by the peer" on the technician side,
  which then reconnected (and TetherQS docked its window again); the relay path was fine. The host
  closed the peer connection while the close reason was still queued in SCTP, so it never arrived.
  Closing now waits (at most 2 s) until the peer has acknowledged everything sent, and the
  receiving side hands over data that arrived before a stream reset instead of dropping it.
  The host's session cleanup also closed the peer connection directly, without that wait, and won
  the race whenever the close reason was not acknowledged within a few milliseconds (seen with both
  apps on one machine); it now closes through the same flush.

## [0.5.5] — 2026-11-05

### Added
- **Direct connections on the same network.** Two devices on one LAN (e.g. a Windows PC and a Mac
  at home) no longer send the picture through the relay in Amsterdam: the viewer looks for the
  host on the LAN while it asks the relay, and races a direct connection against the relay. The
  first path that completes the end-to-end key exchange wins, so nothing gets slower when direct
  fails; corporate PCs (proxy, outbound UDP blocked) keep using the relay with no added delay.
  The host must prove its relay-signed key on the direct path too, and applies the same password
  / Accept / permission checks. The session window shows **Direct (LAN)** or **Relay**.
  New policy `network.direct` (`auto`, default / `off`). The host listens (TCP 21118, UDP 21119,
  local subnet) only where that raises no firewall prompt: the Windows installer adds the rule
  `Tether`; TetherQS on Windows only with an admin-created rule `Tether QS`; macOS while the
  application firewall is off (the Mac asks once for Local Network access). Both devices need
  this version.
- **Direct connections across networks (IPv6, NAT hole punching).** With `network.direct = auto`
  and no proxy, the viewer also sends a WebRTC offer through the relay's WebSocket; ICE connects
  directly over global IPv6 or by punching through both NATs, badges **Direct (IPv6)** / **P2P**.
  A ready relay waits at most 0.4 s for it. STUN is answered by our own hbbs on UDP 21116 (no
  public STUN server, no new port). With a proxy nothing changes: no offer, relay at once.
  Needs the new hbbs on the relays (forwards the WebRTC offer/answer, `socket_addr_v6`, relays
  `IceCandidate`, answers STUN; deployed to both relays 2026-11-05); new clients against an old
  hbbs simply stay on the relay.
- **UDP relay (TURN) when no direct path forms.** hbbs now also runs a TURN server on its UDP
  port 21116 (no new port: one shared port, `docs/stun-turn.md`). With each WebRTC offer the host
  gets a 5-minute TURN credential from hbbs (TURN REST format; the secret is random per hbbs
  process, nothing is stored in clients) and offers a relay candidate. Such a session beats the
  WebSocket relay in the race (a ready relay waits up to 0.8 s more for it) and shows
  **Relay (UDP)**. Measured with 1-5 % loss per hop: frame latency p95 62-128 ms instead of
  95-1219 ms over TCP. No relaying to private, loopback, link-local, CGNAT or the relay's own
  addresses; allocation, peer, bandwidth and unauthenticated-request caps. With a proxy nothing
  changes. Needs the new hbbs (deployed to both relays 2026-11-05) and this version on both ends.
- **Faster loss recovery on WebRTC sessions** (P2P and UDP relay): the data channel's SCTP marks a
  chunk lost as soon as one later chunk is acknowledged (RACK, was three) and its retransmission
  timeout floor is 40 ms (was 100 ms); our copy of the fork's SCTP is `crates/webrtc-sctp`.

### Fixed
- **TetherQS did not notice a release published while it was running.** It checked only at start
  and then every `update.check-hours` (6 h), with no way to check by hand and no result shown.
  **Help → Check for updates** now checks at once and shows the result (up to date, version
  available, or why the check failed per server); Help also shows the result of the automatic
  check. A failed check is retried after 15 minutes instead of 6 hours.
- **TetherQS asked only the first relay for updates.** It now asks each relay in turn; the first
  one with a release wins, so a relay that is down no longer hides the update.
- **"Updating…" showed no progress** while the 35 MB download ran (a minute or more at the relays'
  speed); the button now shows the percentage. The download is also capped while streaming.
- **Chat: the customer never saw the technician's messages and could not answer.** The core
  delivered them, but TetherQS had no chat at all (the messages were dropped in its window), and
  the installed Tether's connection window only counted them in its Chat tab label. TetherQS now
  has a **Chat** tab on the session card: the first message opens it, later ones show an unread
  badge while Permissions is shown, a toast says a message arrived, and the taskbar button flashes
  (no focus change). The customer can reply. The installed Tether's connection window shows
  unread messages on its Chat tab and flashes its taskbar button instead of trying to take the
  focus.
- **Technician: replies opened the chat panel over the remote screen.** They now show as an unread
  badge on the toolbar's Chat button, and the toolbar stays visible while there are unread
  messages.
- **The password screen came back within a running session.** The one-time password changes as
  soon as it has let the technician in, but a reconnect after a network drop (of a session
  accepted by click, or after more than 30 s), a reloaded session or file-transfer window (F5)
  and a file transfer opened from Home during a session logged in afresh and asked again for a
  password the technician no longer had. The host now lets the same technician window back in
  (same session key and companion secret) while the session runs and for 2 minutes after its
  connection ended; Disconnect on the host ends that at once. A reloaded window continues its own
  session, a file-transfer window joins the open session to that computer. Needs the new version
  on both sides (host: TetherQS / Tether).
- **"Wrong password" for a password nobody typed.** "Remember password" kept a TetherQS one-time
  password, which no longer works for the next session. A remembered password the host turns down
  is now forgotten and the screen asks for the current one, saying why.
- **The password screen says why** when it appears after the session had already been running
  (interrupted too long, or ended by the person there), and the file-transfer and reconnecting
  session windows wait 2.5 s for the host to let them in before showing it (no flash of
  "Password required").
- **Sessions over a slow relay path reconnected every few seconds (seen with a Retina Mac,
  also right after switching apps there).** A Retina key frame is ~200–260 KB; at the ~50 KB/s
  the relay path gave that evening it takes 4–5 s to arrive, and the viewer's 3 s "relay silent"
  watchdog counted only whole messages, so it dropped the connection mid-frame and the new
  connection started with another key frame. The watchdog now counts bytes on the WebSocket, so
  only a path that delivers nothing at all is treated as dead. Viewer-side fix (no host build).
- **Mac host: the picture lagged on slow paths.** Retina displays are now streamed at their
  logical size (1728×1117 instead of 3456×2234, ~4× smaller frames); host option
  `tether-full-retina` = `Y` keeps the full size. Under congestion a Mac host can lower its
  bitrate to ~0.3 Mbit/s instead of stopping at ~1 Mbit/s. Needs the new Mac build.
- **Flickering bands across Edge pages and videos on GPU-less hosts (VMs).** On a machine
  without a GPU (Hyper-V VM, display-only adapter) Windows' Desktop Duplication hands out frames
  in which a window that is redrawing is only half drawn: white/grey full-width bands across the
  Edge welcome page or a video, in up to half the frames. TetherQS and Tether now capture such
  hosts with Windows.Graphics.Capture (what the screen really shows); GPU hosts are unchanged.
  Same latency, bitrate and VM CPU on the bench VM (docs/performance.md).
  `TETHER_CAPTURE_DXGI=1` keeps the old capture.

## [0.5.4] — 2026-11-04

### Added
- **Tether Manage 0.5.3: progress while publishing releases.** Publish the latest builds, Sign
  and publish and Publish to missing relays used to show only "Publishing…" for minutes while
  30–40 MB files went to every relay. The sheet now shows which build is being signed or
  uploaded, to which relay (1 of 2) and which file, with a progress bar in MB and percent, and
  lists each finished build × relay with its error as it happens. The result lists per relay
  what it now publishes (or every error).

### Fixed
- **Mac: "cannot see this screen yet" and the Screen Recording prompt kept coming back
  although System Settings showed the app as allowed.** The switch belonged to the earlier
  ad-hoc signed build; macOS does not count it for the newly signed app and asks again. The
  warning's button is now **Fix Screen Recording** / **Fix Accessibility**: it clears this app's
  old entry (`tccutil reset`, no admin), lets macOS add it afresh and opens System Settings;
  switch the app on and choose Quit & Reopen. Needed once; later updates keep the permission.
- **The macOS permission prompt appeared on every connection.** It now appears once per app run;
  the technician is still told on every connection what is missing.

## [0.5.3] — 2026-11-04

### Fixed
- **Mac host: still only the top-left part of the screen.** The viewer's Statistics showed
  `frame 1280×720 (coded 3456×2240)`: WebView2's HEVC decoder reports a visible area of
  1280×720 for a Retina Mac's 3456×2234 picture (0.5.2 only handled "exactly half"). The viewer
  now sizes the picture from the host's display size when the coded frame matches it (plus
  alignment padding), and otherwise draws the whole coded frame when the reported visible area
  is far smaller. Clicks land where they are shown.
- **Fit to window did not enlarge a picture smaller than the window** (it stayed small in the
  middle, also in full screen). Fit now scales up as well as down.
- **Mac host: "Waiting for the first image…" forever, with no reason given.** An updated
  ad-hoc signed Mac app loses its Screen Recording permission (macOS ties it to the code
  signature; the switch can still look on). The Mac then sends no picture, silently.
  - The Mac host now checks Screen Recording and Accessibility when a session starts, lets
    macOS show its prompt, and tells the technician what is missing.
  - The technician's window says so ("The Mac does not share its screen yet") with the steps,
    and after 8 s without a picture explains the likely cause for any host.
  - Tether and TetherQS on a Mac show a banner while either permission is missing, with buttons
    that open the right System Settings page.
- **Mac: the Screen Recording prompt came back after every update although System Settings
  showed it allowed.** CI now signs both Mac apps with one self-signed code-signing certificate
  (repository secrets `MACOS_SIGNING_P12`, `MACOS_SIGNING_PASSWORD`), so macOS keeps the
  permissions across updates. One last re-grant is needed when moving from an ad-hoc build
  (`tccutil reset ScreenCapture app.tether.desktop` / `net.tether.quick`, docs/macos.md).

## [0.5.2] — 2026-11-04

### Fixed
- **macOS host: only the top-left quarter visible, clicks missed.** WebView2 reports half the
  real visible size for a Retina Mac's stream; the viewer sized the canvas right but drew only
  that half, scaled up. It now draws the whole picture, so clicks land where they are shown.
- **File transfer from a session asked the customer again and showed a second connection.** The
  technician app sends a random 128-bit companion secret with each session login (only inside
  the encrypted connection; new `LoginRequest.companion_secret`), and the file-transfer window
  opened from that session presents the same secret and session key. The host lets such a file
  transfer in without asking only while that accepted session runs and its **Transfer files**
  permission is on; otherwise the customer is asked as before. TetherQS shows it on the session
  card ("Transferring files"), not as a second request; switching Files off or Disconnect ends
  it. The file-transfer window also no longer stays on "Password required" once the customer
  accepted by click (that is what made file transfer look broken).
- **Session toolbar hid while a menu was open** (the menu vanished under the pointer). It stays
  up while the pointer is over the bar or one of its menus.
- **TetherQS diagnostics showed one server.** Help lists every server it registers with, each
  with its own reachability check.

### Changed
- **Connecting is explained on both sides.** TetherQS: who is asking, that Accept lets them in
  without a password (and that typing the one-time password works too), a confirmation after
  Accept. The window moves to the bottom-right corner for a request or session and back to the
  centre afterwards, so it is always in the same place. Technician: the password screen says the
  customer may click Accept instead; the wait screen says the customer has to click Accept.
- **Remote actions menu** (session toolbar): Ctrl+Alt+Del, Lock screen and Restart in one menu.
  Ctrl+Alt+Del is disabled with the reason when the remote side has no service (TetherQS); lock
  and restart ask first and warn when the remote side cannot show the lock screen (you would not
  be able to sign back in) or will not start again by itself.
- **Audio is off by default** (`permission.audio` default `N`; turn it on per policy or per
  session).
- **Download page:** one Download button per card, all at the same height; signatures and
  updater archives are no longer on the page.
- **Tether Manage, Releases:** files are listed one line per release (installer, signature, disk
  image, updater archive together), expandable; **Delete release** removes all of a release's
  files after a warning.

## [0.5.1] — 2026-11-04

### Added
- **Tether Manage 0.5.1: Publish the latest builds.** Releases scans a build folder (e.g. `dist`,
  remembered), shows the newest build of each app and platform next to what the relays publish,
  and one click signs and publishes every newer one, then rebuilds the download page.

### Fixed
- **macOS: no window.** Tether and TetherQS started with only a Dock/menu-bar icon: the window is
  created hidden and shown by the page after its first paint, but macOS runs no animation frames
  in a hidden web view. A timer now shows it as well. CI starts both apps on a Mac after every
  build and fails without a window or with an admin prompt open (`scripts/smoke-macos.sh`).
- **TetherQS diagnostics without a network.** The Help page waited for the server check (up to
  30 s, longer while proxy detection hung) before showing anything. Local facts now show at once;
  the server check runs separately with a 5 s limit and **Retry**.
- **TetherQS on macOS: no "Allow admin access".** That button is Windows UAC elevation; on a Mac
  it has no function and could raise an admin dialog.

### Changed
- `docs/macos.md`: the admin password macOS asks for on first start of an unsigned app
  (Privacy & Security → Open Anyway) and how to avoid it.

## [0.5.0] — 2026-11-04

Branded TetherQS downloads, a much clearer Tether Manage, and HTML documentation.

### Added
- **Custom TetherQS apps.** Tether Manage creates a branded TetherQS (name, logo, accent colour,
  welcome text, customer settings) signed with the admin key, and a private download link
  `https://<relay>/q/<token>` (256-bit random, expires after at most 366 days, revocable, new link
  on demand, download counter). TetherQS verifies the signature itself; a damaged or foreign
  profile runs as plain TetherQS. Self-updates keep the branding. Windows only. See
  `docs/api.md` ("Custom apps") and `docs/quick-support.md`.
- **Live policy view** in Tether Manage: what each relay serves now (serial, time, signature check),
  effective values per profile with their source, and the draft ↔ live difference.
- **Devices filters:** active today (since local midnight), OS family, version, profile, group;
  devices from all relays merged; "stale" badge when a device runs an older policy serial.
- **Releases overview:** per channel × app × platform which version is published on each relay and
  which is the latest; "Publish to missing relays" copies a release to relays that lack it.
- HTML documentation: `docs/site/index.html` (user guide) and `docs/site/architecture.html`
  (architecture with diagrams).

### Changed
- **Publishing in Tether Manage** is one flow: a status bar on every screen ("Draft has N changes ·
  Live: serial S on X/Y relays"), one **Publish…** button, a review sheet listing the changes and
  checking every relay, then a per-relay result that is only ✓ once the relay serves the new
  serial, and a live count of devices that picked it up. Warns when the policy names a relay that
  is not in the relay list. The relay list is a setting on "Status and relays".
- Policy editor: selected state filled in the accent colour, changed features marked, "Changed
  only" / "Not published" filters. Selections, tabs, toggles and focus rings are clearly visible
  throughout Tether Manage, light and dark.
- Download page: one card per app with one download button; signatures and updater archives under
  "More files".
- TetherQS masks the one-time password by default (eye to show, copy still works).

### Fixed
- CI: patches apply on Windows runners (LF), macOS links (VRAM encoding Windows-only, clang runtime).

## [0.4.0] — 2026-11-04

Faster, steadier sessions, a working toolbar and file transfer, and relays that keep sessions
alive when one of them fails. Adds a macOS build and an OS-aware download page.

### Fixed
- **Picture froze while dragging a window on hosts without a GPU.**
  - The viewer asked for a key frame whenever its queue briefly passed 3, and every request
    restarted the host's video service. The result was refresh storms, and the picture stayed
    frozen for good if one request got lost.
  - Now a key frame is requested only when the decoder is really behind, and the request is
    repeated until one arrives.
  - Hosts with 4 GB of RAM or less keep AV1 instead of falling back to VP8, which managed ~3
    fps on screen content.
  - Software encoders use up to 4 cores instead of half of the idle ones.
  - Same window drag, same optical meter, AnyDesk 9.8.3 for comparison: AnyDesk p95 95 ms,
    Tether p95 98 ms; worst gap 509 vs 507 ms (on par, see `docs/performance.md`).
  - Measured during a window drag in the VM, egress only through the TLS-inspecting proxy:
    20–23 fps, a new picture at least every 99 ms, latency p95 59–66 ms. Before: 3–4 fps and freezes of 1.6 s or longer. See
    `docs/performance.md`.
- **Session toolbar:**
  - Every action now either works or shows why not.
  - The chat panel crashed the window ("white screen").
  - Failing calls were silent.
  - An error screen now replaces an empty window.
- **File transfer:**
  - It no longer asks for the password again: it reuses the live session's login.
  - Messages appeared twice because events reached every window instead of their own.
  - A replaced session is now closed instead of leaked.
- **Installer:**
  - It no longer asks to close Tether. It closes every Tether process from the install folder
    itself and reopens Tether afterwards.
  - Upgrades install in place: the old version's uninstaller, whose hooks could not close
    Tether, is no longer run.
- **Only one Tether.**
  - A second start brings the running window to the front.
  - `--connect` and `tether://` links from a second start open the session in the running
    app. The password goes over local IPC only.
  - The RustDesk tray icon no longer appears.
- **Recording consent:** a pending recording request now survives until the host answers.

### Added
- **Fast reconnect:**
  - Retries start at once.
  - A silent relay is detected within 3 s.
  - Waiting for the host on the relay is cut from 18 s to 5 s.
  - Host registration reconnects in parallel with backoff.
  - The decoder and canvas are kept, so the picture continues from the next key frame.
  - Relay restart: ~0.9 s (before: 2.3–17.8 s).
- **Several relays** (`docs/relay-ha.md`):
  - Clients take a list of servers (`TETHER_SERVER` comma-separated, policy `servers.list`).
  - Hosts register with every relay.
  - Viewers race their requests across relays.
  - Each relay hands out the least-loaded healthy relay (`/readyz`).
  - Measured with two production relays, the viewer behind the proxy: the session's relay
    crashing costs 0.6–0.8 s; a whole relay node going down costs 0.6–1.6 s; the session
    continues through the other relay.
- **Second production relay** `tether-desk2.duckdns.org` (Oracle Always Free, same server key).
- **Graceful relay drain:** on stop, hbbr refuses new sessions but keeps running ones for up to
  `DRAIN_TIMEOUT` (300 s). hbbs and hbbr expose `/healthz` and `/readyz`.
- **Kubernetes:** Helm chart `deploy/helm/tether-relay` (per-pod relay addressing, disruption
  budgets, drain on stop). Tested on kind: rolling updates of hbbr and hbbs with 0 of 30
  sessions dropped; a force-deleted relay pod caused a 39 ms gap. See `docs/kubernetes.md`.
- **Tether Manage with several relays:**
  - Policy, releases, the download page and diagnostics tickets are published to every relay.
  - Each relay's update manifest points at that relay.
  - The next policy serial is the highest on any relay plus 1.
- **macOS:** `scripts/build-macos.sh` builds an unsigned universal `.dmg` and the updater
  archive for the technician app, plus TetherQS as a portable `.app`. Tether Manage publishes
  macOS releases. See `docs/macos.md`.
- **Download page:**
  - detects the visitor's OS and highlights the matching installers;
  - has a Windows/macOS switch that also works without JavaScript;
  - shows "Not available yet" for an OS without a release.
- Policy feature `video.codec` now takes effect (it was written where the viewer didn't read it).

### Known limits
- The macOS build is written but not compiled or run here (no Mac available). Ad-hoc signed
  builds may need Screen Recording and Accessibility to be granted again after each update.
- When a whole Kubernetes node freezes silently while a proxy pod runs on it, sessions can
  stall until Kubernetes marks the node NotReady (~40 s). Mitigation in `docs/kubernetes.md`.
- Installer: when Tether was closed for an interactive upgrade, it comes back via "Run Tether"
  on the finish page; automatic reopening is guaranteed only for the in-app updater (`/R`).

## [0.3.0] — 2026-11-03

Central management, policies, updates, a customer module, recording with consent, CLI,
diagnostics and automatic reconnect.

### Added
- **Tether Manage** (`apps/manage`): a Tauri management app. It holds the admin key and the
  update signing key on the admin's PC (encrypted with a passphrase, with backup export and
  import), and handles policy editing, devices, releases, the download page and diagnostics
  tickets. See `docs/management.md`.
- **Relay API** (`server/api`, `tether-api`): a small service behind Caddy. It serves signed
  policy, heartbeats, diagnostics uploads, releases and the download page from flat files,
  using about 1 MB of RAM. Admin requests are signed (Ed25519, ±300 s clock skew, replay
  protection). See `docs/api.md`.
- **Signed policies** (`crates/tether-trust`):
  - Every setting is a feature that can be on, off, locked or hidden.
  - There are technician and customer profiles, plus device groups with overrides.
  - A machine layer can be set via GPO or MDM.
  - Clients verify the admin signature and reject older serials. Policy can never weaken the
    security floor (TLS, end-to-end encryption, 443-only). See `docs/policy.md`.
- **Locked settings** are shown with a "Managed by your organisation" badge. The backend
  refuses changes to them (`locked:` errors).
- **Automatic and enforced updates:**
  - The Tauri updater runs per channel, with optional, mandatory and forced modes.
  - Clients below the minimum version cannot start or accept sessions.
  - TetherQS updates itself (portable, signature-checked). See `docs/updates.md`.
- **TetherQS** (`apps/quick`): a portable customer module. It needs no install and no admin
  rights, accepts incoming connections only, and takes its branding from policy. "Allow admin
  access" elevates during a session. See `docs/quick-support.md`.
- **Session recording with consent:** the other party is always asked first, and saying no
  means nothing is recorded. Recordings are stored locally, with optional upload to a UNC share
  or HTTPS PUT and a retention setting. See `docs/recording.md`.
- **Automatic reconnect** after a connection loss: backoff, then the relay, and a "Reconnecting…"
  overlay over the last frame. The password is not asked again.
- **Command line:**
  - `tether --connect <id> [--password-stdin | --password-env VAR] [--file-transfer] [--view-only] [--fullscreen]`
  - `--get-id`, `--version`, `--diagnostics`, `--check-update`, `--policy-refresh`
  - Exit codes and `tether://connect/<id>` links. See `docs/cli.md`.
- **Diagnostics page:**
  - shows proxy, DNS and route attempts with timings;
  - "Test connection" and verbose logging;
  - export as a redacted zip, and "Send to support" with a ticket code.
  See `docs/troubleshooting.md`.
- `server/install.sh` now sets up a complete relay: hbbs, hbbr, Caddy, tether-api, the port-80
  fallback and DuckDNS.

### Changed
- The technician app trusts compile-time admin and updater keys. Release builds fail without
  `TETHER_ADMIN_PUB_KEY` and `TETHER_UPDATER_PUB_KEY`.
- The installer stops and restarts the background service around in-place updates.

### Fixed
- A password-only session could start recording before the host user was asked: the host's
  initial "recording off" is sent before login and was missed. The viewer now never assumes
  recording is allowed.

### Known limits
- Downloading an update tries only TLS on port 443 (through the proxy or direct). It has none of
  the port-80 or proxy-to-direct fallbacks the relay and API connections use.
- A host that only runs as a background service, with nobody signed in, learns about a required
  update from the cache the app window writes. It may not block incoming sessions until the app
  has been opened once.
- macOS: the builds compile in CI, but the updater, the MDM policy path and TetherQS are only
  tested on Windows.

### Verified
End to end between a PC and a Hyper-V VM in corporate mode (outbound blocked except a
TLS-inspecting proxy):
- TetherQS ran as a standard user.
- Policy and group overrides were applied.
- A CLI connection was made.
- Recording consent worked: Deny produced no file; Allow produced a playable file.
- After a relay restart the session reconnected in 2.7 s.
- TetherQS updated itself from 0.3.0 to 0.3.1 in 47 s.
- The technician app updated itself through the proxy.
- The diagnostics ticket round trip completed in about 7 s.
- Only port 443 tunnels were used.

## [0.2.1] — 2026-11-03

### Fixed
- **The app stayed offline after an upgrade.** Installing over an older version runs the old
  uninstaller, whose `--uninstall-service` step writes `stop-service = Y` to the user config even
  when no background service exists. Tether then never connected to the relay. Tether now always
  forces `stop-service` off (it has no "stop service" control), and the uninstaller only removes
  the background service when one is installed.

## [0.2.0] — 2026-11-03

Works in corporate networks and connects as reliably as AnyDesk.

### Added
- **443-only mode:** all traffic is WebSocket over TLS on TCP 443 to the relay. No UDP, no
  direct P2P, no listening ports, no LAN discovery. See `docs/corporate-networks.md`.
- **Automatic proxy detection:** `HTTPS_PROXY` / `ALL_PROXY`; on Windows the WinINet settings,
  PAC files and WPAD auto-detect; on macOS `scutil --proxy`. Rechecked every 60 s.
- **TLS-inspecting proxies** (Zscaler-style) work through the OS trust store. Sessions stay
  end-to-end encrypted inside the tunnel.
- **Connection racing:** to its own relay, Tether tries 443 and 80, each through the proxy and
  direct, 300 ms apart. The first route that works wins and is tried first next time. See
  `docs/connection-resilience.md`.
- Relay: Caddy front end on 443 (Let's Encrypt), with TLS on port 80 forwarded to it.
- Relay: hosts can register and receive connection requests over WebSocket. This is a patched
  `hbbs`, `patches/rustdesk-server.patch`.

### Changed
- The "Discoverable on local network" setting was removed (LAN discovery is off).
- Connections are always relayed; there is no direct P2P path.

### Removed
- Polling of `/api/heartbeat` (the relay has no API server).

### Upgrade notes
- 0.1.x installers use the old ports (21115–21117, UDP 21116) and will not get through
  443-only networks. Replace them with this version.

## [0.1.0] — 2026-11-02

First release: a self-hosted AnyDesk replacement on the RustDesk core.
- Tauri desktop app for Windows (macOS via CI) with an Apple-style design (`DESIGN.md`).
- FluxRT video pipeline: hardware encoding, WebCodecs decoding, 60 fps.
- Pinned server key, mandatory end-to-end encryption, no insecure fallbacks (`SECURITY.md`).
- Relay on Oracle Cloud Always Free at `tether-desk.duckdns.org`.
- Benchmarks against AnyDesk (`docs/benchmarks.md`).
