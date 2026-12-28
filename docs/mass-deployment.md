# Installing Tether on many computers

Unattended access on many computers with Group Policy, Intune, SCCM or an MDM: a silent install, the
background service, a permanent password, and your policy. One computer by hand:
[unattended.md](unattended.md).

## Which systems

| | |
| --- | --- |
| Windows | Windows 10 or Server 2016 and newer, x64. On ARM64 it runs through emulation, untested. Older Windows versions do not start it |
| WebView2 | The window needs it; Windows 11 and current Windows 10 have it, Server and LTSC editions often do not. Tether's setup gets it from Microsoft when it is missing, TetherQS only says so. Install it first where computers cannot reach Microsoft |
| macOS | 11 or newer, Intel and Apple silicon |

## Before you start

1. **Policy first.** Publish it in Tether Manage before the first computer is installed ([policy.md](policy.md)).
   For computers nobody sits at look at `security.approve-mode` (not `click`), `security.verification-method`
   (not `use-temporary-password`), `security.unattended` (on) and `security.user-settings`.
2. **Trust.** Files signed with your own certificate need it on the computers, or Windows warns
   ([code-signing.md](code-signing.md)).
3. **Network.** TCP 443 to your relays; proxies are found by themselves ([corporate-networks.md](corporate-networks.md)).
   The service runs as SYSTEM and uses the machine's proxy (`netsh winhttp`).
4. **Passwords.** One password per computer, from your password store. A shared one opens every
   computer when a single one leaks.

## Windows

Run as administrator or SYSTEM. The script may run again: it installs what is missing and sets the
password anew.

```powershell
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Password)
$tether = "$env:ProgramFiles\Tether\tether.exe"

$p = Start-Process $Setup -ArgumentList '/S' -Wait -PassThru
if ($p.ExitCode -ne 0 -or -not (Test-Path $tether)) { Write-Error "setup failed ($($p.ExitCode))"; exit 1 }

$p = Start-Process $tether -ArgumentList '--install-service' -Wait -PassThru
if ($p.ExitCode -ne 0) { Write-Error "service not installed ($($p.ExitCode))"; exit 1 }

$OutputEncoding = New-Object System.Text.UTF8Encoding $false   # or umlauts and accents arrive as ?
$Password | & $tether --set-password | Out-Host     # standard input: in no process list
exit $LASTEXITCODE
```

Do not write the password into the script or its command line where others can read them: Group Policy
scripts lie in a folder every domain computer may read, and Intune keeps scripts in its log. Fetch it
in the script, for example from your password store with the computer's own identity.

What the exit code of `--set-password` means for the deployment tool ([cli.md](cli.md#exit-codes)):

| Code | Meaning | What to do |
| --- | --- | --- |
| 0 | The password is saved | Done. Read the output: it warns when the computer's settings do not accept passwords |
| 1 | Not saved | Look at the message; try again |
| 3 | No relay answered and the computer has no policy yet | Try again later (Intune and SCCM do) |
| 5 | The policy does not allow a permanent password | Change the policy, not the script |
| 7 | Too weak: 12 to 128 characters, three of lowercase, uppercase, digits, symbols | Another password |
| 8 | Not an administrator | Run it as SYSTEM |
| 9 | The service did not answer | Try again; look at `sc query Tether` |

**Check the result:** `tether.exe --get-id` prints the ID, and the computer is in Tether Manage under
**Devices** a few minutes later. Give it to a group there; the group's rules apply at its next check.

**The key.** Without an earlier service the new one takes ID and key from the profile of the account that runs
`--install-service`. Run by a deployment tool or by another administrator, it does not know the key of a user who had Tether
open before: the computer gets a new one, and technicians who know the old key are stopped until they have typed the new
fingerprint ([SECURITY.md](../SECURITY.md)). So install the service before anybody uses Tether there, or confirm the installation
in that user's own window (Settings > *Install as service*).

**Detection rule** for Intune or SCCM: the file `%ProgramFiles%\Tether\tether.exe` with its version, and the
service `Tether`.

**Settings for some computers only**, without a group in Tether Manage: the machine policy, a REG_SZ value
`PolicyJson` under `HKLM\SOFTWARE\Policies\Tether` (Group Policy preferences can write it). It has the last
word on that computer ([policy.md](policy.md)).

**Updates** come from your relay from then on, also with nobody signed in ([unattended.md](unattended.md#updates)).
Do not deploy new versions with the tool as well.

**Remove:** `tether.exe --uninstall-service`, then `"%ProgramFiles%\Tether\uninstall.exe" /S`.

## macOS

A Mac cannot be set up without a person at it: *Install as service* asks for an administrator, and Screen
Recording has to be allowed in System Settings.

| Step | With an MDM | By hand |
| --- | --- | --- |
| `Tether.app` into `/Applications` | a package of your own | from the disk image |
| Accessibility | PPPC profile: allow | System Settings |
| Screen Recording | PPPC profile: can only let standard users switch it on themselves (`AllowStandardUserToSetSystemService`); macOS never lets a profile allow it | System Settings, once |
| Unattended access | – | Settings › Unattended access › *Install as service* |
| Password | script as root: `… \| /Applications/Tether.app/Contents/MacOS/tether --set-password` | Settings |
| Policy for this Mac | managed preferences `net.tether.app`, key `PolicyJson` | – |

A PPPC profile names the app by bundle ID (`app.tether.desktop`) and signature. It therefore needs builds
signed with one and the same certificate; ad-hoc signed builds are a new app to macOS at every update.

**FileVault.** After a restart a Mac with FileVault waits for the disk password before macOS and the network
start, and nobody can connect until it was typed there. Plan for a person at the Mac, or restart with
`sudo fdesetup authrestart`, which unlocks the disk once.

**The repeated screen recording question.** macOS 15 and newer ask from time to time whether an app
may go on recording the screen. On a Mac nobody sits at, no one answers. For supervised Macs Apple has the
restriction [*Force bypass screen capture alert*](https://support.apple.com/guide/deployment/depba790e53)
(`forceBypassScreenCaptureAlert`, macOS 15.1). How often the question comes for Tether, and whether the
picture stops while it is open, has not been observed yet: try it on one Mac before you rely on it.

## What was tested

The Windows steps ran as SYSTEM on a test machine with 0.7.0 ([unattended.md](unattended.md#set-up-by-a-script)).
Not tested: distribution through Group Policy, Intune, SCCM or an MDM, Windows on ARM64, and the PPPC
profile.
