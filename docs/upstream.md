# Upstream RustDesk: pin, updates and the pull request review

Tether links the RustDesk core as a library. `scripts/bootstrap.sh` fetches it at a pinned tag
(checked against a pinned commit) into `vendor/rustdesk`, applies `patches/rustdesk.patch` and
`patches/hbb_common.patch`, and copies Tether's own files from `patches/rustdesk/`. This page records what the pin is, how to move it, and which upstream
pull requests were looked at and why they were taken or left out.

## Current pin

| | Tag | Commit | Since |
| --- | --- | --- | --- |
| rustdesk | 1.5.5 | `c8fcee54fa301850cbe22190e0c2dc38ba4f67bf` | 2026-12-27 (before: 1.5.3, `95cca3f6`) |
| hbb_common (submodule) | – | `4aa4ed26519b15ede45ca3fa5b955c687b4cd3ae` | 2026-12-27 (before: `fae47e02`) |
| rustdesk-server | 1.1.16 | `73523b31cfd25d77dee862e6fc9f5e1fb5e485ef` | unchanged |

On top of 1.5.5 the patch carries two upstream changes that are not in the tag, both about TetherQS's admin
helper on Windows (the *portable service*):

| Upstream PR | Commit | First release with it | What it is |
| --- | --- | --- | --- |
| 17516 | `aeb98a2b` | after 1.5.5 | a named mapping instead of a shared-memory file in ProgramData |
| 17534 | `471555e8` | after 1.5.5 | an integrity label on that mapping |

They were ported by hand. Drop each of them from the patch when a later pin contains it. These differences to
upstream's helper stay: Tether's `--ipc-scope` argument; the helper is started from the original program
and no folder's access list is changed for the login with another account (`StartPara::Logon`); the check of
the program that started the helper also accepts the same file under another path (`src/ipc/portable.rs`).

