# Release checks

Two steps before a release is published: real sessions with the built apps, and the malware
scanners, without which no file gets into `dist/`.

## Real sessions

One command puts the built apps into the test VM (Hyper-V, `tether-bench`) and prints a pass/fail list:

```sh
cd apps/desktop
VM_IP=<address> node e2e/release-check.mjs <folder>/tether.exe <folder>/TetherQS.exe
```

| Script | What it proves |
| --- | --- |
| (first lines of the list) | Both programs load the libraries they link from System32 only |
| `vm-pw-e2e` | Connect with the one-time password; it changes with the login and again after the session |
| `vm-ft-e2e` | Connect by Accept, chat, remote actions, files both ways, **Transfer files** off, Disconnect |
| `vm-drop-e2e` | Network cable pulled in the session: back by itself, no password, no Accept |
| `vm-noremote-e2e` | The technician cannot operate Tether's own windows |
| `vm-elevpol-e2e`, `vm-uac-e2e` | Admin access: off by policy, declined, unanswered, granted |
| `vm-host-e2e` (on its own, see its header) | Installed host with service: silent update from the last version keeps ID and password, old and new version connect both ways, silent uninstall |
| `vm-e2e`, `vm-fileclip-e2e` | Only with `--windows`, because they open a window on this PC: recording, files by copy and paste |
| `vm-console-e2e` | **Type clipboard text** into consoles, Windows Terminal and a text field, German and English keyboard |
| `vm-secure-e2e` | The same into a web page, the password field of an administrator prompt and the lock screen, with mouse clicks there; the VM restarts afterwards |
| `vm-restart-e2e` | **Open TetherQS again after the restart**: agreed (back once, same ID, new password), not agreed, a restart that never came; no start entry is left. Restarts the VM twice |
| `vm-block-e2e` (on its own, see its header) | **Block remote mouse and keyboard** on an installed host: refused until the host allows it, what the menu shows is what the host does (the PC's own mouse and keyboard and other programs' input, while the technician's mouse still works), free again after unblock, reconnect, a second technician and the end of the session |
| `vm-service-e2e` (about 30 minutes; part of the run, as the last one, when `OLD_SETUP`, `NEW_SETUP`, `OLD_TECH` and `RDP` are set, see its header; turns the VM off at the end) | The Windows service with real administrator prompts: update from the last version with password and 2FA set; what a standard user can and cannot change, in Settings and directly at the service; no secret of the service in the users' profiles; service stopped, removed and installed again; the connection window; uninstall with and without the application data; one prompt for an administrator; a technician with password and two-factor code: right, wrong and cancelled, also for files. With `--no-checkpoint` the start state is recorded, put back and compared at the end; while anything differs, the copies stay in the VM and the next run refuses to start (`tools/vm/vm-service.ps1 -Action restore`, header); not undone: event logs, Windows' caches and the registrations at the relays |
| `vm-two-users-e2e` (on its own, see its header) | Two Windows users of one PC run TetherQS at the same time, each with its own ID; a session to one does not reach the other |
| `tools/vm/vm-double-start.ps1` (through `vm-run.ps1`, after `vm-p2p.ps1 -Qs`) | TetherQS started twice at once, 25 times: one stays, and it holds the reservation of its ID |
| `qs-update-e2e` (on its own, on this PC, no VM) | A TetherQS update that does not start: the previous version comes back and says so, also when the window is closed or Windows signs out |
| `invite-real-e2e` (on its own, on this PC with WSL, no VM; needs debug builds with test keys, see its header, so it says nothing about the release files) | Invitation links with the real programs: off by default, link, page and download, code from the file name (also started again, or while TetherQS is open) and typed, connect and **Accept**, a second computer refused, **Withdraw**; ID and one-time password work with the feature on and off |
| `access-e2e` (on its own, on this PC with WSL, no VM; needs debug builds with test keys, see its header, so it says nothing about the release files) | Access list with the real programs, Tether and TetherQS as computers: nothing changes without a list; a listed technician gets in and is shown as verified; removed, they lose the running session and are refused afterwards; outside the area only after **Accept**; a list the relay hides comes with the technician |
| `terminal-e2e` (on its own, on this PC with WSL, no VM; about 3 minutes; debug builds as for `access-e2e`) | Terminal: Tether without the service and TetherQS refuse it with neither, one or both of its switches, before a password, without asking anybody, also with the login of a running session and from the command line; a typed Windows password is in no file. A terminal that opens needs the installed service: `vm-terminal-e2e` |
| `vm-terminal-e2e` (about 25 minutes, on its own, builds and relay as for `vm-access-e2e`, `RDP` as for `vm-service-e2e`) | Terminal on the installed Windows service, typed into with keys: refused with neither or one switch; with both the signed-in user without elevation over LAN, WebRTC and the relay, also at the lock screen; SYSTEM only with a Windows administrator's name and password, also with nobody signed in; with two people signed in the one who sees the card; refused where the signed-in user has full rights anyway, and without the service. End session, the window, a pulled cable, the right and the policy leave no shell and no program in it; start, end, person and account are at the relay |
| `two-windows-e2e` (on its own, on this PC with WSL, no VM; about 4 minutes; debug builds as for `access-e2e`) | Second window with another monitor: one session, one connection; focus, reload, lost connection, closing order; a terminal window beside both stays, and there is one question for a note. Pictures of a real second monitor: `vm-two-monitors-e2e` |
| `vm-two-monitors-e2e` (about 20 minutes, on its own, builds and relay as for `vm-access-e2e`; needs FreeRDP unpacked in WSL, see `rdp-monitors.py`) | Second window with two real monitors, on the installed Windows service: both pictures move, opening and closing does not interrupt the first; clicks at the corners arrive to the pixel, with the second monitor left, right and above, other sizes and Windows scaling; changed resolution, unplugged and plugged in again; two recordings, held keys, an administrator prompt, a cut line, a decoder that fails, 2 Mbit/s with 50 ms, removal from the access list. Without the keyboard hook, TetherQS and Macs |
| `key-change-e2e` (on its own, on this PC with WSL, no VM; about 5 minutes; debug builds as for `access-e2e`) | Changed key of a known computer: one that is started again (with `OLD_TECH` also updated from that version) causes no stop; one with a new configuration stops a new session, a file transfer and a session that was open, before anybody is asked; the old line is refused, the line it shows lets it in, for Tether and TetherQS |
| `vm-access-e2e` (about 30 minutes, on its own, with the relay in WSL on this PC; needs debug builds with test keys, see its header, so it says nothing about the release files; turns the VM off at the end) | Access list on the installed Windows service and a second computer in another group: no list and `off` as before; `accept`; `required`, each over LAN, WebRTC and the relay; outside the area, removed or without a proof (a program before 1.0) nobody gets in with the right password; a removed technician loses session and files within the next check, and neither **Try again**, the saved password nor file transfer brings them back; the same at the logon screen with nobody signed in; a damaged `access.json` stays strict and heals from a colleague or the relay. The start state is saved, put back and compared as in `vm-service-e2e --no-checkpoint` |
| `vm-key-change-e2e` (about 30 minutes, on its own, builds and relay as for `vm-access-e2e`) | Changed key of a known computer with the installed Windows service: no stop after the update from the last version (also with a session open), at the logon screen, with two Windows users, when a service follows the window that hosted; a reinstalled computer stops the technician until the first line of its fingerprint is typed; each over LAN, WebRTC and the relay |
| `vm-machine-policy-e2e` (about 10 minutes, on its own, builds and relay as for `vm-access-e2e`) | Machine policy in the registry with rules that cannot be read: only they are left out, the log names them, the others hold |
| `vm-clipboard-e2e` (on its own, in a VM whose start state is saved, see its header) | Copy and paste of text and files both ways between two Windows users of the VM, so without this PC's clipboard; off when the customer switches it off |
| `vm-relay <command>` | Not a check: runs any of the VM scripts above with a **test build**, whose relay it starts in WSL, and puts the VM back |
| `mac-pointer-e2e` (on its own, see its header) | A Mac host: its mouse pointer is not in the picture |

`--only pw,drop` runs a part. The account needs membership in Hyper-V Administrators, not an elevated
shell. Not covered, check by hand: the lock screen and the choice of Windows session on an installed host, and
the rest of a Mac on either side (on the host also **Stop Sharing** in the menu bar).

## Malware scanners

```sh
bash scripts/release.sh <folder>        # Git Bash on Windows; the folder with the built and signed files
```

The only way into `dist/`, so `dist/` means "passed", and Tether Manage publishes from there. Build into any other
folder. The script

1. finds the six files a person installs (Windows setup, TetherQS exe, Tether Manage exe, Mac `.dmg`, `.app.tar.gz`
   and TetherQS zip), in any subfolder. It reads the source commit out of TetherQS and Tether Manage, checks the version
   in that commit and writes version, commit, SHA-256 and name to `tools/release/builds.txt`. The commit of the setup and
   of the Mac files is inside an archive and is not checked,
2. scans all six (`scripts/release-checks.sh`, below),
3. copies them to `dist/windows`, `quick`, `manage` and `macos` and updates `dist/SHA256SUMS`, when all six passed and
   have not changed since step 1.

It stops at the first error, and nothing is copied then. It does not build, sign or publish, and there is no switch that
passes a flagged file. In an emergency a single file can still be published in Tether Manage from the build folder.

`scripts/release-checks.sh FILE...` is the scan alone:

1. **Microsoft Defender** (`MpCmdRun -Scan -ScanType 3 -DisableRemediation`, Windows only; without it there is no
   result, exit 2). It only reports: a detected file stays, and exclusions of the PC do not count.
2. **VirusTotal** (`scripts/vtscan.py`): looks the SHA-256 up, uploads unknown files (over 32 MB
   through an upload URL) and waits for the analysis, about 70 engines. The full JSON report goes
   to `tools/release/virustotal/<file>/<sha256 prefix>.json` and one line per scan to
   `tools/release/virustotal/summary.md`; commit both and `builds.txt` with the release.

Verdicts: CLEAN; WARN for a single detection by an engine other than Microsoft (printed and kept in
the report, exit 0); FLAGGED for any Microsoft detection or two or more engines (exit 1); ERROR
when there is no result: the analysis did not finish within the waiting time, the report is still the
one from before the new scan, Microsoft did not answer in it (such as a timeout), or a request failed (exit 2). No result is never CLEAN: run the check again later.
`release-checks.sh` exits with the highest code of its checks: 0 all clean (or WARN only), 1 a
detection by Defender or VirusTotal, 2 a missing file or a check without a result.

### A flagged file: scan the same file again

A verdict belongs to exact bytes, and it changes. So the bytes stay and the question is asked again.

- **Never build for a verdict.** `release.sh` takes a second build of a version only when `apps/`, `crates/` or `patches/`
  changed between the two commits. The flagged files stay in `builds.txt` and `summary.md`.
- **Run `release.sh` again with the same files,** at the earliest 2 hours after the flagged scan; before that it names the
  time and stops. It asks VirusTotal for a new scan of the file it has. A clean report counts for 24 hours, then the file
  is scanned again.
- One clean scan of the same bytes is enough, together with the clean Defender scan of the same run.
- **Still flagged by Microsoft a day after the first scan:** the script prints name, SHA-256 and detection. Report the
  file (below). From then on it is scanned again once a day.
- **The day after publishing** run `bash scripts/release-checks.sh` on the six files in `dist/`. Flagged then: **Halt** in Tether Manage,
  and the same rules again. No new build.

**Report to Microsoft:** <https://www.microsoft.com/wdsi/filesubmission>, "Software developer", one submission for each
file. Product "Microsoft Defender Antivirus", type "Incorrectly detected as malware/malicious", the detection name as
printed, and as additional information:

> Tether is an open-source remote support tool based on RustDesk (https://github.com/fnpanic/tether, AGPL).
> `<file>` is `<its Windows installer, made with NSIS and Tauri | the program for the person who gets help | the
> administrator's program | the Mac app>`. The files are not code-signed. The source of `<version>` is published there
> together with the release. VirusTotal shows `<detection>` from Microsoft (`<date>`). Microsoft Defender on our build PC
> reports no threat for the same file. SHA-256: `<sum>`. Please review the file and remove the detection.

API key: env `VT_API_KEY` or `C:\vms\virustotal\api-key.txt`. Never commit it. The free plan allows
4 requests a minute and 500 a day: the script keeps 15.5 s between requests and asks for an
analysis' status once a minute, so a file with a report that still counts costs 1 request and a scan about 6-10; a full
release (6 files) stays near 60. VirusTotal's free API terms exclude business and commercial use;
a commercial release process needs a paid plan.

### Why

2026-11-09: a user behind Zscaler with Defender got "Konnte nicht heruntergeladen werden – Keine
Berechtigungen" for `Tether_0.5.30_x64-setup.exe`. Defender had flagged an earlier setup (0.5.14,
2026-11-06) as `Trojan:Win32/Bearfoos.A!ml`: a cloud machine-learning verdict, typical for unsigned
remote-access tools, which company PCs with a higher cloud block level enforce at download time
(the browser then reports missing permissions). The checks show such a verdict before users see it.
Code signing with a trusted certificate is the lasting remedy against these ML verdicts.

An `!ml` verdict changes from file to file. Measured on 2026-12-26 with 0.7.2: the same source built twice
gave one `tether.exe` flagged by Microsoft and one not, and of seven setups with the same content, which
differ only in a file time, three were flagged. So one scan does not show that a code change caused or
cured a detection. Do not build again until one passes: Defender with cloud
protection let one setup install twice, quarantined the same file about 10 minutes after its first start
(2026-12-27, 00:17:47), and then removed it 3 of 3 times from `C:\Users\Public`, under the two names tried
(00:25 to 00:31). At 04:18, with newer signatures, the VM took that file again.
So look at the file in the VM again some time after its first start. The `tether.exe` to scan is the one in the setup
(`7z e Tether_<v>_x64-setup.exe tether.exe`), not `target/release/tether.exe`: the bundler changes
three bytes in it. Compare it with the same file of the last version.

### False-positive reports

| Date | File | Vendor / detection | Status |
| --- | --- | --- | --- |
| 2026-11-09 | Tether_0.5.30_x64-setup.exe (`4751cc11ce30edab`) | Microsoft `Trojan:Win32/Bearfoos.A!ml` (seen on 0.5.14) | submitted (WDSI, software developer) |
| 2026-11-09 | Tether_0.5.30_universal.dmg (`0b75c85daad7d710`) | Microsoft `Trojan:Script/Wacatac.B!ml` (VirusTotal) | submitted (WDSI, software developer) |
| – | TetherQS-0.5.28.exe (`c96fb051a1e4b788`) | Trapmine `malicious.moderate.ml.score` (VirusTotal, 1/71) | not reported (minor engine) |
| – | Tether_0.5.31_x64-setup.exe (`6a9b8be88e544af6`) | Sophos `Generic ML PUA` (VirusTotal, 1/70) | not reported: Sophos offers non-customers only its Intelix portal (account), no false-positive form; published 2026-11-09 by decision |
| – | TetherQS-0.5.29.exe (`e49e7298eb002b52`) | Trapmine `malicious.moderate.ml.score` (VirusTotal, 1/71) | not reported (minor engine); published 2026-11-09 by decision |
| – | Tether_0.5.31_universal.dmg (`20346f8a565b489e`) | Microsoft `Trojan:Script/Wacatac.B!ml` (VirusTotal, 1/61), same as the 0.5.30 dmg | published before the check finished; to be reported once Microsoft answers the 0.5.30 dmg report. Update archive and TetherQS zip clean |
| – | Tether_0.6.2_universal.dmg (`77a9cffabaad4b4b`) | Microsoft `Trojan:Script/Wacatac.B!ml` (VirusTotal, 1/61), same as the 0.5.30 and 0.5.31 dmg | published 2026-11-12 before the check finished; not reported again (the 0.5.30 report is open). Update archive and TetherQS zip clean |
| – | Tether_0.6.2_x64-setup.exe (`8bb485d05a10ae16`) | Sophos `Generic ML PUA` (VirusTotal, 1/68), same as 0.5.31 | not reported (see 0.5.31); Defender clean; published 2026-11-12 before the check finished |
| – | Tether Manage 0.6.2.exe (`3e6a7eefbe0a58aa`) | Trapmine `suspicious.low.ml.score` (VirusTotal, 1/71) | not reported (minor engine); not published to devices |
| – | Tether_0.6.4_universal.dmg (`c4651ff3e4e95029`) | Microsoft `Trojan:Script/Wacatac.C!ml` (VirusTotal, 1/61), a machine-learning verdict like for the 0.5.30, 0.5.31 and 0.6.2 dmg; Defender on the build PC, the update archive with the same app and the TetherQS zip are clean | to be reported to Microsoft before it is offered for download |
| – | Tether_0.6.0_universal.dmg (`c7d5ba4b3111fd5b`), Tether_0.6.1_universal.dmg (`a88d75ffec941de7`) | Microsoft `Trojan:Script/Wacatac.C!ml` (VirusTotal, one engine), the same machine-learning verdict; the update archives with the same apps are clean | not attached to the GitHub releases. The 0.6.2 dmg, flagged in November, is clean now and attached |
| – | Tether_0.6.4_x64-setup.exe (`37d90d3f59c49423`) | Sophos `Generic ML PUA` (VirusTotal, 1/70), same as 0.5.31 and 0.6.2 | not reported (see 0.5.31); Defender clean |
| – | Tether Manage 0.6.4.exe (`b0fd4f23f44c957a`) | Trapmine `suspicious.low.ml.score` (VirusTotal, 1/70), same as 0.6.2 | not reported (minor engine); not published to devices |
| – | TetherQS-0.6.5.exe (`a3725be971573337`) | Microsoft `Trojan:Win32/Wacatac.B!ml` and Trapmine `malicious.moderate.ml.score` (VirusTotal, 2/68), machine-learning verdicts; Defender on the build PC is clean, and the Windows code is that of 0.6.4 | to be reported to Microsoft; not published before that |
| – | Tether_0.6.5_x64-setup.exe (`8083ac3c73c83eba`) | Sophos `Generic ML PUA` (VirusTotal, 1/70), same as 0.6.4 | not reported (see 0.5.31); Defender clean |
| – | Tether Manage 0.6.5.exe (`7e3eb5e25f657ab6`) | Trapmine `suspicious.low.ml.score` (VirusTotal, 1/70), same as 0.6.4 | not reported (minor engine); not published to devices |
| – | Tether_0.7.2_x64-setup.exe (`2e7e6e5bc4a28b1c`), a test build of 2026-12-26 | Microsoft `Trojan:Win32/Bearfoos.B!ml` (Defender in the test VM, after the file had been installed there several times), a machine-learning verdict like for 0.5.14 and 0.5.30; the `tether.exe` in it is not flagged, Defender on the build PC is clean, and an hour later the VM took the same file again | not published; the release build needs its own check |
| – | Tether_0.7.2_x64-setup.exe (`80b845d921341f94`) and `tether.exe` (`637a62af76bf133f`), build `6e0c5aa` | Microsoft `Trojan:Win32/Wacatac.C!ml` (VirusTotal), Sophos and Trapmine as before; Defender in the VM: setup `Bearfoos.A!ml` | not published |
| – | Tether_0.7.2_x64-setup.exe (`df0fb357673e01e7`), 2026-12-27, sign-in deleted by Tether itself instead of `cmdkey` | Microsoft clean on VirusTotal, but `Trojan:Win32/Bearfoos.B!ml` in the VM; Sophos `Generic ML PUA` | not published |
| – | Tether_0.7.2_x64-setup.exe (`7a64042d9f246a4d`), 2026-12-27, the next build | Sophos `Generic ML PUA` (VirusTotal); Microsoft clean there, in the VM (up to half an hour after the first start) and on the build PC | test build, not published |
| – | TetherQS-0.7.2.exe (`5cd5a365d30118da` and `3131569e568cc895`), 2026-12-27, the same source as `8795a51079d51ea1`, which Microsoft passes | Microsoft `Trojan:Win32/Wacatac.C!ml`, Trapmine `malicious.moderate.ml.score` (VirusTotal); the VM and the build PC are clean | not published |
| – | Tether_0.8.0_x64-setup.exe (`b08510590ad727c1`) and TetherQS-0.8.0.exe (`b80f4bb8a9135417`), 2026-12-27 | Microsoft `Trojan:Win32/Wacatac.C!ml` (VirusTotal), on TetherQS also Trapmine `malicious.moderate.ml.score`; Defender on the build PC, and in the VM with cloud protection after that scan (installed and started there), is clean | the same files scanned again the same day: Microsoft clean on both (setup 11:44, TetherQS 14:02), only Trapmine left on TetherQS as for earlier versions; no report needed |
| – | Tether_1.0.0_x64-setup.exe (`b384103b4cd4bd92`), the tether.exe in it (`31423b3c107a0f76`) and Tether_1.0.0_universal.dmg (`593ccc9b08f7c266`), 2026-12-29 and 30 | Setup: Microsoft `Trojan:Win32/Wacatac.B!ml`/`C!ml` until 22:50, then clean; Kaspersky `UDS:Trojan.Win32.DBadur.gen`, Rising `Trojan.DBadur!8.18E88`, Symantec `Trojan.Gen.MBT`. tether.exe: Kaspersky, Rising, Sophos `Generic Reputation PUA`, Trapmine. dmg: Microsoft until 22:55, then clean. Defender in the VM (1.469.35, cloud) removes the installed tether.exe: `Trojan:Script/Wacatac.C!ml`; Defender on the build PC is clean | setup and dmg reported to Microsoft, setup to Kaspersky; **release all the same decided by the owner on 2026-12-30**. Lesson: also scan the tether.exe inside the setup, `release.sh` does not; and a clean VirusTotal result does not replace the installation in the VM |

Real sessions with the 1.0.0 files, 2026-12-29 (build `563d7c6`): `release-check.mjs` 11 of 11 and two Windows users 6 of 6
passed in the test VM, 60 of 60 double starts of TetherQS too. `vm-service-e2e.mjs` (update from 0.8.0) passed 59 checks, then stopped at
the uninstallation. On 2026-12-30 uninstallation, `vm-host-e2e.mjs` (2 of 5) and `vm-block-e2e.mjs` failed because Defender removed the
installed program; silent and administrator installation did not run. With the first set of files (`f902527`, the same but for
the double start of TetherQS) the service test passed 70 of 70, host 5 of 5, block 21 of 21. Both relays run 1.0.0. Not checked: the apps on a Mac.

Real sessions with the 0.8.0 files, 2026-12-27 (build `f4fe31c`): `release-check.mjs` passed, 11 of 11, in the test VM;
two Windows users at the same time passed; `vm-block-e2e.mjs` passed, also with a technician's program that hangs; the
test of the Windows service (update from 0.7.2) passed, 66 of 66. The relay tests and those of Tether Manage as a service
passed (build `c193954`, the same server code), and both relays run 0.8.0. VirusTotal: see the table for the setup and TetherQS;
Trapmine `suspicious.low.ml.score` on `Tether Manage 0.8.0.exe`; the three Mac files are clean. Known failure: one core
test about folder permissions (`protected_directory_enforces_creator_permissions`), as before. Not checked: the finished Mac apps were
not started on a Mac.

Real sessions with the 0.7.2 files, 2026-12-27 (build `0105362`): `release-check.mjs` passed, 10 of 10, in the test
VM; two Windows users at the same time and TetherQS next to Tether on one PC passed; the test of the Windows service
(`vm-service-e2e.mjs`: update from 0.7.1, settings, uninstalling, silent, administrator prompt) passed, 66 of 66. The
relay tests passed, and both relays ran 0.7.2 before the apps were published. VirusTotal: Microsoft clean on the
setup, TetherQS, Tether Manage and the three Mac files; Sophos `Generic ML PUA` on the setup, Trapmine on
`TetherQS-0.7.2.exe` and `Tether Manage 0.7.2.exe` (1 engine each), as for earlier versions. `tether.exe` on its own had
no VirusTotal result yet. Defender with cloud protection in the VM took all four Windows files after that upload; the
setup was started four times. Not checked: the finished Mac apps were not started on a Mac.

Real sessions with the 0.7.1 files, 2026-12-25 (build `9d0c522`): `release-check.mjs --windows` passed, 8 of 8
scripts, in the test VM. A double click on **Allow admin access** gives one administrator prompt, and the
fingerprint is the same on both sides. The relay tests passed, and both relays ran 0.7.1 before the apps were
published. Not checked: the finished Mac apps were not started by the tests, the German texts by a native speaker.
Known fault, also in earlier versions: the technician app has no field for the two-factor code, so a computer with
two-factor sign-in cannot be reached with its password. VirusTotal: Sophos `Generic ML PUA` on
`Tether_0.7.1_x64-setup.exe` (1/70) and Trapmine on `TetherQS-0.7.1.exe` (1/70), both machine-learning verdicts as
for earlier versions; Tether Manage and the three Mac files are clean. Defender clean on the Windows files.

Real sessions with the 0.7.0 files, 2026-12-25 (build `5140c8b`): `release-check.mjs --windows` passed
(pw, ft, drop, rec, noremote, elevpol, uac, fileclip); `rec` only after a fix of the test, which clicked
**Allow** within the half second in which 0.7.0 ignores it. `vm-host-e2e` passed: silent update from 0.6.5
with the same ID and password, sessions between both versions in both directions. Automatic updates of
unattended computers: `tools/vm/vm-update.ps1`, all cases. A Mac (macOS 27.2.1) as the host: no pointer in
the picture, clicks and double clicks, dragging (seen in the picture; the runner itself may not capture
the screen, so the script reports no selection), and files
copied between a Mac and Windows in all four directions (`mac-fileclip-e2e`). Not checked: automatic updates of unattended Macs (off
in this version), a power cut during an update, **Stop Sharing**, a locked Mac, several monitors, the new
texts of Tether Manage on screen, the German texts by a native speaker. VirusTotal: only Trapmine on
`TetherQS-0.7.0.exe` (`21b63da323bd385f`, 1/66, a minor engine, not reported); Defender clean on all files.

Real sessions with the 0.6.5 files, 2026-12-25: a Mac (macOS 27.2.1) as the host with
`mac-pointer-e2e`: no pointer in the picture (0.6.4: there at all three points), 53 pictures a second
and the same colours as 0.6.4. `release-check.mjs --windows` and `vm-host-e2e` (from 0.6.4) passed;
`vm-pw-e2e` failed once because it read the display of the one-time password right after a very short
session, waits up to 5 s now, and passed three times. The password itself changes at login. Not checked:
**Stop Sharing**, a locked Mac, a sleeping display, several monitors. All three Mac files are clean.

Real sessions with the 0.6.4 files, 2026-12-24: `release-check.mjs --windows` (8 scripts) and `vm-host-e2e` all
passed; on a Mac, ending the connection window's process ended the session.
