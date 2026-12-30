# Checks on GitHub

| Workflow | When | What |
| --- | --- | --- |
| `checks` | every pull request, pushes to `main` and `release/**`, by hand | everything below, then the job **checks** that sums it up |
| `desktop` | inside `checks`, or by hand | Tether and TetherQS: Rust tests on Windows and macOS, Windows setup, macOS bundles, macOS smoke test. By hand also all files of a release ([below](#a-release-build)) |
| `server` | inside `checks`, or by hand | relay build and tests, the relay against the last release, SCTP and TURN crates, tools, Helm chart, alert rules, installers of monitoring and of Tether Manage as a service, TLS on port 80, Docker image |
| `scheduled` | Mondays; first of the month; by hand | known advisories in the locked dependencies; what moved upstream. Not required |
| `macos-smoke` | by hand | the smoke test again on the Mac apps of an earlier run |

## The required check

`checks` is the one check to require on `main`. It always runs, so it never leaves a pull request
waiting, and it passes only when every job passed. A job may be skipped for one reason: none of the
files it reads changed (`scripts/ci-checks.mjs`, `AREAS`). A pull request that only changes docs runs
no builds (`docs/policy.md` and `docs/examples/` are read by tests and do run some). A file no rule
knows (a workflow, `scripts/`, a new folder) runs everything.

Pushes to `main` and `release/**` run everything, whatever they change, and none cancels another:
a green branch head was tested as a whole. `[skip ci]` in the commit message saves a push of docs its run.

GitHub gives pull requests from forks no secrets. Their apps are built with test values
(`relay.example.com` and keys nobody holds, in `desktop.yml`): enough for the checks, of no use as
apps. Every other run without the four values fails in the build.

When a job starts to read files of another folder, add that folder to its area. A new job goes into
the `needs` of `checks`; `scripts/ci-checks.test.mjs` fails when it is missing there. A second job
for an area is named `<area>-…` (`manage-service`), so that it may be skipped with it.

`[skip ci]` in the last commit of a pull request also skips `checks`, and the pull request then waits
for a check that never comes: push a commit without it.

## A release build

`desktop`, started by hand on a branch or a tag, builds every file of a release from that one commit.
Besides its usual work it builds `TetherQS.exe`, Tether Manage, its download as a service and the relay's download. The job `release-files` runs only when
all the others passed. It gives the files their release names, in the folders of `dist/` (the relay in `relay/`, the service in `manage/`), and uploads them
with `SHA256SUMS` as the artifact `tether-release` (GitHub keeps it 90 days by default).
`checks` started by hand does this too.

The run stops at the start when one of the four values is missing, when the three apps do not have the same
version, or when it runs on a tag that is not `v<version>` (`scripts/release-files.mjs`). Only Tether Manage
(also as a service) and the relay build without the values.

It publishes nothing: no GitHub release, nothing on a relay, no signing key. A person checks the files and
publishes them in Tether Manage, which signs the release index ([updates.md](updates.md#building-a-release-on-github)).
Once SignPath has accepted the project, its signing goes between the Windows builds and `release-files`
([code-signing.md](code-signing.md)).

## The same checks on a PC

| Check | Command |
| --- | --- |
| User interfaces | `npx tsc --noEmit && npm test` in `apps/desktop`, `apps/quick`, `apps/manage` |
| Browser tests | `npx playwright-core install chromium-headless-shell webkit && npm run test:ui` in `apps/desktop` (needs `npm ci` in `apps/quick` too) |
| Tether Manage in a browser | `npm run test:ui` in `apps/manage` (browsers from `apps/desktop`: also `npx playwright-core install firefox`; one that is missing is left out, except on GitHub) |
| Layout | `node tools/ui-audit.mjs <desktop\|quick\|manage\|service> <label>` ([ui-audit.md](ui-audit.md)) |
| Tether Manage | `cargo test --locked` in `apps/manage/src-tauri` (Windows); its service build (Linux): `cargo test --locked --no-default-features --features service`, with `TETHER_API` naming a `tether-api` built in `server/api` (without it the tests against real relays are left out) |
| SCTP and TURN | `cargo test --locked --lib` in `crates/webrtc-sctp` and `server/patched/turn` |
| Chart and alert rules | `scripts/fetch-monitoring-tools.sh <tools> files`, then `scripts/test-deploy-files.sh <tools>` (needs `helm` too) |
| Tether Manage as a service | `scripts/build-manage-service.sh <dir> [file.tar.gz]` (Linux: `musl-gcc`, `rsync`, Node 20.19), then `scripts/test-manage-service-install.sh <tools> <dir>/bin/tether-manage-server` (no root; without the program a stand-in takes its place) |
| Tether Manage as a service, whole | `scripts/test-manage-service.sh <tools> <dir>/bin/tether-manage-server <tether-api> <unit tests>`: installed as above, with two relays, five people in a browser (its head says what it needs) |
| Monitoring installer | `scripts/test-monitoring-install.sh <tools>` (Linux, no root; installs nothing) |
| TLS on port 80 | `scripts/test-port80.sh <caddy> [nginx]` (Linux, no root) |
| Tether's core files | `scripts/test-core-files.sh` |
| Release script, with stand-ins for the scanners | `node --test scripts/release-files.test.mjs`, `python -I scripts/vtscan.py --selftest` |
| Licence notices | `node --test scripts/third-party.test.mjs`; `npm run licenses` in an app after `npm run build` |
| Relay | `scripts/build-relay.sh <dir>`, then `scripts/test-relay.sh <dir>` (Linux) |
| Relay against the last release | then `scripts/test-version-skew.sh <dir> <dir for the old build>` (Linux) |
| Invitation links, relay with both apps' own code | `scripts/test-invitations.sh` (Git Bash on Windows with WSL; not on GitHub) |
| Rollout, backup and restore of a relay | `scripts/test-deploy-relay.sh`, `scripts/test-relay-restore.sh <dir>` (Linux, no root) |
| Dependencies | `node scripts/dep-audit.mjs` (needs `cargo-audit`) |
| Upstream | `scripts/check-upstream.sh` (needs `jq`) |

`test:ui` also measures the host search: the slowest keystroke must stay under 16 ms on a PC. With `CI`
set, as on GitHub, the median must stay under 100 ms, since a shared runner pauses at random.

The SCTP tests that count time run on a paused clock (`#[tokio::test(start_paused = true)]`): it moves
only while every task waits, so a slow machine changes nothing. A loop in such a test must sleep, or
time stands still.

## New against the last release

`scripts/test-version-skew.sh` builds the last release from its tag (`OLD_TAG`, raised with each
release; a fork without that tag fetches it from this repository) and runs both ways: the released version's own relay tests against the new `tether-api` and
the new tests against the released one (policy, server keys, heartbeat, releases, custom apps,
diagnostics, audit, team list, tags), and the relay failover with released peers on the new
`hbbs`/`hbbr` and the reverse. A test that no longer holds because something changed on purpose is
listed in the script with the reason. The apps themselves are not run against an old relay there.

## Dependencies

`scripts/dep-audit.mjs` fails when an advisory is not in `scripts/dep-audit-known.txt`. Update the
crate; if that is not possible, or the code is not used, write the list anew with `--update`. The run
names entries that are gone.

## Actions and secrets

Actions are pinned to a commit, with the version in a comment. Look up a new one with
`git ls-remote --tags https://github.com/<owner>/<action>`. The workflows use four values as secrets
(`TETHER_SERVER` and the three public keys, [getting-started.md](getting-started.md)); no signing key is used.
Certificates and update keys stay outside GitHub ([code-signing.md](code-signing.md)).