1.5.5 contains what the patch carried before: 16954 (`default-net`), 16240 (sizes in the clipboard's file list),
17455 (the helper checks who serves the pipe) and 16974 (`sodium_init`; Tether's stricter form stays:
`global_init` fails when libsodium does).

`scripts/check-upstream.sh` lists newer releases and the last month's commits; the workflow `scheduled`
runs it on the first of every month and fails while a newer release exists ([ci.md](ci.md)).

## Working on the core

| In Git | Holds | In `vendor/` |
| --- | --- | --- |
| `patches/<name>.patch` | changes to files upstream has | applied |
| `patches/<name>/` | files Tether adds, as normal source | copied to the same path |

`<name>` is `rustdesk`, `hbb_common`, `rustdesk-server` or `rustdesk-server-hbb_common`.

- **Edit in `vendor/`**, then run `scripts/make-patches.sh`. It finds new files under `src`, `libs` and
  `protos` by itself; a stray one shows up in `git status`. Both scripts stop instead of overwriting an
  edit the other side lacks.
- **New core code goes into a file of its own;** the upstream file gets only the call. New files merge as
  normal source. Existing code is not moved.
- Never merge the `.patch` files by hand when two branches changed the core: merge in `vendor/`.
- `scripts/test-core-files.sh` tests both scripts with small made-up repositories.

## Moving the pin

Do it in a separate worktree with its own `vendor/`, so a running build or uncommitted vendor work
in the main checkout is not disturbed.

1. **Nothing unsaved.** A fresh worktree has no `vendor/`: run `scripts/bootstrap.sh` there first, still with the
   old pin. `scripts/make-patches.sh` in the old `vendor/` leaves `git status` clean. A `vendor/` of
   an older commit is compared with the patches of that commit, then moved away; `scripts/bootstrap.sh` makes a
   new one.
2. **Our state as a commit**, in `vendor/rustdesk/libs/hbb_common` (`git add -A src protos Cargo.toml build.rs`)
   and in `vendor/rustdesk` (`git add -A src libs Cargo.toml Cargo.lock build.rs`), then `git commit`, local only.
   `git add` adds nothing at all when one of the paths does not exist, and it skips what upstream's `.gitignore`
   hides: compare `git status --ignored`. Leave `core.autocrlf` alone: with another value than `bootstrap.sh` had,
   whole files of hbb_common conflict (it has no `.gitattributes`).
3. **The new tag**: `git fetch --depth 1 origin tag <tag>` and the submodule's commit
   (`git ls-tree <tag> libs/hbb_common`), check both out.
4. **`git cherry-pick -n <our commit>`** in both. Git merges three-way. See "Resolve" below. The
   conflict in the submodule `libs/hbb_common` itself needs nothing: `git reset -q` in step 8 clears it.
5. **Compare Tether's changed lines before and after**, file by file: `git diff <old tag> <our commit> -- <file>`
   against `git diff <new tag> -- <file>`, only the lines with + and -. Each line that is missing must be
   upstream's own now. hbb_common has no tags: use the two submodule commits.
   This does not show where upstream changed the code *around* Tether's lines. So for each file Tether changes, also
   read upstream's own change around Tether's places (`git diff <old tag> <new tag> -- <file>`), and search all of
   Tether's files, also those only Tether has (`patches/<name>/`), for what upstream's new fields, constants and
   functions concern. See "No conflict, but wrong" below.
6. **`Cargo.lock` of the core**: take upstream's, `cargo metadata` adds ours.
7. **Both apps' `Cargo.lock`**: `cargo update -p <name>` for each Git dependency that upstream's lock moved, with
   `--precise <commit>` when the branch is further on than upstream's lock (1.5.5: `nokhwa`), and
   `cargo update -p <name> --precise <version>` for each registry package that it moved (1.5.5: `rustls`,
   `webpki-roots@1.0.11`). Where the lock has a package twice, name the version (`tao@0.25.0`). cargo may change
   other packages' picks inside a version range at the same time (1.5.5: `windows-sys`, `windows-core`, `libloading`):
   put those `dependencies` lines back by hand; `cargo metadata --locked` then says whether the file still fits.
   `[patch.crates-io]` of `vendor/rustdesk/Cargo.toml` and of the apps must agree (patches only apply at the
   workspace root).
8. **The pin**: `cargo check --locked --tests` in both apps, then tag and commit in `scripts/bootstrap.sh`,
   `git reset -q` in both trees, `scripts/make-patches.sh`. The version also stands in "Current pin" above and twice in
   `docs/site/architecture.html`. After every later fix in `vendor/`, run `scripts/make-patches.sh` again.
9. **vcpkg**: compare `vcpkg.json` (`baseline`) and `res/vcpkg` of both tags with the commit in
   `scripts/build-macos.sh` and `.github/workflows/desktop.yml`.
10. **Options**: each option that is new in `libs/base/src/config/keys.rs`: is it on by itself, and does
    it belong in `FLOOR` (`crates/tether-trust/src/policy.rs`)?
11. **Tests**: `cargo test` in both apps, the core's own tests, `node scripts/dep-audit.mjs`, the local end-to-end
    tests (`disconnect-e2e`, `connect-once-e2e`, `cm-window-e2e`, `keyboard-e2e`, `access-e2e`, `key-change-e2e`,
    `keyrot-e2e`), a session with the last release in both directions, a Mac build, and the service checks of
    [unattended.md](unattended.md) in the VM.
    Upstream's test `many_channels_echo_concurrently` hangs now and then (1 of 40 runs, 2026-12-29); leave it out with
    `-- --skip many_channels_echo_concurrently`. It tests TCP tunnels, which Tether always refuses.
12. After the merge every checkout has to recreate `vendor/rustdesk`: `bootstrap.sh` refuses a tree at the old
    commit. Move the old directory away first; changes that are not in `patches/` are lost with it.

A trap in the VM checks: while the app's main window runs with a WebView2 debugging port
(`vm-svc-setup.ps1` starts it that way), the connection window of an incoming session cannot
create its WebView2 (`0x8007139F`: same profile folder, other browser arguments) and the session
ends with "The remote side ended the session". Stop that window (`vm-svc-cli.ps1 -StopUi`)
before connecting. And `vm-svc-setup.ps1` recreates the "Test CDP tech" firewall rule for the old
subnet: run `vm-perf-exec.ps1 -Script fwsubnet.ps1` after it.

What was run for a pin is listed in its CHANGELOG entry ("Upstream RustDesk 1.5.5").

### Resolve

**Upstream has our file now** (`bootstrap.sh`: "is part of upstream now", or both sides added the same
path): take upstream's file and put back only the differences this page lists for it. From then on it is a
change in the patch, no longer a file of ours. 1.5.5 brought `src/ipc/portable.rs`; the first release after
it will bring `src/server/portable_service/mapping.rs`.

**Both changed the same place**: upstream's form, with Tether's check in it. When both do the same check, one of
them goes. From 1.5.3 to 1.5.5 this was:

| File | What stays |
| --- | --- |
| `src/ipc.rs` | upstream's check of the caller (Unix) first, then the gate `handle(…, privileged)`; upstream's `remove_preserved_keys` and our `gate::redact_options` in the answer; our `store_options`, which ends in upstream's `cache_ipc_options` instead of `Config::set_options` (or the window's own configuration loses the record that restores the display), and only for what the host answered |
| `src/server/connection.rs` | upstream's split into `start` and `_start` (the transport drains after the session's cleanup), with our `access_binding`; `own_meta` keeps `is_kcp`, which upstream put into the `ConnectionMeta` that Tether empties (a server must not grant permissions): without it the last message of a session over KCP can get lost; our `subscribable()`, which includes "authorized" |
| `src/server/portable_service.rs` | ours everywhere: the named mapping |
| `src/common.rs`, `libs/base/src/config/keys.rs` | the stricter `init_sodium`; both sides' options |

**No conflict, but wrong**: only reading upstream's own change (step 5) shows these. (A missing import, `bail` in
hbb_common's `websocket.rs`, shows at the `cargo check` of step 8.)

