# Command line and `tether://` links

The technician app (`tether.exe`, installed to `C:\Program Files\Tether`) accepts the commands
below. Source of truth: `apps/desktop/src-tauri/src/cli.rs` (`tether --help` prints the same
list). Arguments Tether does not know are passed to the RustDesk core unchanged (`--server`,
`--cm`, `--service`, …); they are internal and not covered here, except the two service commands
below.

An instance build (`TETHER_INSTANCE=north`,
[several-organisations.md](several-organisations.md#two-organisations-on-one-pc)) is
`tether-north.exe` in `C:\Program Files\Tether-north` and takes the same commands; its links use
the scheme `tether-north://` ([below](#tether-links)). Its `--help` text names them:
`Usage: tether-north [command]` and `tether-north://connect/<id>`.

## Commands

| Command | What it does | Output |
| --- | --- | --- |
| *(none)* | Start Tether (main window and tray) | – |
| `--connect <id> [password]` | Open a session window to `<id>` | – |
| `tether://connect/<id>` | Same as `--connect <id>`, without a password | – |
| `--get-id` | Print this device's Tether ID | the ID |
| `--set-id <id>` | Give this device another ID (6 to 16 digits, or letters, digits, `-` and `_` starting with a letter), with unattended access installed and as administrator. If the server knows the ID as another device (this PC was reinstalled or replaced), Tether shows a code and an administrator allows it in Tether Manage ([management.md](management.md#device-keys)); switch the old PC off first | `Done! …` |
| `--version` | Print the version | e.g. `0.6.3` |
| `--check-update` | Check the update channel now | `update 0.6.3 available (installed 0.6.2)` or `0.6.3 is up to date` |
| `--policy-refresh` | Fetch the organisation policy and the server key list ([key-rotation.md](key-rotation.md)) now and apply them | `policy serial 12 (defaults, profile, group:pilot)` |
| `--diag-upload <code>` | Send the diagnostics to support with a ticket code, as Settings › Diagnostics › Send to support ([troubleshooting.md](troubleshooting.md#send-to-support)); `TetherQS --diag-upload <code>` sends TetherQS's | `sent` |
| `--diagnostics <out.zip>` | Write a diagnostics archive ([troubleshooting.md](troubleshooting.md#export-diagnostics)); `TetherQS --diagnostics <out.zip>` writes TetherQS's | `wrote <out.zip>` |
| `--install-service` | Install unattended access, as Settings › Unattended access › *Install as service* (administrator prompt; Windows and, from 0.6.3, macOS with Tether in `/Applications`) ([unattended.md](unattended.md)) | exit code 1 when cancelled or failed |
| `--uninstall-service` | Remove it again (administrator prompt) | – |
| `--set-password` | Set this computer's permanent password from the first line of standard input ([below](#setting-the-permanent-password)) (0.7.0) | `password set` |
| `--help`, `-h`, `/?` | Show the help | the help text |

`--get-id`, `--version`, `--check-update`, `--policy-refresh`, `--set-password` and `--help` take no further
arguments. Output goes to the console the command was started from (stdout; errors to stderr).

### Options for `--connect`

| Option | Effect |
| --- | --- |
| `--password-stdin` | Read the password from the first line of standard input |
| `--password-env <VAR>` | Read the password from environment variable `VAR` |
| `<password>` (positional) or `--password <pw>` | Password on the command line (see the security note) |
| `--file-transfer` | Open file transfer instead of the remote screen |
| `--view-only` | Do not send mouse or keyboard input |
| `--relay` | Accepted for compatibility and ignored: Tether picks the route itself (relay, and direct paths per policy `network.direct`, [policy.md](policy.md#direct-connections-networkdirect)). |
| `--fullscreen` | Open the session window in full screen |

Rules:

- `<id>` is the device ID: letters, digits and `_ - . @ :`, at most 64 characters. Spaces are
  removed, so `--connect "123 456 789"` works.
- Give the password only once (one of positional, `--password`, `--password-stdin`,
  `--password-env`). At most 128 characters.
- Without a password, the session window asks for it (or the remote side accepts by click).
- `--file-transfer <id> [password]` (connection type as the command, RustDesk style) is also
  accepted.
- `tether --help` also lists `--view-camera <id>` and `--terminal <id>`. They are parsed, but
  Tether has neither: the session window opens the remote screen for them (`session_start` accepts
  only the types `default` and `file-transfer`), and every Tether host refuses a camera view and a
  remote terminal (`enable-camera` and `enable-terminal` are forced to `N`).

`--connect` checks the policy (`connect.outgoing`) and the update state first, then opens the
session window in a new process. The command does not wait for the session: once the window is
open, the result of the connection is shown there, not in the exit code. When a session window to
the same `<id>` and connection type is already open in the running Tether, that window comes to
the front instead of a second one (a password given with the second request is not used).

`--connect` to this device's own ID is refused (exit code 2) with "That is this device's own ID:
it cannot connect to itself." on stderr and, since a link or shortcut has no console, also in the
main window as a short message: the running Tether brings its main window up and shows it, or, when
none runs, Tether starts and shows it there (Windows and macOS; on Linux the main window comes up
without the message when Tether already runs). The same happens when a `tether://` link or a Windows
shortcut (`.lnk`) is refused for another reason: by policy, for a required update, because its
password could not be read, or because it is not valid. A script gets those only on stderr, with the exit codes below.

### Setting the permanent password

`--set-password` is for scripts that set up unattended access ([unattended.md](unattended.md#set-up-by-a-script)).
It reads the first line of standard input and nothing else, never an argument (a process list and an
audit log would show it), and hands it to the Tether that hosts on this computer: the service, or a
running Tether without it. Right after an install it waits up to about 20 s for the service.

- Administrator only: an elevated prompt or SYSTEM on Windows, root (`sudo`) on macOS. Else exit code 8.
- The rule of Settings: 12 to 128 characters, at least three of lowercase, uppercase, digits,
  symbols. Else exit code 7.
- It asks a relay for the organisation's policy first. When no relay answers, the cached policy
  counts; without one (a fresh install that is still offline) nothing is changed: exit code 3, try
  again later.
- Where the policy `security.permanent-password` is off: exit code 5. The host itself refuses too.
- Exit code 0 means that the host has saved the password.
- Where the Windows service is installed, a window without administrator rights cannot change the
  password without a UAC prompt (from 0.7.2, [unattended.md](unattended.md#who-may-change-the-settings-windows));
  this command needs an elevated prompt as before and does not ask.
- It replaces an existing password. It does not change which passwords are accepted: with *Accepted
  passwords* (policy `security.verification-method`, default `both`) on `use-temporary-password` the
  computer keeps the password but does not accept it. The same with the policy `security.approve-mode` on
  `click`: no password is accepted, somebody must click Accept. When this computer uses one of these (a locked policy value, else its own
  Settings, else the policy's value), the command prints a warning on standard error and still exits 0.

The core's own `--password <pw>` as a command is refused with exit code 2 from 0.7.0: it took any
password from the command line and always exited 0. (`--connect <id> --password <pw>` is unchanged.)

## Exit codes

| Code | Meaning | Typical cause |
| --- | --- | --- |
| 0 | OK | |
| 1 | Error | Anything else, e.g. the policy server answered with an unexpected status, the zip could not be written |
| 2 | Bad arguments | Unknown option, missing ID, invalid ID, password given twice, `--password-env` variable not set, password too long |
| 3 | Offline | The relay could not be reached on any route (443/80, proxy/direct) |
| 4 | Policy signature rejected | The served policy is not signed by a trusted admin key (client built with other keys) |
| 5 | Not allowed by policy | e.g. `connect.outgoing` is off: `locked:connect.outgoing: …` |
| 6 | Update required | This version may not be used for sessions until it is updated (`--check-update`, `--connect`) |
| 7 | Password too weak | `--set-password` |
| 8 | Administrator rights needed | `--set-password` |
| 9 | Tether does not run on this computer | `--set-password`: neither the service nor the app answered |

`--check-update` prints the result line and still exits 6 when the installed version is blocked.

## `tether://` links

The installer registers the `tether` URL scheme. The only form is:

```
tether://connect/<id>
tether://connect/<id>/
```

Nothing else is accepted: no query string, no password, no other actions, no extra command-line
arguments. A link never carries a password, so a link in a ticket or e-mail cannot give anyone
access by itself; the technician still enters the password or the remote user accepts.

An instance build registers its own scheme instead: `tether-north://connect/<id>` for
`TETHER_INSTANCE=north` (`apps/desktop/src-tauri/src/cli.rs`, `uri_prefix`). It refuses
`tether://` links, and the default build refuses `tether-north://` ones, so a `tether://` link
opens only the default build. On a PC with both, a link reaches the build whose scheme it uses.

On Windows, opening a link starts `tether.exe tether://connect/<id>` and opens a session window.
On macOS the running app receives the link. A link that is not valid, fails the policy check, needs
an update first or names this device's own ID is refused, logged (`refused: …`) and explained in the
main window.

## Calling Tether from other applications

### PowerShell

```powershell
$tether = "C:\Program Files\Tether\tether.exe"

# Read a value. Start-Process -Wait is needed: tether.exe is a GUI program, so PowerShell would
# not wait for it or set $LASTEXITCODE when it is called with &.
$p = Start-Process $tether -ArgumentList '--check-update' -NoNewWindow -Wait -PassThru
if ($p.ExitCode -eq 6) { Write-Warning "Tether must be updated before sessions work" }

# Connect with a password from a secret store, without putting it on the command line.
$env:TETHER_PW = (Get-Secret -Name 'host-123456789' -AsPlainText)
Start-Process $tether -ArgumentList '--connect','123456789','--password-env','TETHER_PW'
Remove-Item Env:TETHER_PW

# Or through stdin.
Get-Secret -Name 'host-123456789' -AsPlainText | & $tether --connect 123456789 --password-stdin

# Set this computer's permanent password (elevated). Piping the output makes PowerShell wait.
# Windows PowerShell sends text to programs as ASCII: use ASCII characters only.
Get-Secret -Name 'this-computer' -AsPlainText | & $tether --set-password | Out-Host
if ($LASTEXITCODE -ne 0) { throw "password not set (code $LASTEXITCODE)" }

# Collect diagnostics into a known place.
Start-Process $tether -ArgumentList '--diagnostics',"$env:TEMP\tether-diag.zip" -NoNewWindow -Wait
```

The child process inherits the environment, so `--password-env` sees the variable set just
before. Clear it afterwards.

### cmd / batch

```bat
set TETHER="C:\Program Files\Tether\tether.exe"
start "" /wait %TETHER% --policy-refresh
if errorlevel 3 echo Tether is offline or the policy was rejected (code %errorlevel%)

start "" %TETHER% --connect 123456789 --view-only
```

### Ticket system or intranet link

```html
<a href="tether://connect/123456789">Connect to 123 456 789 with Tether</a>
```

A template such as `tether://connect/{{device.tether_id}}` works in most ticket systems. The
browser asks once whether to open Tether. Do not add a password to the link; it would be rejected.

## Security note: passwords on the command line

A positional password or `--password <pw>` is visible to every process on the machine that can
read command lines (Task Manager, `Get-CimInstance Win32_Process`, EDR and audit logs, shell
history). Use it only for tests.

| Method | Visible in the process list | Visible in shell history |
| --- | --- | --- |
| `--connect <id> <password>` | yes | yes |
| `--password-env <VAR>` | no (only the variable name) | depends on how `VAR` was set |
| `--password-stdin` | no | no, if piped from a secret store |

Prefer `--password-stdin` or `--password-env`, and fill them from a secret store. Better still,
connect without a password and let the remote user accept.