- Upstream waits for the last message of a connection to arrive. Tether's own last messages have to take part: they
  go out with `send_before_close` or `send_close_reason_no_retry` instead of `send` (`NO_WINDOWS_SESSION_SWITCH`), and
  a session that the access list ends sets `manual_disconnect`, without which TCP and WebSocket do not wait.
- Upstream keeps some options against every caller (`IPC_PRESERVED_KEYS`: the record that restores
  the display after privacy mode) and leaves them out of the answer. Tether's gate saw that as a change by the
  user and refused harmless settings. `gate::merge_options` puts the computer's own value back first.

## Review of upstream pull requests (2026-11-11)

All 89 open pull requests and the 42 merged since the 1.5.1 pin were looked at. About 45 touch
only code Tether does not build (Flutter, Sciter, mobile, Linux, HarmonyOS, CI, translations) and
were set aside from their file lists. The rest were read against our tree.

### Taken

| PR | What a Tether user gets |
| --- | --- |
| 16954 | macOS: no crash at connect on Macs where `default-net` 0.14 misread the interface list (reported with about 150 `utun` interfaces). The call runs on every viewer connect with `network.direct = auto`, and release builds abort on a panic. |
| 16858 | A host only dials a relay address it offered itself (remembered for 10 minutes) or its configured one, and relay uuids are checked. Before, anyone who could reach hbbs could make a host connect out to an address of their choice. |
| 16889, 16871, 16908 | Windows "Install as service" and `--uninstall-service` no longer fail where F-Secure DeepGuard blocks the named-pipe handoff or where `C:\Windows\Temp` is a junction; the staging directory is guarded. |
| 16865 | Windows: uninstalling removes the service also when the configuration sync fails first (before: an orphan service could stay). |
| 16755, 16885, 16913 | Windows: the main and service pipes no longer let any local user create further pipe instances, and a client checks who serves the pipe (SYSTEM, or the same user, session and executable). Matters on shared PCs and terminal servers. |
| 16695 | Windows clipboard: the owner marker is written first, so a failed format write is not echoed back by the peer (Excel lost its copy state). |
| 16240 | Pasting many files through the clipboard to a Windows receiver: sizes travel in the file list instead of one blocking request per file. |
| 16974 | libsodium is initialised before first use. |

Taken later in our own form (0.7.0, file transfers): `f2ee984c` (a folder download steps over files
the host cannot read and names them; same protocol fields `FileTransferError.skipped = 4` and
`FileTransferSendRequest.skip_unreadable = 6`), `bb87ffe7` and `f271b32d`. Both sides keep working
with versions that do not know the fields.

Taken in 0.7.1 (shared clipboard, Windows): `c7436845` (a copy made through OLE, such as PowerShell
`Set-Clipboard`, is read once, after the program is done with it) and from `8a77b376` the checks on what a
received copy may contain and unpack to. Not taken from it: the change in `wf_cliprdr.c`; also not the
`arboard` updates that go with them.

Side effects of the pin worth knowing:

- **Windows pipes and versions.** A client from 1.5.3 on refuses a main or service pipe with the old
  access list, so a new app does not talk to a service of an older version that is still
  running. The installer stops the service before it replaces files, so this only shows when
  an old and a new `tether.exe` are run side by side by hand.
- **Request approval** (16784, 16851) is in the core but not offered in Tether's UI; sessions
  log in with the password as before.
- 16778 (trusted devices for direct-IP connections) was already in 1.5.1.

### Maybe later

| PR | What it is | Why not now |
| --- | --- | --- |
| 16917 (and its larger draft 16975) | Host option: type text as real key presses, so it reaches VM consoles and elevated console windows | Consoles are done in our own form since 0.7.1 (`src/server/console_text.rs`: no option, only for a console in the foreground, layout read from the console's input window); VM consoles stay open |
| 16255 | Hardware encoder told the real frame rate instead of 30 | Our bitrate adaptation and benchmarks are tuned against today's behaviour: measure first |
| 16612 | macOS host: key-up for Unicode text, against repeated characters in a Parallels guest | Maintainer asked for changes (the key-up must not carry the string) |
| 16566 | macOS host: click count 1 on single clicks (Telegram menus) | Maintainer sees a regression risk; the fix would be two conditions by hand |
| 14930 | Recording to a slow share freezes the picture | The upstream patch is for the native viewer; our `record_passthrough` writes synchronously too and would need its own writer thread |
| 16961 | mfx-dispatch patch vendored | Only helps cold vcpkg builds when GitHub rate-limits |

### Left out

- **Code Tether does not run:** UDP registration sealing (16902), direct-IP encryption (16503),
  port forward over KCP (16880), upstream's key grab loop (16481, 16388, 16173), the native
  viewer's decoders (16914, 16252), upstream's updater and macOS service (16335, 16921, 14705,
  16879), heartbeat strategies (16696), the IP whitelist (16692).
- **Solved differently in Tether:** modifier swap (14681), proxy fallback (16141), security
  hardening (14674), online status (16017), reconnect timing (16946, 16564, 16445).
- **Not ready upstream:** 13944 (never reproduced), 16952 (draft, can discard a new image),
  16499 (needs an unmerged hwcodec change).
