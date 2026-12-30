# Tether security model

Privacy and security come before convenience. This file lists what Tether protects, how, and where
each control lives in the code. If you change one of these controls, update this file in the same
change.

## Threat model

How a connection is encrypted, step by step with code references, is in
[docs/encryption.md](docs/encryption.md). This section lists what we protect, from whom, and what
is left.

### Assets

| Asset | Where it lives |
| --- | --- |
| Session content: screen, keystrokes, clipboard, files, audio, chat | Only on the two endpoints; in transit end-to-end encrypted |
| Control of a host | Granted by password, 2FA and/or the Accept click on the host |
| Device identity key (Ed25519) | Each device's config file (`Tether.toml`), unencrypted, `0600` on Unix |
| Server key (Ed25519) | `/var/lib/tether/id_ed25519` on every relay node |
| Admin key, updater key | Tether Manage vault on the admin's PC (argon2id + XChaCha20-Poly1305) |
| Accounts of Tether Manage as a service (optional) | `/var/lib/tether-manage` on its server (`0700`): each person's key, sealed with their password; drafts; the service's log and its key. Never the admin or updater key |
| Host secrets at rest | Permanent password hash, 2FA secret, remembered passwords (obfuscated, see below) |
| Metadata | Device IDs, IPs, machine uuids, connection times on hbbs/hbbr/tether-api; audit log |
| Device health reports | `status/` on each relay: pinned device keys, the last report and the history of each device that runs a monitoring agent; readable by the relay operator and team members |
| Mac build signing material | Sent per job to the Mac build runner ([docs/mac-build-runner.md](docs/mac-build-runner.md)) |

### Trust boundaries

1. **Endpoint ↔ endpoint**: the only place session content is in clear. Each endpoint trusts its
   own OS and user account.
2. **Endpoint ↔ relay node** (Caddy/nginx, hbbs, hbbr, TURN, tether-api): TLS on 443. The relay
   sees metadata, not content. hbbs is trusted to vouch for host keys (it signs them with the
   server key), which is the one place a relay node is trusted with more than availability.
3. **Admin PC ↔ everything**: the admin key signs policies, server key lists, team documents, access lists and
   custom apps; the updater key signs code. Clients verify both against compiled-in public keys.
4. **Browser ↔ Tether Manage as a service ↔ relays** (optional): HTTPS from the office network or VPN only. The service acts at the
   relays for the people signed in, with their roles; the relays refuse it every signing route
   ([below](#tether-manage-as-a-service)).
5. **Local user ↔ Tether processes**: the local IPC and config folder; Tether's own windows are
   guarded against remote input ([below](#tethers-own-windows-are-for-the-local-user-only-056)).

### Actors

| Actor | Can | Cannot (mitigation) | Residual risk |
| --- | --- | --- | --- |
| Remote attacker (internet, knows or guesses an ID) | Request sessions; try passwords; flood rendezvous | Get in without password/Accept; guess the 50-bit one-time password (per-IP throttling and blocking, rotation after 10 wrong attempts, [Authentication](#authentication)); downgrade to plaintext (refused on both sides) | Weak permanent passwords if policy allows them; social engineering of the Accept click; the viewer's ID and name in the prompt are self-reported |
| Malicious technician (legitimate session) | Everything the session permissions allow, as the logged-in user | Click or type into Tether's own windows (`own_ui_guard`); read or change Tether's config/install folders via file transfer; use Tether's own recorder without the host user's consent; change host settings remotely (this build has no remote path for that); open the camera view (`enable-camera` forced `N`); open a terminal without the signed right, or where the policy does not allow it ([Terminal](#terminal-10)) | Full control of the OS as that user by design: start programs (a command prompt included), files outside the guarded folders, admin rights if UAC is approved. Windows Mouse Keys and the On-Screen Keyboard still reach a Tether window ([below](#tethers-own-windows-are-for-the-local-user-only-056), W18). Recording with any other tool (screen recorder, modified viewer) is not prevented: the consent gate is enforced by the honest viewer. Where the host's policy `health.agent` is `on-request` or `install` and Tether's service runs, the session (any approval, control on) can have the organisation's signed health monitoring agent installed as a LocalSystem service even when the signed-in user is no administrator, or removed; visible in the connection window and the session audit log, blocked by machine policy `manual` ([Device status](#device-status-health-reports)) |
| Malicious customer (host side) | Show fake content; record their own screen; keep what the technician sends (files, clipboard); put content into the technician's clipboard while clipboard sync is on; read files the technician copies while file copy is on | Inject keyboard or mouse input into the technician's PC (input messages flow from viewer to host only); read files the technician does not send | The host is the trusted endpoint for what it shows; treat files and clipboard from a host as untrusted |
| Compromised relay host **without** the server key (hbbr only, Caddy, TURN) | See IPs, timing, sizes, host IDs; drop or delay traffic; serve stale downloads | Decrypt or alter session content (session keys are sealed to the host's ephemeral key; [docs/encryption.md §8](docs/encryption.md#8-who-can-decrypt-who-can-attack)); forge policies, key lists or updates (admin/updater signatures) | Denial of service; metadata; legacy TCP tunnels (W2) and version-0 sessions with non-Tether peers (W1) are readable |
| Compromised tether-api (or the relay's data folder) | Withhold or falsify what it serves: policy, release and monitor indexes it can only withhold or replay within their signed validity; refuse or accept enrolments, link or unlink devices in its own store and show false health; with control of its hbbs lookup answer, make any Tether proof pass there, so an attacker's agent shows on a host row that has no agent yet; admit anyone as a team member on itself; replay a staff sign-in token it received at another relay of the deployment within the token's lifetime ([Team access](#team-access)) | Give anyone team rights at another relay (the team document is admin-signed); make a client install or run anything not in an admin-signed index and signed with the updater key; start an agent install where the signed policy does not ask for it; forge or replay the session message (it is end to end in the session) | False health on its own rows; denial of service ([Device status](#device-status-health-reports)) |
| Compromised hbbs **with** the server key | Everything above, plus sign any key for any ID | Decrypt past or running sessions (forward secrecy) | **Undetected man-in-the-middle of the first session to a computer** by impersonating it. From 1.0 a technician's app stops, before it sends a password, when a computer it knows answers with another key ([docs/encryption.md](docs/encryption.md#a-known-computer-with-another-key-10)); before 1.0 this holds for every new session. A viewer proves who it is only with an [access list](#access-list-10) ([docs/encryption.md](docs/encryption.md#active-attacks-with-the-server-key)). Mitigated only by keeping the key secret, hardening and monitoring the relays, and rotating the key on suspicion ([key rotation](docs/key-rotation.md)) |
| Network attacker (Wi-Fi, ISP, LAN) | See IPs, timing, TLS record sizes, SNI; block traffic | Read rendezvous or session data (TLS with verified certificates, no unverified fallback, then end-to-end encryption); answer as a LAN host without its signed key | Denial of service |
| TLS-inspecting corporate proxy | Read the rendezvous signalling (IDs, machine uuids, device public keys, connect requests) and the clear handshake at the start of each relay stream | Decrypt session content (except W1, W2) or swap the host key without the server key | With a stolen server key, the MITM above. Clients behind one proxy share an IP as hbbs sees it, which matters for the `RegisterPk` key replacement in [docs/encryption.md](docs/encryption.md#related-replacing-a-hosts-key-at-hbbs-without-the-server-key) |
| Local malware on the host | Read the screen and input like any program; read the config (device key, permanent password hash, which is password-equivalent); use Tether's IPC as the user; sign Tether proofs for this user's own Tether ID (it can read the key); without Tether's service, swap the staged agent before the elevation prompt or break the install over the pipe | – (endpoint security is out of scope). It cannot get an elevated program started without someone approving the Windows prompt, which then shows the swapped file's (other or missing) publisher, and the genuine agent installs only its own verified copy | Full compromise of that host's sessions |
| Local malware on a Mac host with unattended access, running as an `admin`-group user | Replace `/Applications/Tether.app` (no password needed), which the root LaunchDaemon and the login-window host then run: root on that Mac | – (macOS lets the admin group change `/Applications`; an update signed by Tether must stay installable without a prompt) | Root on that Mac. Only where *Install as service* was used ([docs/unattended.md](docs/unattended.md#macos)) |
| Local malware on the viewer | Read the session, inject input into it, read remembered passwords | – | Full compromise of that viewer's sessions |
| Stolen technician laptop | Remembered peer passwords (obfuscated with the machine uid, so readable), trusted-device tokens, the team member key | Admin actions: the technician app has no admin key; if Tether Manage is on the same laptop, its vault still needs the passphrase | Unattended access to remembered hosts until their passwords change; the team key: its key entry's rights until removed from the team document, or a signed-in person's session until it ends (sign-out, deny list; [Team access](#team-access)) |
| Malicious update server (compromised relay serving `/download/`) | Withhold updates; serve an old copy of the signed release index (a device that already accepted a newer serial refuses it) | Make a client run code not signed by the updater key (minisign key `1AD0C3FBDCA3B4EA`, verified before install); change version, minimum version or rollout (the release index is signed by the admin key; the unsigned `latest.json` is not read by builds with `REQUIRE_SIGNED_INDEX`); offer an older signed build under a higher version (the signed trusted comment names file and version) | Denial of service: no updates while the device reaches no other source (after 30 days the app warns that the update information is out of date). Builds before the signed index: W9 |
| Holder of an enrolment grant (public: it is in the policy) | Enrol agents for Tether IDs whose identity key it holds, up to 30 new pins a minute per IP and `STATUS_MAX_DEVICES` | Enrol or link anything without a Tether proof by the key hbbs holds for the ID named; read anything | Many fake agents for IDs it registered itself (hbbs accepts new IDs freely): revoke the grant, remove their devices, renew |
| Person with a Tether Manage role (signed in, or a key entry with the role; no keys) | Read what the role allows on the relays' admin routes; an Operator removes devices, revokes tokens and handles diagnostics tickets; store unsigned proposals | Sign or publish anything (the relays refuse a session or key entry on every signing route; the vault does not sign while someone without KeyHolder is signed in) | A key holder may publish their own proposal without a second person (recorded as `same_person`) |
| Whoever controls the server of Tether Manage as a service (intruder or its administrator) | Act as the people signed in at that time, within their Tether Manage roles: read device lists, session logs and support files, delete tickets, remove devices, revoke tokens, store or remove proposals; show false pages; learn passwords typed meanwhile | Sign or publish anything, give anyone a role, start or see a session, run code on a device (it has no admin or updater key; the relays refuse a session or key entry on every signing route); change what a relay recorded | A key holder who signs a false proposal; accounts' keys work until their entries are removed from the team document ([after a break-in](docs/manage-service.md#after-a-break-in)) |
| Holder of the admin and updater keys | Change policy within the floor, trust another server key, ship signed code; in apps built with the agent switch, set `health.agent`, which makes Tether's service install or remove the signed agent on every machine the policy reaches | Turn off TLS verification or end-to-end encryption by policy (`FLOOR`) | Fully trusted: guard the vault and passphrase |
| Mac build runner sender | Run signed jobs on the build Mac | Run unsigned jobs, act as another sender, replay jobs ([docs/mac-build-runner.md](docs/mac-build-runner.md#security-model)) | A job is arbitrary code as the Mac user |

The relay operator is **not trusted with content**: hbbr and Caddy forward ciphertext. hbbs is
trusted to sign the right host key; with the server key, a compromised hbbs is the one relay
compromise that reaches content.

## Encryption everywhere

| Layer | Mechanism | Enforced in |
| --- | --- | --- |
| Transport to the relay | TLS WebSocket on 443 only (rustls default versions, TLS 1.2 or 1.3 with rustls; the native-tls retry uses the OS stack's range, and Caddy/nginx accept 1.2 or later; Let's Encrypt certificate, verified against the bundled Mozilla roots plus the OS root store, retried with the OS TLS stack, so a corporate inspection CA installed in the OS is accepted; never an unverified fallback). A fallback route uses TLS on port 80; it works only on relays where port 80 is forwarded to the TLS listener ([Server hardening](#server-hardening)). TLS is chosen only for domain names: an endpoint given as an IP address gets plain `ws://` (W4 below). With policy `network.direct = auto` and no proxy: direct paths beside it (LAN listener on the local subnet only; WebRTC/ICE for IPv6 and NAT hole punching, STUN only against our own relays, signalling only over the TLS WebSocket). Never with a proxy. | `apps/desktop/src-tauri/src/netpolicy.rs`, `docs/corporate-networks.md` |
| Client ↔ rendezvous server | The WebSocket to hbbs is authenticated by TLS alone (the upstream rendezvous key exchange is skipped on WebSocket, `common.rs::secure_tcp_impl`). The compiled-in Ed25519 server public key (`TETHER_PUB_KEY`, release builds refuse to compile without it) is what viewers verify **host keys** with: hbbs signs each host's public key with the server key. A server key list signed by the **admin key** can replace it (key rotation without reinstalling): while the configured server key is one of the listed keys, clients trust the active listed keys; lower serials are rejected, so a relay can neither widen nor roll back the set. A `key` option outside the list is trusted on its own; the UI cannot set it unless policy allows `settings.server` (default N), but a machine administrator can (W3 below). Upstream's custom-client routes are off in Tether builds: server and key are not taken from the exe file name or the environment variable `RUSTDESK_APPNAME`, and `custom.txt` beside the exe is not read (`platform/windows.rs::get_license_from_exe_name`, `common.rs::load_custom_client`). | `apps/desktop/src-tauri/build.rs`, `hbb_common::config::RS_PUB_KEY` / `server_keys_for`, `tether_trust::serverkeys`, [docs/key-rotation.md](docs/key-rotation.md) |
| Server key check | `hbbs -k _` / `hbbr -k _` reject clients that do not present the matching **public** key (`licence_key`), or one of `KEYS_ACCEPT` during a rotation. The public key is in every client, so this is a configuration check, not client authentication. A server asked for the check never runs without it: when `id_ed25519` exists but cannot be read (or cannot be created), hbbs and hbbr exit instead of accepting every client, and they do not write a new `id_ed25519.pub` beside it. A new private key file is created `0600`. | `server/systemd/*.service`, `server/docker-compose.yml`, `vendor/rustdesk-server/src/common.rs::key_accepted`, `require_key`, `gen_sk_in` |
| Relay limits | The server key is public, so anyone can use hbbr, also to pair two connections of their own. hbbr passes frames on piece by piece through a 32 KiB buffer per direction, so a session costs it about 100 KB whatever its clients announce. Before pairing a connection may send 64 KiB and has 10 s for the WebSocket handshake. A frame to or from a WebSocket is at most 16 MiB (what the clients' WebSocket library accepts). At most `MAX_CONN_PER_IP` (default 2048; a session behind one NAT needs two) connections per public address (IPv6: per /64); private and loopback addresses are not counted, they can be a proxy that hides the clients. A receiver that takes nothing for a minute is dropped, a slow one is not. hbbs refuses ids, uuids and keys over 256 bytes (it stores them without asking for a key) and ends a connection after a message over 128 KiB; its WebSocket handshake has the same limits as hbbr's. Its UDP answers go to the sender, except that a host's answer to a UDP punch goes to the caller that asked for one within the last 30 s. `MemoryMax=70%` in both units is the backstop: an attacker with many addresses can still fill it, which restarts the service. hbbs clears `control_permissions`, `controlled_context` and `token` in relay requests it forwards, because hosts would apply whatever the caller wrote there. | `vendor/rustdesk-server/src/relay_stream.rs`, `relay_server.rs`, `rendezvous_server.rs`, `server/systemd/tether-hbb{s,r}.service` |
| Peer ↔ peer (end-to-end) | Each device has an Ed25519 identity whose public key hbbs signs. The host signs a fresh X25519 key; the viewer seals a random 32-byte session key to it (`crypto_box`), and both derive one key per direction (BLAKE2b over the handshake transcript). Relay and LAN traffic is XSalsa20-Poly1305 (libsodium secretbox) with counter nonces. On WebRTC the stream is protected by DTLS only (the secretbox key is not applied there); the host signs its DTLS fingerprint into its identity (`IdPk.dtls_fingerprint`) and a mismatch or missing fingerprint fails closed. Forward secrecy: yes (ephemeral keys). Not covered: hbbs with the server key can impersonate a host ([docs/encryption.md](docs/encryption.md#active-attacks-with-the-server-key)); key exchange version 0 with non-Tether peers is broken (W1); legacy TCP tunnels run without the inner encryption (W2). | `client.rs::secure_connection`, `server.rs::identity_handshake`, `hbb_common::tcp::Encrypt`, `hbb_common::webrtc` |
| **No plaintext fallback (viewer)** | Upstream asks the user whether to "continue insecurely". Tether refuses the connection outright. **Exception:** a connection typed as an IP address or `host:port` skips the rendezvous, the handshake and this check; against a Tether host it fails, against a stock RustDesk host with direct IP access it would run unencrypted. | `vendor/rustdesk/src/client.rs::confirm_insecure_connection` (`#[cfg(feature = "tauri")]`), `client/io_loop.rs` (`is_direct_ip_access`) |
| **No plaintext fallback (host)** | The host aborts the handshake when the peer offers no key, sends no key exchange, the transport is not flagged secure, or this device's key pair is missing. The direct listener uses the same handshake. | `vendor/rustdesk/src/server.rs::identity_handshake`, `rendezvous_mediator.rs::direct_server` |
| Secrets at rest | Permanent password (stored as `SHA256(password ‖ salt)`, which is password-equivalent for login), 2FA secret and remembered peer passwords are wrapped with secretbox under a key made from the machine uid (`symmetric_crypt`). The machine uid is not secret (readable by local users, sent to hbbs at registration), so this is obfuscation, not protection against someone who can read the config. The device's Ed25519 secret key is stored unencrypted. Config files are `0600` on Linux/macOS; on Windows they inherit the profile folder's ACL. | `hbb_common::password_security::symmetric_crypt`, `hbb_common::config` |

## Authentication

| Control | Default | Where |
| --- | --- | --- |
| Approval | Incoming sessions need either a click on **Accept** on the host or a valid password (configurable to click-only or password-only). Accept is never pre-selected in either app. The request names the viewer's ID, says that the name is chosen by the other side and not verified, and says what is asked for (screen control, file transfer, camera, command line, network access). In the desktop app another request or a chat message never changes the request that is shown, and when the shown connection ends, a waiting request is never shown by itself; in TetherQS a new request appears above the running sessions' cards and Help closes. | Settings › Security |
| One-time password | **10 characters** from a 32-character alphabet, 50 bits (upstream default is 6). Changed when it has let somebody in, when the last remote session ends or drops (so one read on the screen during a session is no longer valid), and after 10 consecutive wrong attempts. Never sent: the viewer answers a per-connection challenge with `SHA256(SHA256(password ‖ salt) ‖ challenge)` inside the encrypted stream. | `security.rs` DEFAULTS, core `server/connection.rs` (`check_update_temporary_password`, `verify_h1`) |
| Permanent password | **≥ 12 characters, ≥ 3 character classes, ≤ 128.** Validated in Rust (authoritative) and in the UI. | `security.rs::check_password_strength`, `src/lib/security.ts` |
| Two-factor authentication | Optional TOTP (RFC 6238, 6 digits) required after the password. Enrolment needs a verified code before it takes effect. | Settings › Unattended access, core `auth_2fa.rs` |
| Windows session | A Windows host with several signed-in users asks the viewer which session to show. Until a valid answer it sends no picture, sound or clipboard and drops input and every other request that would start something; a session it cannot switch to closes the connection. Every login names the session it runs in, and the viewer shows nothing until that is the chosen session with the same user, or the technician accepts the other one; after a choice the viewer's core also holds back clipboard, copied files and sound, both ways, from the start of every later connection until the window has compared. A 0.6.3 host names only the user and does not wait: two sessions of the same user cannot be told apart when it does not ask. | core `server/connection.rs` (`wait_windows_session`, `is_allowed_before_windows_session`), `client/io_loop.rs` (`windows_held`), `src/lib/winsession.ts` |
| Other ways in | Bearer secrets, not identities. Resume ticket: a connection with the session's key and `companion_secret` skips password and Accept, **not 2FA**. It is valid while the session's connection runs (that connection is closed when the new one is authorised, so a session never runs on two) and for 120 s after it dropped; not after either side ended the session on purpose (Disconnect on the host, closing the host's connection window or ending its process, closing the viewer). The resumed connection keeps the permissions the host user last set. A file-transfer companion of a running session whose file permission is on skips password and Accept the same way. Switching **Transfer files** off ends the running file transfers of that connection (its companions, or the file-transfer connection itself) in both apps, and the host refuses file actions and incoming file data on a file-transfer connection whose file permission is off and stops the files it was sending, so a transfer started before the switch does not finish after it. With that permission off (also while the session may still resume), a file transfer with the session's key needs Accept, whatever password or secret it brings; a host that takes passwords only refuses it. The host checks this again after the 2FA code, because the permission can be switched off while the code is awaited. A client that uses another session key is a new connection and needs a password valid at that moment. A trusted-device token skips 2FA; upstream's recent-session rule accepts the session's one-time password until 30 s after the session's last traffic, not after the host's connection window was closed. A server-key MITM learns `companion_secret`. | core `server/connection.rs` (`resume_of_authed_session`, `resume_register`, `resume_forget`, `cm_lost`, `RESUME_WINDOW`, `is_file_transfer_of_authed_session`, `is_file_transfer_of_session_with_files_off`, `is_recent_session`, `send_logon_response_and_keep_alive`), [docs/encryption.md §6](docs/encryption.md#6-password-authentication) |
| Brute-force protection | Failed logins are counted per IP and per IPv6 /64, /56 and /48 prefix: more than 6 in a minute are throttled, more than 30 (IPv6 prefixes: 60/80/100) blocked. Counters live in memory and reset on host restart. For relayed sessions the IP is the one hbbs reports. The one-time password rotates after 10 consecutive failures. | core `server/connection.rs` (`LOGIN_FAILURES`, `check_failure`) |
| Identity verification | Viewers see whether the session is end-to-end encrypted and which path it uses, and can hover the shield for the host key's fingerprint. A device shows its own fingerprint in the same form (Tether: Settings › Security; TetherQS: Help), so the two can be compared over the phone; the comparison is up to the people. From 1.0 the viewer remembers the key of every computer from its first answer on: another one stops the connection before the login, until the technician types the first line of the fingerprint that the computer shows. Without an access list the host cannot verify the viewer: its ID and name are self-reported. | `Session.tsx`, `client/io_loop.rs` |
| Access list (1.0) | None: off until a key holder publishes one. Then the host checks which technician key connects, by its own admin-signed copy ([below](#access-list-10)). | core `src/tauri_ui/access.rs`, `tether_trust::access` |

## Central management (0.3)

| Control | Mechanism | Where |
| --- | --- | --- |
| Policy integrity | Policies are signed by the **admin key** (Ed25519), which never leaves the admin's PC. Clients verify against compile-time public keys, so a compromised relay cannot push or alter a policy. They ask every relay and take the highest serial, so one relay alone cannot hold a newer policy or server key list back. Lower serials are rejected (no rollback); both apps keep the highest accepted serial beside the cache (`policy-serial`). Layers resolve as defaults < profile < custom app < group < machine, with one exception: a custom app's setting is ignored for every feature the policy profile locks (`off`, `locked` or `hidden`), so a custom app can add restrictions and defaults but never unlock what the policy locks. The relay and Tether Manage validate a bundle strictly and refuse to publish a bad rule. In an app one rule never fails the policy: a rule with an unknown feature or a bad value is skipped and named in the log (`policy rules not applied`), a rule with a state or field from a newer Tether Manage is skipped silently, and the rest applies; TetherQS opens a custom app's attached profile the same way. Still refused as a whole: broken JSON, unknown top-level or group fields, an assignment to a group that does not exist. A policy that locks a permission off also takes it from running sessions and from sessions that resume, in both apps (desktop: in the connection window's process, at its next policy check), and a running file-transfer connection is closed when file transfer is locked off. | `crates/tether-trust` (`policy::resolve_with`, `Bundle::validate`, `Bundle::from_json`, `custom::open_app`), `apps/*/src-tauri/src/policy.rs`, desktop `sink::enforce_permission_locks` / `revoke_locked`, TetherQS `commands::revoke_denied`, `sink::take_denied` |
| Policy in the background service | The Windows service (`--server`) refuses **new** incoming sessions while policy `connect.incoming` is off or policy `update.minimum-version` is above its version, also at the logon screen: the app writes the refusal text into the core option `tether-refuse-incoming`, and the host sends it as the login error before any password exchange. Running sessions are not ended. The release index's mandatory/minimum state is enforced by the app and the connection window, not at the logon screen. The service has its own device id (option `tether-install-uuid`, taken over from the user's app at *Install as service*), and the windows beside it use that one, so a group applies to the PC whoever is signed in. TetherQS (from 0.7.1) refuses in the same way, also while a required update is missing, from its start on with the cached release index. | both apps `policy::apply_incoming`; desktop `incoming_refusal`, `store_service_uuid`, `uuid_known`, `pick_uuid`; core `connection.rs::on_open`; [docs/unattended.md](docs/unattended.md#policy-in-the-service) |
| Server key list | The admin key also signs which server keys devices trust (`GET /api/server-keys`). Whoever holds the admin key can therefore make devices trust another server key; it still needs a path into the TLS relay connection to use it. New server private keys are sealed in the vault like the other keys. Devices keep the highest accepted serial beside the cache (`server-keys.serial`), so deleting the cache does not reopen a rollback. The private key file exported for the relays is created readable by the current user only, and Manage keeps asking to delete it. Manage refuses to publish a key list that lacks the key a relay reports it signs with (when no relay reports its key, it publishes and says the list could not be checked), starts a new rotation from the relays' signing key, refuses to save key files into a folder that already holds another `id_ed25519` pair, and deletes only a pair whose public key is a server key of the vault. | `tether_trust::serverkeys`, `apps/manage/src-tauri/src/keys.rs`, [docs/key-rotation.md](docs/key-rotation.md) |
| Security floor | TLS verification, end-to-end encryption, 443-only networking and "no silent recording" are not policy features. The apps apply them on top of any policy. | `tether_trust::policy::FLOOR`, `security.rs`, `netpolicy.rs` |
| Serials | Tether Manage takes the next policy and key list serial only from documents that verify with its admin key and from its own published copies (never from what a relay reports), with an overflow check. | `apps/manage/src-tauri/src/main.rs` `next_serial` |
| Response size | Policy and key list answers are read with a hard limit (stop after limit + 1 bytes), so a relay cannot make a client buffer an endless answer. | `tether_trust::read_limited` |
| Admin API | Every admin request is signed over the relay's host name, method, path with query, timestamp, nonce and body hash (`Tether-Sig: v2 host=… ts=… nonce=… sig=…`). A relay accepts v2 only for the names in its `RELAY_HOST` (from `/etc/tether/server.env`; without it v2 gets `401`), so a captured request cannot be replayed at another relay. The signed host is a plain host name or IPv6 literal (`reqauth::host_of`); Tether Manage takes a relay address only as `https://host` with an optional port (no path, user name, query or fragment; `server_ok`), so the host that is signed is the host the request goes to. No app falls back to v1 by itself. The server allows ±300 s clock skew and rejects replayed nonces (kept 601 s, persisted across restarts; a failed write of `nonces.json` is logged and does not fail the request). Tether Manage and the technician app sign v2 and follow no HTTP redirects. v1 signatures (no host name, older apps) are accepted until `TETHER_SIG_V1=off` is set (W14). | `tether_trust::reqauth`, `server/api` (`sig_relay`), [docs/api.md](docs/api.md#admin-endpoints-signed-requests) |
| Keys at rest | Admin and updater private keys are encrypted with argon2id + XChaCha20-Poly1305 under the admin's passphrase. The vault has a format version: Tether Manage never saves a vault newer than it understands and keeps unknown fields, so it cannot drop keys it does not know. | `apps/manage/src-tauri/src/keys.rs` |
| Update integrity | Installers and TetherQS are signed with the updater key (minisign, key id `1AD0C3FBDCA3B4EA`) and verified against the compiled-in `TETHER_UPDATER_PUB_KEY` before installation. Clients below the minimum version cannot start or accept sessions. Release metadata (version, file, size, sha256, mandatory, minimum version, rollout, halt) comes from the release index signed by the **admin key**; a serial floor per channel refuses older indexes, and the unsigned `latest.json` is not read (`REQUIRE_SIGNED_INDEX`). Both apps also check the signed trusted comment (file name and version) of every artifact, so an older signed build cannot be offered under a higher version (W9). A device below a release's or the policy's minimum version is offered the release whatever its place in a staged rollout or `update.rollout = late`, never a halted release (both apps). TetherQS never swaps its exe while a session runs and counts a download as staged only after it verified. | `update.rs` (both apps), `tether_trust::release`, [docs/updates.md](docs/updates.md) |
| Updates by the service | From 0.7.0 a computer with Tether's service installs updates without a person (Windows: the service as SYSTEM; macOS: the root daemon). It takes only an entry of the admin-signed index that a relay answered with now, not expired, not halted, reached by the rollout and above the running version. The file goes into a folder only SYSTEM/Administrators or root can write (created with that access; a link or another owner is refused), is read back and verified there against the index (size, SHA-256, minisign signature, file name and version) and, on Windows, locked while the setup runs; the setup unpacks its parts into the same folder, not the shared temp folder. macOS also requires the installed app's signing identity. Never during a session or while Tether is open for a user (macOS cannot refuse a session that begins in the moment of the swap: it goes on in the old bundle); on Windows the old program comes back when the new one does not keep hosting. `update.enabled = N` switches it off. Attempts are recorded before they start (1 h, 6 h, 24 h, three installs per version). No setting of a standard user names the file or version. | desktop `unattended.rs`, `update::service_offer`, `agent::win::{secure_dir, open_locked}`; [docs/unattended.md](docs/unattended.md#updates) |
| Permanent password set by a script | `tether --set-password` (0.7.0) needs administrator rights, reads the password from standard input only and applies the strength rule of Settings. It asks a relay for the policy first and changes nothing when none answers and none is cached. The core's `--password <pw>` command is refused. Where policy `security.permanent-password` is off, the hosting process itself refuses a new password, whichever program asks. | desktop `cli.rs`, `policy::apply_core`; core `ipc.rs`; [docs/cli.md](docs/cli.md#setting-the-permanent-password) |
| Settings of the Windows service | From 0.7.2, where Tether runs as a service, its settings belong to the PC and not to whoever is signed in. The service answers a window without administrator rights only from an allow-list (`ipc/gate.rs`): status, the ID, the one-time password and the options with their secrets left out (a proxy address without its user name and password). The device key, the password hash, the 2FA secret and a proxy password are never given to it, and it can change picture quality, codec, microphone and the one-time password, nothing else. Everything else needs an elevated process: Settings asks Windows once (UAC) and hands the change to a helper of the same program over a one-shot pipe that only this user and Administrators can open; both ends check the other's program, and the window also checks that the client is the process it started. The helper takes only the options of Settings, a strong password or 2FA, and when another account confirmed the prompt it first asks in its own window, naming the change. No value is on a command line or in a log. Windows without the service, TetherQS and macOS are unchanged: there host and user are the same account. Policy `security.user-settings` lets standard users change (not read) these settings again, for the whole profile or by machine policy; a group can turn it off but not on. | core `ipc/gate.rs`, `ipc/windows.rs`; desktop `admin_settings.rs`, `policy::users_may_change`; [docs/unattended.md](docs/unattended.md#who-may-change-the-settings-windows) |
| Windows of the host process | From 0.7.2 the host accepts a connection window (`--cm`) only when the pipe is served by the same program in the same Windows session. Otherwise it starts its own window, and without one it refuses the session. | core `ipc/windows.rs` `connect_window` |
| TetherQS's admin helper | From 0.7.2 the program file is locked (no writing, renaming or deleting) and compared with the file the running process was started from before a helper is started from it; helper and TetherQS check each other's program, and the picture is passed in named memory that only SYSTEM, administrators and that user can open. Between the customer's Yes and the start of the elevated process Windows itself protects the file no further, and without a code signature its prompt names no publisher. | core `platform/windows/own_exe.rs`, `ipc/portable.rs`, `server/portable_service` |
| Recording consent | Tether's recorder requires an explicit Allow from the other party for every session, regardless of policy. A reconnect of the same session (resume ticket, up to 2 minutes) keeps the answer until the person switches it off. The viewer never assumes the permission. This binds honest viewers only: the host just withholds the permission, so a screen recorder or a modified viewer is not stopped. A viewer that keeps asking is shown at most once per 10 s per connection, and Allow is never pre-selected. | core `client.rs`, `server/connection.rs`, `docs/recording.md` |
| Diagnostics | Exports redact passwords, salts, key pairs and tokens. A system proxy's user name and password are removed before the proxy URL is logged (`without_credentials`). Uploads are accepted only for tickets an admin opened (8 characters, 24 h, one upload, kept 7 days). Tether Manage reads at most 4 MiB of an upload's `diagnostics.json` and shows at most 8 MiB of text. | `diag.rs`, `server/api` |
| Sign-in at a proxy | Where a proxy that somebody set up offers `Negotiate` or `NTLM`, Windows (SSPI) signs in with the account the process runs as; Tether never sees, asks for or stores that password. Not for a proxy announced by the network (WPAD), and each method not again for 30 minutes after a refusal. The sign-in is done on a port of `127.0.0.1` that wants a random password of the running process, so other programs of the PC cannot use it. As with every program that signs in at an `http://` proxy, the proxy could try to pass the sign-in on elsewhere: name only proxies you run. | `proxy.rs` (`sign_in`); [docs/corporate-networks.md](docs/corporate-networks.md#proxies-that-want-a-sign-in) |

### Invitation links

Optional, off by default (policy `connect.invitations`, [docs/invitations.md](docs/invitations.md)). An
invitation only tells a technician which computer is ready. It gives no access: the person there
accepts as always, and policy, minimum version and blocking apply unchanged.

- **The code** has 60 random bits, is valid for at most 24 hours and for one computer. The relay stores only its
  hash; codes are in no relay log and no audit record, and are masked in the apps' own logs and
  diagnostics. Guessing is limited to 30 requests a minute and address.
- **Who creates one**: technicians in the roster or signed in, up to 20 open ones each. A technician who
  is removed, and a policy that switches the feature off, end them at once.
- **Bound to a key**: the computer signs its report with its ID's key, the relay checks it against hbbs.
  Tether closes a session opened from the invitation when the other side has another key.
- **What is left.** The link is a bearer link: whoever opens it first can use it and choose the computer
  name shown. The technician must compare the name with the customer by phone; Tether asks for that
  before every first connection. The relay serves the page and the list of claims, so whoever
  controls the relay controls both, as with the download page. On Windows the code is in the name of the downloaded file, so programs and people
  on that computer can read it (also browsers' download lists and antivirus logs); a used or expired one is worthless.

### Session audit log

Every host reports its incoming connections to the first relay of its build, or to another of its
relays while that one does not answer (from 0.7.0) (`POST /api/audit/conn|file|alarm`, [docs/api.md](docs/api.md)); Tether Manage › Sessions shows them.

- **What is logged**: time (relay clock), host Tether ID and base64 machine uuid, connection
  number, the technician's Tether ID, display name and IP address as the host saw them, the
  address the host posted from, connection kind and how it was approved (click, password), file
  transfers with folder or file path, count and up to 10 file names with sizes, disconnects, and
  alarms such as IP whitelist blocks. No session content, no file content, no passwords.
- **Not authenticated.** Hosts have no device key, so a post is unauthenticated device telemetry
  like the heartbeat: anyone who can reach a relay can add records under any ID, or fill the log
  within the limits (8 KiB per record, 120/min per IP with an IPv6 client counted by its /64,
  60/min per device; one address a tenth of a day's space, one day half of what the other days
  leave). Someone with many addresses can so keep the rest of that day out of the log, but not
  remove earlier days, and the refusals are counted and alerted. Records are
  never used for anything else (no device, policy or access decision); read them as a log of what
  hosts reported, not as proof. A host that cannot reach the first relay within 120 s drops the
  record (its log says "Audit post dropped").
- **Privacy and retention**: names, IP addresses and file paths are personal data. Files are
  `0600` under `/var/lib/tether-api/audit/`, readable only with an admin-signed request, kept 90
  days within 1000 MB (`AUDIT_RETENTION_DAYS`, `AUDIT_MAX_MB`; `AUDIT_RETENTION_DAYS=0` stores nothing).
  CSV exports leave the relay: handle them like the records. One query answers at most about
  8 MiB of records and sets `X-Audit-Truncated: 1` when it cut; the Sessions page of Tether
  Manage then names the relay. Its monthly report reads on within limits (docs/management.md), and says in red (and in the
  name of the CSV file) when a relay did not answer, removed, refused or cannot read records of the month, or has more than
  the limits. Records a host could not deliver are missing without a word. Its times and computers are what hosts reported: a
  working list for billing, not proof.

### Team access

Technicians and other staff get an org-scoped identity without the admin key. Each technician app
(and each run of Tether Manage) has its own Ed25519 key, and every member request (`/api/team/*`) is
signed with it in the admin request format (relay host name, method, path with query, timestamp,
nonce, body hash; ±300 s; replayed nonces rejected, same persisted cache as admin requests; v1
without the host name as for admin requests, W14), naming the key with `kid`. The desktop's key file
is generated only when it is missing (an unreadable or damaged file is reported, never replaced),
written to a temp file, `0600` on Unix (on Windows only the profile folder's permissions), and
linked into place without replacing (`apps/desktop/src-tauri/src/team.rs::key_at`). Who a key
belongs to, and what it may do, comes from one of two places:

- **A sign-in session** (0.7.0; [docs/sign-in.md](docs/sign-in.md)). The person signs in with the
  organisation's identity provider (Microsoft Entra ID is the documented one) in the system browser
  (authorization code with PKCE). The app posts the access token, signed with its key, to every
  relay (`POST /api/team/session`). Each relay checks the token itself: RS256 against the provider's
  keys (fetched over HTTPS from the issuer's host, compiled-in web PKI roots, no proxy), `ver` 2.0,
  issuer, tenant, audience, client, time with 300 s skew, at most 28 h lifetime, no groups overage,
  `oid` not on the deny list, and only the `roles` claim mapped through the signed document. It then
  binds a session to **that key**: the person's later requests are ordinary signed requests, so a
  stolen access or refresh token alone cannot make them, and a token (`uti`) binds one key per
  relay (`409 token-used`). The session ends at the token's expiry or `TEAM_SESSION_MAX_MINUTES`
  (default 60), whichever is first; permissions are recomputed from the document in force on every
  request. The refresh token is kept only in the OS credential store, the access token only in
  memory while it is posted, neither in files or logs (`apps/desktop/src-tauri/src/oidc.rs`,
  `server/api/src/oidc.rs`).
- **A key entry** in the team document: services (the bridge, scripts) and break-glass staff, and,
  until everyone signs in, technicians as before 0.7.0. The administrator adds the public key with
  a name after comparing its fingerprint out of band. With `oidc_only` only entries marked as a
  service keep working. From 0.8.0 an entry can have Tether Manage roles instead of team rights,
  never both (below).

**The signed mapping.** Who is a member and with what rights (`write`, `audit`, `sbom`, `agent`,
`customers`), which directory roles map to which rights or Tether Manage roles, the deny list and the
provider's issuer, tenant, audience and client id are one **admin-signed team document**
(`tether_trust::team`), published by a key holder (`PUT /api/admin/team`; serial must rise).
Clients read the sign-in settings (`GET /api/team/config`) and verify them against the compiled-in
admin key, never trusting the relay's word; each relay verifies the document it is given. A relay
operator who can only change configuration cannot grant rights through it. Customer scope is
enforced by the relay: a device outside a member's customers answers exactly as an unknown one.

**A compromised relay** (tether-api or its data folder) can and cannot:

- It **can** treat anyone as a member on itself, or serve false data: it holds that relay's data
  anyway. Whoever can write its data folder or `ADMIN_PUB_KEY` decides who is a member there (put
  back an older document, trust another admin key).
- It **cannot** give itself or anyone rights at **another** relay through the team document (that
  is admin-signed, and its serial cannot go back by a publish), make a client or Tether Manage trust
  other sign-in settings (they verify them with the admin key), or sign anything with the admin or
  updater key (Tether Manage sessions never sign; [Central management](#central-management-03)).
- It **can replay a token it received** at another relay of the deployment within the token's
  lifetime: all relays share one API registration, so a valid access token is accepted by each of
  them once, bound to the first key that presents it there. The same holds for anyone who obtains a
  valid token elsewhere (a log, a compromised desktop). Bound: the token's lifetime and the session
  bound (60 minutes). Mitigation: the desktop posts the token to every relay at once, so a replay
  meets `409 token-used` where the person's session is already open, and raises an alarm and a
  `token-used` audit record. Accepted for this release because one organisation runs all relays of a
  deployment; later: a key-bound token or one API registration per relay.

**Leavers.** Disabling the account in the provider stops renewal: access ends at the latest when
the current session ends, at most `TEAM_SESSION_MAX_MINUTES` (60 by default) later; a role removed
in the directory likewise takes effect at the next renewal. At once: the person's `oid` on the
document's deny list, effective on each relay as soon as it gets the document (remove the person's
key entry too, if there is one). A key entry removed from the document is locked out at once on
every relay that gets it; a relay that missed a publish still accepts the old entries and roles, so
publish to every relay (Tether Manage names relays that serve an older document). A stolen key
entry's key gives its holder that entry's rights until it is removed; a stolen desktop key alone
gives no rights once people's key entries are gone, but with a valid token it gives the person's
rights until the session ends.

**What members can do.** Read the health summary, reports and history (within their customers),
software lists and the software search with `sbom`, the session audit records of one device at a
time with `audit` (names, IPs and paths are personal data, so it is off by default), the device
list without IP addresses or policy serials and the shared tag document (fleet-wide). With `write`:
the shared tags (one JSON object, ≤ 512 KiB, replaced as a whole with optimistic concurrency on
`rev`; the relay does not interpret it and it must not be used for any security decision; tags are
**not secrets**, never put passwords or keys in them) and linking, unlinking and removing devices.
`agent` is checked by the viewer's app only (the host decides by its own policy). A member cannot
change policies, releases, the team document or anything else admin-signed; a member key is never
accepted as an admin key.

**Tether Manage roles.** A person signed in to Tether Manage with a Tether Manage role (Auditor,
Operator, PolicyEditor, Publisher, KeyHolder) reaches the relay's admin routes that only read or
operate (devices, status, session and team audit, policy history, releases; diagnostics tickets,
device removal and token revocation for an Operator) and stores **proposals** (unsigned, never
live). Everything that signs or publishes needs the admin key, which stays in the vault on a key
holder's PC under the passphrase; while someone without KeyHolder is signed in, Tether Manage's
vault does not sign. A proposal is only what its proposer states. A policy or team proposal names
the live document its draft was started from; when another one is live now, publishing it needs an
extra tick, because it can undo a newer change (a deny list entry, a minimum version). Somebody can
state a current one, so the list of changes in the publish sheet is the check that counts. The file
address and SHA-256 values of a release proposal are shown as not verified: a matching file is the
proposed one, not necessarily the built one. The key holder confirms with a tick that the file comes
from the build run and matches its `SHA256SUMS`; Tether Manage cannot check that itself. The same person may propose and sign (a key holder can publish alone anyway);
the record says so (`same_person`; `null` when the relay cannot know it). A publish without a sign-in (break-glass) is recorded under the
admin key only, naming no person ([docs/management.md](docs/management.md#sign-in-and-roles)).

From 0.8.0 a key entry of the team document can have these roles too
([docs/management.md](docs/management.md#tether-manage-roles-of-a-key-entry)): the same routes, the same refusals,
the same records, under the entry's name and key id. Unlike a session such a key has no end date: whoever holds it has
the roles until a document without the entry reaches the relay, then at once no more. A sign-in can ask for Tether Manage
alone (`manage_only`): that session never has technician rights, even when the person does, also after the document changes.

**The team audit log.** Every member and admin request that reads or changes a device's data,
every sign-in (and refusal) and every admin change is one JSON line in
`team-audit/<day>.jsonl` on the relay that served it (`0600`): time, person (name, `oid`, user name,
key id), IP address, event, device, a short detail, result; never report or list contents, search
hits or tokens. The exception is the **session note** (`session-note`, from 1.0): ticket number, outcome and up to
500 characters a technician writes about a session. The technician's key signs the request, so the relay knows
who wrote it, not whether that person was in the session; the log keeps no signature, so a relay taken
over could invent notes. Nobody can change or delete a note before the log's retention ends: a new note of
the same person replaces it in the monthly report, and the old one stays readable in Team activity. At most 5 a minute per key.
The journal gets only the hash of a note's line, never its text; the backup of the relay has it. Events the desktop reports about itself (exports, session starts, agent requests)
are marked `self_reported`, and so are the log heads a Tether Manage service leaves there (the relay checks only their
form). One writer thread with a bounded queue: a full queue or a write error
drops records, counted in the log, the metrics and the journal; the relay keeps serving (fails
open) and refuses to start without a writable audit folder. **Tamper limits:** each line carries
the SHA-256 of the line before (`prev`), so an edited, removed or inserted line shows as a break,
but only to someone who kept a later head: whoever controls the relay can rewrite the whole log
after the last head anyone kept, or stop logging. Tether Manage's **Team activity** stores each
relay's last checked head and warns when the log no longer continues from it; forwarding the
journal (each line, of a session note its hash, and the head every 10 minutes) to a separate SIEM is the only copy a relay
cannot change afterwards (journald drops lines above its rate limit unless
`LogRateLimitIntervalSec=0`). No route lets a member change the log. Retention: 90 days and 2 GB
(`TEAM_AUDIT_RETENTION_DAYS`, `TEAM_AUDIT_MAX_MB`). Readable with the admin key or a Tether Manage
role, not by team members with `audit` (it is staff personal data). Details:
[docs/api.md](docs/api.md#team-audit-log).

**Limits**: 120 requests/min per member key, 60 failed signatures/min per IP (IPv6 per /64), 20
refused tokens a minute per key; requests without `kid` (desktops before 0.7.0) are checked against
every key entry outside the state lock, at most two at a time (`429 busy` beyond); at most 2 000
entries and 256 KiB per document (a plain roster 500 and 64 KiB), 5 000 sessions; body limit 512 KiB
(tags); `team/team.json`, `team/sessions.json` and `team/tags.json` are `0600`.

### Access list (1.0)

The admin-signed access list (`tether_trust::access`) says which technician keys may connect to which policy groups, and how
strict each kind of computer is: `off`, `accept` or `required`
([management.md](docs/management.md#who-may-connect-to-which-computer)). The proof is described in
[encryption.md](docs/encryption.md#7-what-each-side-knows-about-the-other).

- **The host decides alone.** Relays, hbbs and Tether Manage as a service cannot admit anybody. All ways in (relay, WebRTC,
  LAN; password, one-time password, Accept, resume, file transfer) pass one check directly before a session starts. An app
  build that forgot to set the check refuses every session.
- **An additional condition**, never instead of the password, 2FA or Accept. A stolen key file alone opens nothing.
- **Removal** reaches a host at its next policy check (15 minutes by default) or with the login of a colleague who has the
  newer list, and ends running sessions that no longer pass. If **all** relays hold it back and no such colleague
  connects, it does not arrive; there is no expiry date, so that nobody is locked out by a date.
- **No way back:** a host refuses a list with a lower serial than it had. If its copy is damaged or signed by a key it
  no longer trusts, the last strictness stays, with nobody listed. The local machine policy cannot change the list.
- **What the card says:** "Verified: name, organisation" comes only from the list. For a listed person the name and picture
  the app sent are not shown. Everybody else gets the warning that the name is not verified.

What it does not do:

- Hosts before 1.0 check nothing.
- With `accept` a user can still be talked into a click.
- On Windows without the service, on macOS and in TetherQS the person at the computer can weaken their own computer
  (delete the stored list, run another program), not others.
- The key file of the technician's app is not in the operating system's credential store. Malware on that PC can
  use or copy it; the entry must then be removed and the app get a new key.
- An administrator of a host can have left other ways in.
- What hosts report about the list (Tether Manage, **Devices**) comes through the relays and is not evidence. Tether Manage
  counts a report only if it is signed and no relay knows another key for that computer, but anybody can report a made-up
  computer with an own key.
- The list is public. It shows the organisation's name, the number of entries, group patterns and strictness, and for each
  entry its groups. Keys are hashed
  and names encrypted with a key derived from the person's public key, so only who has that public key can read the
  name: a computer the person connects to, or an administrator. The hash has no salt and stays the same from list to list:
  who keeps copies sees when an entry came, changed or went. The encrypted name is as long as the name plus 16 bytes. A
  computer that knows a technician's key can look up that person's whole area, with the names of other customers' groups.
  Use numbers instead of customer names for groups if that matters.

### Terminal (1.0)

A technician can open a command line on a computer without anybody seeing its contents there. It is off for every person and
every computer. Two signed switches have to be on, and the host checks both itself, whatever the viewer or a relay says:

- **the person**: the tick **Terminal** in the access list, for a computer in the person's area
  ([management.md](docs/management.md#who-may-connect-to-which-computer)). Without an access list nobody has it;
- **the computer**: the policy feature `permission.terminal`, off by default, and unattended access: the Windows service, or
  both launchd entries on a Mac. Tether without them, TetherQS and Linux hosts refuse always.

This holds in every mode of the access list, also "everybody, as before". A password, a click on Accept and the login of a
running session are needed in addition and replace neither. The host looks at both switches before it asks or tells anything,
again directly before the session starts, and about once a second while it runs: a shell ends when one of them is gone,
also when the viewer has stopped reading. A viewer that takes nothing for 30 seconds loses the connection.

- **Account:** the user who is signed in to the Windows session that shows the card, without elevation; on a Mac the signed-in
  user, and nobody at the login window. SYSTEM only after name and password of a Windows administrator of that computer. The
  password travels in the encrypted session, is stored on neither side, and wrong ones are slowed down and
  reported as an alarm. It is checked before anybody is asked to accept, so a technician with the right can find out whether a
  password is correct without a click at the computer.
- **A signed-in user whose programs all run with full rights** (the built-in Administrator, or UAC switched off): a shell of that
  user would have them too, so it is refused before anybody is asked; only the Windows login opens one. Tether that somebody runs as SYSTEM without the
  service refuses as well.
- **The user's say:** the card and the connection window name the command line, and full rights before Accept. End session ends
  it. Who switched the technician's keyboard off in a running session closes that technician's terminals with it, and a
  new one has to be accepted; where nobody is asked (password only) it is refused. The host knows the technician by the key
  of the access list, whatever number or name another connection sends, and one more connection under the same number changes
  nothing about the first (exception below).
- **One shell for one connection.** It ends with the connection, and the programs in it are ended. What the viewer sends about
  persistent shells or shells of others is ignored.
- **Record:** start, end, person and account (`user` or `system`) are in the session audit log; the name is the one of the
  access list, not the one the app sent. Commands and output are **not** recorded: they would contain passwords. If you need
  them, switch on PowerShell script block logging by group policy (*Administrative Templates > Windows Components > Windows
  PowerShell*); it covers PowerShell only.
- **At the technician** the output of the other computer is only text: links in it are not clickable, and codes for the clipboard,
  the window title or the window size do nothing. Pasting several lines asks first, unless the program there announces that it takes a paste as text.
  At most 32 MB of output wait for a slow window; what comes after that is left out, and the window says so.

What remains:

- **Never type an administrator password into a shell that runs as the user** (`sudo`, `runas`): programs of that user, such as
  a changed profile script, can read it. For full rights use **Open with full rights** in Tether's window.
- Who holds a SYSTEM shell controls the computer: also Tether, its stored access list and later records there. The record of the
  start is on the relay by then, if one was reachable.
- **The keyboard switch and a session without a proven key.** Where the access list lets everybody in as before, a changed
  viewer can keep its key back in the normal session and prove it only for the terminal, under another number. To the host
  these are two people: switching the keyboard off in the session neither closes that terminal nor makes a new one ask. The
  terminal still needs the right, the policy and the password or Accept, and has a card of its own with End session.
- A program that detaches itself from the shell can outlive it, as at the keyboard.
- The user's own programs can change what a shell under that account does or shows, and a hostile computer can show the
  technician a false password prompt.
- An administrator of the computer can switch the policy on locally; that gives no person the right.
- Without this right a technician with keyboard control can still open a command prompt on the visible screen.

### Tether Manage as a service (0.8.0)

Optional; installation and accounts: [docs/manage-service.md](docs/manage-service.md).

`tether-manage-server` offers part of Tether Manage in the browser, to several people, from an own
small Linux server. It signs and publishes nothing and has no vault: a policy, team document or
release from it is a proposal that a key holder signs on a PC. Its command list is in
`apps/manage/src-tauri/src/service.rs`; anything else is `404`.

- **People.** An administrator of the server makes an account and hands over a link (one use, 24
  hours). The person sets a password (14 characters or more) and an authenticator. The account's
  Ed25519 key is made then and sealed together with the authenticator's secret (argon2id, 64 MiB;
  XChaCha20-Poly1305) under that password: the server's disk alone gives no key, but lets somebody
  try passwords. The key can do nothing until a key holder has compared its fingerprint and put it
  into the signed team document with Tether Manage roles. Every relay that answers must name the same
  person and roles, and none may refuse. Each code works once; five tries a minute per account, twenty per address; every
  refusal of a name, password or code reads the same.
- **One process per person.** Only it holds the opened key. It gets the password over a pipe, may
  allocate 256 MiB, and shuts itself in with Landlock: it can open that person's folder, read the
  service's log and the system's files, and start no program. A seccomp filter keeps it from copying itself, so
  that nothing with the key is left when the front ends it, and it has a limit of threads. It asks the relays again every 50
  seconds and after each refused request, and ends when the entry is gone, or after ten minutes
  without any relay's answer. That needs Linux 6.2: before it Landlock does not cover emptying
  a file, so a worker taken over could empty the log or somebody else's files, though not read or
  write them; every page then says so, as it does without any Landlock. Before Linux 6.12 such a
  worker can also end the service's other processes. From Linux 6.7 it can connect only to the TCP ports
  of the relays and the proxy, and to 53.
- **The front trusts no worker.** Name, account and key in the log are fixed at the sign-in. A
  worker that sends a line over 32 MB or takes none for 30 seconds is ended, and with the last session
  of a person their worker always. One person has at most eight requests at once and 300 recorded changes, exports
  and opened support files in an hour; refused sign-ins of one address are recorded one by one up to 20 an hour, then counted.
  Of a worker's answers the log takes the results, names of configured relays and, when it ends a session
  itself, its reason (at most 500 characters, in its own words).
  Limit: a worker that was taken over can talk to the service as the web server in front does. Browser
  addresses in the log and the limits per address hold only while none is.
- **Browser.** The session is a random token in a `__Host-` cookie (`Secure`, `HttpOnly`,
  `SameSite=Strict`), kept only as its hash: 15 minutes without use, 10 hours at most. Requests need
  the service's own `Host` and `Origin` and JSON. The service speaks plain HTTP on `127.0.0.1`
  behind a web server with TLS, and refuses requests from anywhere but there and `TRUSTED_PROXY`. Its
  pages load only the service's own files (no inline script or style), ask no other host and cannot be framed.
- **Its log** (`audit/<day>.jsonl`) has the form of the team audit log, but the service *fails
  closed*: a change is on the disk before it is sent, and is refused, like a sign-in, when it cannot
  be written; reading goes on with a warning. Notes, documents, passwords, codes and names of
  unknown accounts are not in it. At each sign-in, at the end of a session and every hour somebody is signed in,
  the log's head goes to the relays, signed with the log's own key. `audit-check` compares a copy of the log with these
  heads: a line before a kept head cannot be changed unnoticed, lines after the newest one can. Days that
  are missing though the service would still keep them are a fault too. The result of a change
  is what the relays said: `207` with the relays in `failed` when only some took it.
- **Network.** It listens on 127.0.0.1. The web server in front lets in only the networks in `MANAGE_ALLOW`, for which the
  installer has no default; opening the page to everybody needs `MANAGE_ALLOW=all` and gives a warning on each run. With an own web
  server that limit is the administrator's task.
- **The server.** Its own system user without any capability, `0700` data, a read-only system, a system call filter, no core dumps, a
  memory limit and nothing of it in the swap (`server/manage/tether-manage.service`). `manage.env` is readable by root only, the TLS key by root
  and the web server.

Whoever has root on that server, or runs code as the service's user, acts as the people signed in
at that time, within their roles, and can record passwords as they are typed. They get no signing key, and what they propose still
needs a key holder's signature. Keep the service on the office network or a VPN.

### Device status (health reports)

A monitoring agent on a machine can report its health to the relay ([docs/health.md](docs/health.md),
[docs/api.md](docs/api.md#device-status-health-reports)). It adds two kinds of caller to the relay:
devices that sign with their own key, and members that read what the devices posted. The relay
side runs nothing on a device and opens no port on it. On Windows, Tether on the device can
install, update and remove the agent itself when its signed policy or a technician in a session
asks for it ([Installing the agent through Tether](#installing-the-agent-through-tether) below);
that runs only the organisation's signed agent and opens no port either.

- **Device keys are pinned.** A device generates an Ed25519 key and enrols with an admin-signed
  token, the request signed with that key: enrolling needs a valid token **and** the private key of
  the key being pinned (without the signature: `401 enrolment needs the device's signature`). The
  relay pins the key to the device's uuid in `status/keys.jsonl`. Every enrolment, report and removal is signed (`Tether-Sig: device-v1`, message prefix
  `tether-device-v1`) over the relay's host name, the method, the path, the time, a nonce and the
  body hash, so a captured request is worth nothing at another relay and cannot be replayed
  (±300 s, nonces kept 601 s in memory, `seq` must increase on every post). A device key never
  passes as an admin or member key, and an admin or member signature never passes on a device
  route (separate prefix and header version, tested both ways). A second key for a pinned uuid or
  Tether ID is refused (`409`). Only an admin-signed `DELETE /api/admin/status/<uuid>`, a
  member-signed `DELETE /api/team/status/<uuid>` from a member with `write`, or the device's own
  signed `DELETE /api/status` releases a pin; the journal names who did it.
- **Tether IDs are verified, not claimed.** A device's Tether ID, the only thing that puts its
  health on a host row in the technician app, is set in three ways only: a **Tether proof** with a
  grant (next point), or the admin issued the token
  for that Tether ID (`tether_id` in the signed token; it enrols one device per relay, a second uuid gets
  `409 token already used` there, and a request naming another ID `409 token is issued for another
  id`; only its first use links, so it cannot undo a member's Unlink), or a roster member with `write` confirmed the device's claim
  (`POST /api/team/status/<uuid>/link`, after one explicit confirmation in the app; the pin records
  the member's name and the time). A Tether ID the device names with any other token is kept as
  `claimed_id`, shown as a claim on a row of its own, and never joins a host row by itself. A
  report can neither set nor change a Tether ID. A member's Unlink also dismisses the
  claim (`no_claim`) until a member allows a new one; the same key under another uuid, with the
  dismissed pin still there or after the device dropped it itself, comes back with `no_claim`
  and claims nothing (the relay remembers dismissed keys). The boundary: a
  holder of a valid enrolment token not issued for an ID can always enrol a *new* device (new
  key) that claims any Tether ID. A claim joins nothing and is fixed for that device until a
  technician acts; to stop claim rows from an unwanted source, revoke the token and remove its
  devices (`monitor-publish devices --token <id>`, `remove`). The app refuses to link a claim to
  a host that already has a linked health agent, so a confirmed impostor cannot hide that host's
  health behind a link conflict. Pin records from before verified IDs are
  read with their Tether ID as a claim. **Single use is per relay:** each relay records a
  token's use itself, so a copy of a token issued for one ID can link a second device on a relay
  the first device has not enrolled on; the technician app then shows a link conflict and joins
  neither device to the host. Give such tokens only to that machine and keep them short-lived.
  **What this does not prove:** a bound token and a member's confirmation are the word of
  a trusted person (the admin who issued the token, the technician who confirmed), not a
  cryptographic proof by Tether on that machine. A technician who confirms the claim of the wrong
  agent shows that agent's reports on the wrong host until someone unlinks it.
- **The Tether proof replaces that word for agents Tether installs.** Tether on the machine signs
  `"tether-agent-link-v1\n<tether_id>\n<uuid>\n<pubkey>"` (the agent's uuid and key) with its own
  identity key, the key hbbs holds for that Tether ID; the agent sends it with a grant in its
  enrolment, which it signs with its own key as every enrolment. Each relay asks its hbbs for the
  ID's key (`GET /peer-pk/<id>`, outside the state lock, answered only to loopback and
  `PEER_LOOKUP_FROM`) and verifies the proof strictly (`verify_agent_link`; weak keys and
  non-canonical signatures refused); only then is the pin linked, with `linked_proof`. A proof for
  another uuid, agent key or ID does not verify, and it is usable only with a request the named
  agent key signed, so a copied proof gives nothing to another agent. It does not move an existing
  link: another uuid holding the ID gets `409 tether_id is enrolled with another key`, and a
  member's Unlink (`no_claim`, a dismissed key) holds against it. When no hbbs answers, `503 tether
  proof unavailable`: never linked without the proof. Wrong proofs and unknown IDs count against the
  IP's enrolment limit. **What the proof rests on:** hbbs's record of the ID's key. Whoever can
  replace that key at hbbs (W8, while its relay runs `HOST_KEYS=count`: a registration with the ID's machine uuid from the same IP, the uuid
  is not secret) can produce a valid proof for that ID on a relay where no agent is linked to it yet,
  and so show a rogue agent's reports on that host's row, until the real host registers its key again;
  no code runs anywhere through it. A compromised hbbs or tether-api, or whoever controls the path
  of `HBBS_PEER_URL` (plain HTTP), can make any proof pass on that relay with the same result.
- **The grant is public by design.** A grant is an enrolment token with `tether_proof` (never with a
  `tether_id`), made by Tether Manage for one policy layer (365 days, optional customer) and carried
  in the signed policy, which `GET /api/policy` serves to anyone. Alone it is worth nothing: without
  a valid proof the relay answers `400 tether proof required` or `401 tether proof does not match`.
  With it, a holder can enrol agents only for Tether IDs whose identity key it controls; since hbbs
  accepts new IDs freely, someone who registers many IDs can enrol many agents for them, up to 30 new
  pins a minute per IP and `STATUS_MAX_DEVICES`, the same exposure as a leaked unbound token. Remedy:
  **Revoke** in Tether Manage (or `monitor-publish revoke`), remove the devices (`monitor-publish
  devices --token <grant id>`, `remove`), renew. A relay without the relay update of release 0.7.0 refuses grants (fails closed).
- **What a token holder can do.** Enrol devices until the token expires or is revoked: any uuid
  that is not pinned yet, up to 30 new pins per minute per IP and `STATUS_MAX_DEVICES` in total;
  with a token issued for a Tether ID, one device with that ID. A token is valid 1 to 30 days and
  can be **revoked** before that (`POST /api/admin/status/revoke`, `monitor-publish revoke`):
  the relay then answers `401 token revoked`. Revoking does not remove the devices that enrolled
  with it already; `monitor-publish devices --token <id>` lists them and `remove` removes them.
  Issue tokens for as short as the rollout takes and treat them like a password. A holder can
  fill the device cap, which makes `507` for devices that enrol later, and can make devices that
  claim any Tether ID; a claim shows only as a claim until a member confirms it. With a token that
  names a customer, every device it enrols is under that token's customer.
- **The customer reference is a grouping, not a boundary.** An admin-signed token may name a
  customer (`customer`, 1 to 32 characters `[A-Za-z0-9._-]`); the relay sets it on the pin of the
  device that enrols with it. A device cannot name or change it: neither the enrolment request nor
  a report has the field, and a request with it is refused (`400`). A token holder can enrol new
  devices, with new keys of their own, under the token's customer. Every enrolment is signed with
  the private key of the key it pins (`Tether-Sig: device-v1`, as for a status post), so an
  existing device's pin, link and customer cannot be taken or changed without that device's key:
  the same device enrolling again with a token that names another customer (or any customer, when
  it had none) gets it (journal: `status: customer of <uuid> set to <customer> by token <id>`; the
  pin keeps the token it first enrolled with), and knowing a device's uuid and public key is not
  enough to create a pin for it either, also where a relay has none (removed, dropped after 180
  days without a report, or never enrolled there). With a plain roster every member sees every device whatever its customer; with a signed team
  document the relay limits each member to its `customers` ([Team access](#team-access)). The
  customer limits what staff see, not who can enrol: organisations that must not share relays,
  operators or admin keys need separate deployments ([docs/several-organisations.md](docs/several-organisations.md)).
- **What a token holder cannot do.** Read any report, summary or history (those routes need a
  roster member's key). Replace or change an existing pin (its customer included, above), post as another device, remove a pin,
  link a Tether ID, set or change the Tether ID of a pinned device (a report cannot), sign an
  admin or member request, or reach anything outside the status routes. A device key holder can post, and remove
  the pin of, that device only. A device's reports can therefore be forged by whoever controls
  that machine (as for any agent); they are shown as what the device said, never as a fact the
  relay checked.
- **Report content is untrusted.** The relay never parses the report's `body`: it checks that it
  is a JSON object in valid UTF-8, stores it byte for byte (64 KiB at most) and returns it as it
  is. The technician app shows every text from a report as plain text, shortened to fit. Nothing a
  report says changes a device, a policy or an access decision.
- **Who can read reports.** The relay operator, who can read `status/`, and the team members:
  with a signed team document those whose `customers` cover the device, with a plain roster every
  member (no `write` or `audit` flag needed; linking, unlinking and removing a device need
  `write`, refused with `403` otherwise). Every read is recorded in the team audit log. Reports are readable on the relay, not
  end-to-end encrypted: machine name, installed product names and versions, check titles, values
  and hints ([PRIVACY.md](PRIVACY.md)). An unauthenticated caller can tell whether a uuid is
  enrolled (`401 unknown device` against `401 signature does not match`); uuids are not secrets.
- **Limits** (all before the signature check and the parser, so the cheap path stays cheap):
  64 KiB per post, one accepted post per uuid per 60 s, 10 correctly signed but refused posts per
  uuid per minute, 60 failed signatures or unknown uuids per minute per IP (IPv6: per /64), 30
  enrolment attempts of a new key per minute per IP (counted when they arrive, before hbbs is asked;
  a refused one keeps no nonce). A forged post that names a device's uuid is not
  counted against that device. The relay paces devices with `next` (`STATUS_TARGET_RPS`) and
  `STATUS=off` turns every status route into `503` at once, before any body is read.
- **Fail closed.** When `status/keys.jsonl` or `status/revoked.json` cannot be read (anything but
  a last line of `keys.jsonl` cut short by a crash), the status routes answer
  `503 status store unavailable` and nothing under `status/` is written: an empty pin list would
  hand every uuid to the next token holder, an empty revocation list would make revoked tokens
  valid again. Sessions, policy and
  updates are not affected. Recovery: restore or repair the file and restart tether-api
  ([docs/health.md](docs/health.md#the-locked-state)).
- **The monitor release index** is signed like the Tether one and refused in the other direction:
  `monitor.json` takes only the apps `monitor` and `monitor-packs`, `releases.json` only Tether's,
  so the agent's files can never be offered as a Tether update. The agent verifies the
  index, the size, the SHA-256 and the minisign signature of each artifact before installing, and
  so does Tether when it installs the agent (below).

### Installing the agent through Tether

**Off in the normal builds.** This chapter applies only to apps compiled with `TETHER_HEALTH_AGENT=1`
([docs/health.md](docs/health.md#the-build-switch)). In every other build the service's manager
does nothing, the core has no handler for the session message (it answers `not-supported`), and no
policy, setting, command line or remote message changes that.

From 0.7.0, on Windows, the policy features `health.agent` and `health.enrol-grant`
([docs/health.md](docs/health.md#installing-the-agent-through-tether)) let Tether install, upgrade
and remove the monitoring agent. Code: `apps/desktop/src-tauri/src/agent.rs` (the service's
manager), `agent_elevated.rs` (the path through the elevation prompt, shared with TetherQS), the
session message in `vendor/rustdesk/src/tauri_ui/agent.rs`. None of it has been run on a real
machine yet; the statements below are from the code and its tests.

- **What Tether will run, and from where.** Only the bytes of the `monitor/windows-x86_64` entry of
  an admin-signed, **unexpired**, not halted `monitor.json` at or above the machine's serial floor
  for that channel, whose file is named `tether-monitor-<version>.exe` and verifies for size,
  SHA-256, minisign signature with the compiled-in updater key (`TETHER_UPDATER_PUB_KEY`) and the
  signed trusted comment (file and version). Tether's service downloads it into
  `%ProgramData%\Tether\health-agent\` (only SYSTEM and Administrators can write; a folder a user
  created first, one with another owner or a junction is refused), always under the fixed name
  `health-agent.exe`, opens it with a handle that denies writing and deleting, verifies it again
  through that handle and runs it while holding the handle, so the bytes verified are the bytes
  executed. The only other program it runs is the installed agent in `%ProgramFiles%\Tether Monitor`
  (found through the known-folder API, not the environment). Every argument list is a constant
  (`identity`, `install --from-tether -`, `enrol --from-tether -`, `upgrade`, `uninstall
  --by-tether`, `uninstall`, `--version`); the grant and the proof go only over standard input and
  are never stored or logged. Nothing from the network or the session reaches a command line.
- **Who can cause an install on which machine, and what each needs.**

  | Who | Can | Needs |
  | --- | --- | --- |
  | Holder of the admin key (Tether Manage) | Install or remove by policy | Every machine whose resolved policy says `install` or `remove` (profile or group; a group reaches Tether's service only after a user opened Tether there) and that has Tether's service. No prompt is ever started by policy alone |
  | Technician in a session | Install or remove on that machine | An approved remote-control session with control on (the viewer's app disables the menu without the `agent` permission; the remote computer checks control and its own policy `on-request` or `install`; `remove` allows only removal). Without Tether's service also the person at the computer's yes and an approved Windows prompt |
  | The person at the computer | Install through the card (Tether without its service, policy `install`), remove in *Settings › Apps*, refuse for good by machine policy | Administrator rights, or an administrator's name and password, for the Windows prompt |
  | The computer's own administrator | `{"health.agent":{"state":"locked","value":"manual"}}` in `HKLM\SOFTWARE\Policies\Tether` `PolicyJson` (GPO) | Blocks policy installs and every session request on that machine, also on the prompt path and in TetherQS |
  | Anyone else, a team member without a session | Nothing on the machine | — |

  A removal on the computer (*Settings › Apps*, the agent's uninstall) or by a technician sticks:
  Tether never installs the agent again by policy; only a technician's install in a session, after
  a warning that names the date, does. Agents installed by hand are touched only by `remove` and a
  technician's removal. Tether records the `identity` (uuid, public key) of the agent it installs
  and compares it before it enrols, upgrades or removes by policy: an agent another program put in
  its place (another organisation's Tether on the same PC) is treated as installed by hand and left
  alone; only a technician's explicit removal still reaches it. The agent slot is one per PC and
  shared ([several-organisations.md](docs/several-organisations.md#limits)).
- **The session message** (`Misc` 1001 request, 1002 answer) carries only `status`, `install` or
  `remove`, and the answer only state, version, who, a cleaned detail line and a time. The host
  takes it only on a logged-in remote-control connection whose keyboard control is on, one request
  at a time, an install or remove at most every 10 s per connection, and runs one action at a time.
  Each install or remove it acted on goes to the session audit log (`alarm`, type 30, action and
  result only); the connection window shows the person at the computer a line about it. On the
  service path the session needs no administrator: the organisation's signed agent becomes a
  LocalSystem service and reports system data and, where collected, the software list to the
  organisation's relays. That is the new power a session gets, bounded by policy and visible.
- **Without Tether's service** (an installed Tether without unattended access, TetherQS) nothing runs
  elevated except the agent itself, started with the Windows elevation prompt (`runas`) as
  `health-agent.exe install --from-tether pipe:<name>` from the user's
  `%LOCALAPPDATA%\<app>\health-agent\` after the same verification, or the installed
  `tether-monitor.exe uninstall --by-tether` (only when the agent's service runs exactly that file
  and its version is 0.2.0 or later). The elevated agent copies itself into `%ProgramFiles%\Tether
  Monitor`, receives the raw signed `monitor.json` over a named pipe (128 random bits in the name,
  access for this user and Administrators, one instance, the client's process must be the one
  started), and verifies its own copy against it before it creates the service. **The boundary is
  the Windows elevation prompt** on the secure desktop, which a session cannot see or operate. The
  question Tether shows first ("Install the health monitoring program?", the name the technician
  gave marked as not verified, what it sends and to which relays) is **not** a boundary: a remote
  session cannot click it directly (`own_ui_guard`), but whoever controls the desktop
  can operate it through the On-Screen Keyboard or a program run as the user (W18). Therefore, where
  Windows would not ask (Tether running elevated, UAC off, administrators elevated without a prompt,
  TetherQS running elevated or with its elevated service), a session-triggered install or removal is
  refused before anything is shown; only the person at the computer can start it there. A no holds
  the session off for 10 minutes. TetherQS also refuses when `customer.elevate` is off.
- **A compromised relay** (tether-api, Caddy, a CDN) **can:** withhold the policy, the index or the
  files (no installs, no upgrades); serve an older signed policy or index that is still unexpired and
  not below the machine's serial floor, within its validity (an index expires 30 days after its
  last signing; an expired one is refused for installs and upgrades); refuse or accept enrolments falsely, link
  or unlink devices in its own store and show false health; with control of its hbbs lookup, link an
  attacker's agent to any host row on that relay that has no agent yet. **It cannot:** make Tether
  install or remove anything where the signed policy does not say so; get any bytes run that are not
  an entry of an admin-signed index signed with the updater key; swap the artifact; start an
  elevation prompt (only a person or a session does); forge or replay the session message (end to
  end in the session); learn the agent's key. No code runs anywhere through a false link.
- **A process running as the same user can:** read that user's or TetherQS's identity key and sign
  proofs for that ID (nothing new: it holds that ID's key); replace the staged file before Tether locks
  it (the check through the lock then fails and nothing starts) or, by renaming the folder, put
  another program where the prompt starts it (Tether then sees a different image and sends it
  nothing; that program gets administrator rights only if the person approves a prompt that shows
  its other or missing publisher, the same exposure as any program that asks for elevation);
  connect to the pipe first or hand the agent a wrong proof (the install fails); lower its own
  per-user index cache and floor (the elevated agent checks its own floor; on a first install, or
  after an uninstall, it has no floor yet, so then an older admin-signed index that has not expired
  is accepted); show an elevation prompt of its own at any time, which this path adds nothing to.
  It cannot change the protected copy or
  the service, get administrator rights without someone approving the prompt, or link an agent to
  another machine's ID. With Tether's service, a local process that can write core options over the
  service's IPC can choose which signed policy group applies to the service ([Known
  limits](#known-limits)), and so,
  where a group says `install` or `remove`, cause the signed agent's install or removal.
- **Tether's own files** (state `health-agent.json`, the download folder, the floor) are SYSTEM and
  Administrators only; files a user planted there are ignored and replaced. A local administrator
  can change them, which is their right on their own machine anyway. A standard user who created
  `%ProgramData%\Tether` before the service did blocks the feature on that machine.
- **Residual risks, plainly.** Nothing of this has been run on a real Windows machine yet. A session
  on a machine with Tether's service can install a LocalSystem service (the signed agent) without
  the signed-in user being an administrator. The link rests on hbbs's key record (W8). The grant is
  public, so registered-but-fake IDs can fill the device cap until it is revoked. The pre-dialog can
  be operated by whoever controls the desktop; the Windows prompt is what protects. The prompt
  path's 10-minute hold after a no lives in memory and resets when Tether restarts.

### The software list

With `STATUS_SBOM=on` a device can also upload a list of its installed software
([docs/health.md](docs/health.md#the-software-list), [docs/api.md](docs/api.md#put-apistatussbom-device-signed)).
It is off by default; while off, its three routes answer `404`. `STATUS=off` wins over it.

- **Who can read it.** The relay operator, who can read `status/`, and team members with the
  `sbom` permission of the signed team document within their customers (with a plain roster every
  member). It is not end-to-end encrypted. It
  names the installed programs with their versions and publishers and the machine's hardware
  identity, which is more than a report holds ([PRIVACY.md](PRIVACY.md)). A device key and a
  member key do not pass on each other's routes, as for reports.
- **What an enrolled device can do.** Store one document of its own choosing: a JSON object of at
  most `STATUS_SBOM_MAX_KB` (512 KiB), one accepted upload per hour, in place of its earlier one.
  The relay checks only that it is a JSON object and stores it byte for byte, so junk, a document
  that is not CycloneDX, and one nested very deeply are all stored (with the software search on it
  also reads three fields of it, below). Whatever reads a list (the
  technician app, scripts, the bridge) must treat it as untrusted text and survive that. Nothing
  in a list is run or changes a policy or an access decision. A device can be made to look like it
  has software it has not, as with a report.
- **What a hostile enrolled device can not do.** Store more than that one document, or touch
  another device's list: the key is pinned per uuid, and a signature for another uuid, an unsigned
  request or a replayed one is refused with `401`.
- **Limits, in the order of work.** `STATUS=off`, the switch, `Content-Length` required (`411`) and
  at most `STATUS_SBOM_MAX_KB` (`413`), a locked store, all before the body is read; the header,
  the per-IP limit of 60 failed requests a minute and the key lookup (a uuid that is not enrolled
  here is `401` and counts as a failure for the IP); one accepted upload per uuid per hour; a
  global budget `STATUS_SBOM_RPS` (default 2 per second, all devices) checked for a free slot; only
  then the body, read for exactly the declared bytes; then the signature, the budget slot taken,
  and the JSON-object check. The hash, the
  signature check and the write happen outside the state lock. No file is written for a refused
  request.
- **Who can use up the global budget.** A request takes a slot only after its signature verified
  (before that it is only checked that one is free): a head without a body, a body that does not
  arrive and a forged signature hold none, also while the body is still arriving, and count as a
  failure for the sender's IP. A device with a valid key can use its one upload per hour,
  and one that is refused after a valid signature (`400 not a JSON object`, `507 sbom store full`)
  uses that hour too, so one device key cannot keep the budget used up with refused uploads.
  Someone who only knows the uuid of an enrolled device (uuids are not secrets) cannot take a
  slot; 60 refused attempts a minute from one IP get that IP `429 too many failed requests`. What
  remains: a holder of an enrolment token
  can enrol many devices and use the budget with real uploads of their own (revoke the token and
  remove its devices). Nothing else on the relay is affected.
- **The per-IP counter is shared.** The 60 failed requests a minute per address (IPv6: per /64)
  are the same counter that every device-signed status route uses, so an address that trips it
  (failed signatures, unknown uuids, bodies that do not arrive) is refused for every status post,
  removal and upload for the rest of the minute. A site behind one address needs sixty failed
  requests in a minute to be affected; a source that can forge such requests can silence the
  health reports of a site behind a shared address for as long as it keeps sending them.
- **Disk.** `STATUS_SBOM_MAX_TOTAL_MB` (2 048 MiB) limits the sum of all stored lists. A holder of
  an enrolment token can enrol devices (up to `STATUS_MAX_DEVICES`) and fill that sum with junk
  lists of 512 KiB; uploads that would exceed it then get `507`, while devices that already have a
  list can still replace it with one that is not larger. Revoking the token and removing its
  devices (`monitor-publish devices --token <id>`, `remove`) gives the room back.
- **Lifetime.** The file is removed with the pin: the device's own removal, an administrator's or
  a member's, and the 180 days without a report. Unlinking and dismissing a claim keep it.

**Software search** (`STATUS_SOFTWARE_SEARCH=on`, off by default;
[docs/health.md](docs/health.md#software-search),
[docs/api.md](docs/api.md#get-apiteamstatussoftwareqtextvversion-prefix-member-signed)). With it
on, the relay reads part of each list:

- **Extraction, bounded.** When a list is stored (and by the start-up and hourly scan for lists
  stored before), the relay parses it once from the uploaded bytes, outside the state lock, and
  writes a sidecar `status/<uuid>.sw` as it parses: only the top-level `components`, and of each
  only `name`, `version` and `publisher` as text; every other value is skipped without being kept
  (nested `components`, `metadata`, hardware properties, hashes, `purl` are never read).
  serde_json's nesting limit (128) applies; fields are cut to 128, 64 and 128 bytes on a character
  boundary with control, direction and zero-width characters removed; at most 5 000 programs. A
  document that cannot be read this way, or one cut at 5 000, gets a marker line, and a search
  counts such a host as `pending`, never as "does not have it". Measured: a realistic 511 KiB list
  added no peak memory; a 511 KiB document of one escaped string added about 508 KiB for the
  moment of parsing.
- **What a hostile enrolled device can do.** Make its own host match any search, as it can make
  its list show anything today. It cannot change another device's sidecar, and nothing in a
  sidecar is run. The device uuid `software` is refused at enrolment, since the search route has
  that path.
- **Who can search.** Members with the `sbom` permission of the signed team document, only over
  the devices of their customers: a device outside them is not read and counts nowhere in the
  answer (not in the hosts, `more` or `pending`), and the cache is kept per scope, so members of
  different customers never share an answer. The switch needs a signed team document in force when
  tether-api starts, and each search checks again that one is in force (else it answers as
  switched off); with a plain roster there is no search.
- **Audit.** Every search that passed the member signature, refused ones included, is one
  `search` record in the team audit log with the term and version as asked; an answered one also
  with the number of hosts found, never which ones.
- **Load (DoS) limits.** One search at a time for the whole relay (another gets `429 busy`,
  `Retry-After: 5`; it does not count against the member), 6 searches a minute per member key
  (`429 too many searches`), answers cached 60 s per scope, term and version (at most 2 MiB of
  answers), at most 2 000 hosts per answer, a time budget of 10 s (then `"partial": true`, not
  cached). The search holds no lock: it copies the devices out 1 000 at a time and reads the
  sidecars one at a time. A member key can therefore keep at most the one search thread busy,
  but that is enough to keep other members' searches waiting (`429 busy`; the desktop retries
  3 times, then says so). Measured at 20 000 lists of 200 programs under `MemoryMax=64M` with one
  search every 10 s: a search takes 2.1 to 4.3 s, and heartbeat p99 rose from 1.2 to 3.3 ms, which
  FAILED the load tool's own latency criteria for heartbeats and policy ([docs/scaling.md](docs/scaling.md#tether-api)).
  Not tested with real technicians on a real relay.

## Least privilege and attack surface

**Blocking the host's mouse and keyboard** (session menu, from 0.8.0) works on a Windows host with the Tether service
only and is off until the PC's owner allows it (Settings, or policy `permission.block-input`). The host tells the viewer whether it is
blocked; the block ends with the connection, when the permission is taken away, when the technician
turns it off and when a second technician connects. Ctrl+Alt+Del always works at the PC. TetherQS never blocks its customer.

**TetherQS and start with Windows:** none, except one entry in the user's `RunOnce` list, written as a
restart from the session begins and only if the customer switched that on for this session
([docs/quick-support.md](docs/quick-support.md#after-a-restart)). It restores neither a password nor admin access.

Settings below are **forced** for every Tether process (UI, server, service and connection manager)
in both apps. Neither the user nor a remote peer can change them (`security.rs` and `netpolicy.rs`
in `apps/desktop/src-tauri/src` and `apps/quick/src-tauri/src`):

- `allow-remote-config-modification = N`: set as a precaution. No code in this build reads the
  option, and the build has no remote path that changes a host's settings.
- `enable-camera = N`, `enable-tunnel = N`: no camera view and no TCP tunnel on any Tether host. The policy feature
  `permission.tunnel` only concerns hosts before 0.8.0.
- `enable-terminal`: always `N` in TetherQS. In Tether `N` too, except in the unattended host's own process (the Windows
  service, the Mac's launchd agent) while policy `permission.terminal` is on ([Terminal](#terminal-10)). No setting and no
  `--option` changes it.
- `enable-lan-discovery = N`: the device is not discoverable on the local network.
- `enable-check-update = N`, `allow-auto-update = N`: no requests to third-party update servers.
- `allow-insecure-tls-fallback = N`: HTTPS never downgrades.
- `direct-server`: the direct listener (TCP 21118, LAN lookup answer on UDP 21119) runs only with
  policy `network.direct = auto` **and** where it raises no firewall prompt (Windows inbound rule
  `Tether` from the installer, limited to the local subnet; `Tether QS` created by an admin; macOS
  application firewall off). It accepts only the same end-to-end key exchange as the relay (the
  host proves the key the rendezvous server signed for its ID; an unencrypted handshake is
  refused) and the same password / Accept / permission checks. The LAN lookup answer carries the
  ID and port only (no host or user names).
- `enable-remote-printer = N`: no virtual printer driver.
- `enable-privacy-mode = N`: no blank screen on the host. What the core has for it needs a driver or a
  DLL that Tether does not ship.
- `allow-auto-record-incoming/outgoing = N`: nothing is written to disk without an explicit action.
  The outgoing one is forced in the local settings map, where the core reads it
  (`security.rs::ENFORCED_LOCAL`).

Permissions sent through a rendezvous server or relay (`control_permissions`, `controlled_context`)
are ignored (0.6.4): only the local `enable-*` options and the policy count.

Switching **Transfer files** off ends that connection's running transfers in both apps; the host then
refuses file actions (with an error) and incoming file data. With **Use clipboard** off the host
ignores the files the other side copies. Clipboard requests from the other side are answered for
copied files only, and only while file transfer is allowed.

## Tether's own windows are for the local user only (0.5.6)

A technician controls the host's mouse and keyboard, so without a guard they could click in the
host's own Tether windows: grant themselves permissions on the session card, approve a consent
prompt (recording, admin access), or change settings. The host therefore filters every remote
event right before it is injected (`vendor/rustdesk/src/server/own_ui_guard.rs`, called from
`input_service.rs`, so it also covers the elevated portable service of TetherQS). Always on, no
setting, for every host (installed Tether with the service, TetherQS elevated or not). Local,
physical input never passes through it.

- **Mouse:** a button press or wheel over a window of a Tether process is dropped, together with
  the matching release (so no drag starts there). Windows: `WindowFromPoint` → `GetAncestor
  (GA_ROOTOWNER)` → owning process (WebView2 popups: the `msedgewebview2.exe` started by a Tether
  process). macOS: the frontmost on-screen window under the pointer (`CGWindowListCopyWindowInfo`),
  skipping the Dock's window: it covers the whole screen above all normal windows. So a click on
  the Dock itself where a Tether window lies underneath is dropped too.
  Pointer moves pass, so the pointer can still travel across.
- **Keyboard:** while a Tether window is in the foreground, keys are dropped except what is needed
  to leave it: modifier keys on their own, Alt+Tab, Win+Tab / Cmd+Tab, Ctrl+Alt+Del, lock screen.
  Enter, Space, Esc, letters, typed text (`seq`, paste as keystrokes), Alt+F4 and Cmd+Q never
  reach a Tether window. The foreground is checked per event. Windows: a lone Alt press (Alt
  pressed and released with nothing passed in between, e.g. Alt+F4 with F4 dropped) would put the
  window into keyboard menu mode and stall its page, so right before that Alt release the host
  injects the unassigned key VK 0xE8 (AutoHotkey's "menu mask"); the window sees a key between
  Alt down and up and stays out of menu mode. Alt+Tab, a lone Alt on other windows and
  Ctrl+Alt+Del behave as before.
- **Tether process** = the same executable as the host process, or any executable whose name
  starts with `tether` (TetherQS next to an installed Tether, Tether Manage). Looked up per PID,
  cached for 2 seconds.
- **Touch zoom** (Ctrl+wheel) over a Tether window is dropped.
- **File transfer** refuses to list, read, write, rename or delete Tether's configuration (this
  process's real config folder, every user's `AppData\Roaming\Tether*`, the copy under
  `ServiceProfiles\LocalService`; macOS `Library/Preferences/app.tether.*`) and its installation
  (the install folder, the `.app` bundle, or a portable TetherQS exe itself). A folder **above**
  the configuration (AppData, a user profile, the drive) can be browsed, but not downloaded as a
  whole, renamed or removed; a folder above the installation cannot be renamed or removed. Paths
  are resolved (`..`, links, short names) before the check (`is_protected_path`,
  `holds_protected`). This computer's own administrative shares (`\\localhost\C$\…`, by its name
  or any of its addresses) are checked as the drive they are; any other path that reaches this
  computer through one of its own shares or a device path cannot be checked and is refused for
  every file action (`by_drive`).
- The technician sees "The Tether window on the remote computer can only be used by the person at
  that computer." (at most every 5 s; older viewers ignore it).

What this does **not** stop (the technician still controls the computer as its user):

- Starting programs (Start menu, Win+R) and using them: a command prompt can run
  `tether.exe --set-password` / `--config` / `--option` only as an administrator of an installed
  Tether (`cli.rs` and `core_main` check it); a technician who already has admin rights (UAC approved, or the
  user is an admin) can change Tether like any other software. Programs running as the user can
  also talk to Tether's local IPC the way its own windows do.
- A junction inside an allowed folder that points into Tether's configuration is followed by a
  recursive download of that folder.
- File transfer outside the protected folders is full access by design. A terminal has a right
  of its own ([Terminal](#terminal-10)).
- Windows Mouse Keys: with it on, a key press becomes a click at the pointer, also while another
  window is in front, so it can click a Tether window the pointer rests on (W18).
- The Windows On-Screen Keyboard: clicks on its window type into a Tether window that has the
  focus (W18).
- A drag started outside a Tether window may be released over one (the release is not dropped, so
  no button gets stuck); Tether's windows do not act on drops.
- Windows that are not Tether's but change Tether (e.g. the Windows Services console, uninstall
  in Settings) are ordinary programs.

Tests: unit tests in `own_ui_guard.rs` (`cargo test --lib --no-default-features --features
tauri,hwcodec,use_dasp own_ui_guard` in `vendor/rustdesk`), VM end-to-end
`apps/desktop/e2e/vm-noremote-e2e.mjs` (remote clicks on every TetherQS permission switch,
Disconnect, Close and the recording consent's Allow; keys while TetherQS is in front; Notepad still
works; Alt+Tab leaves; a lone Alt and Alt+F4 on TetherQS do not stall it).

## The app shell (Tauri)

- Strict CSP: `default-src 'self'`, no remote scripts, `connect-src` limited to Tauri IPC
  (`tauri.conf.json`).
- No shell, filesystem or HTTP plugins. The updater, dialog, deep-link and single-instance plugins
  are registered (`app.rs`) and used from Rust only: the capability file
  (`capabilities/default.json`) grants the webview no plugin command, so it can only call Tether's
  own commands.
- Commands that change the machine's security posture are accepted from the main window only
  (`commands::main_only`): permanent password, 2FA (begin, confirm, disable), `set_option`,
  installing the service, saving the hosts store and the team tags. A session or connection
  window cannot call them.
- What the IPC boundary validates (`commands.rs`):
  - peer IDs match `[A-Za-z0-9_.@:-]{1,64}`;
  - session keys are 32 hex characters;
  - options must be on an allow-list (`security::UI_OPTIONS`), so a compromised webview cannot
    change other core options or 2FA through `set_option`; option values are at most 512 bytes;
  - passwords are at most 128 bytes, chat messages and typed text at most 4096;
  - connection types: `session_start` accepts the same types (`default`, `file-transfer`) and
    runs the same checks as `open_session`, the outgoing-policy check included;
  - `cm_permission` accepts known permission names only and cannot switch on what policy keeps
    off (switching off is always allowed).
- DevTools are not compiled into release builds.
- Keyboard hook (Windows technician app, docs/keyboard.md): a low-level keyboard hook exists only
  while a session window has the focus with "Send system keys" on and no text field active; it is
  removed on focus loss, minimize, close and Ctrl+Alt+Home. Keys are only forwarded to that
  session (as typing in the window would), never stored or logged. Ctrl+Alt+Del cannot be
  captured. `TETHER_DEV_KEYLOG` (host logs received keys instead of typing them) and the other
  `TETHER_DEV_*` test switches exist in debug builds only.
- Session video arrives on a per-window binary channel. One window cannot read another session's
  frames.

## Server hardening

- `hbbs` and `hbbr` run as an unprivileged `tether` user with systemd sandboxing
  (`ProtectSystem=strict`, `ProtectHome`, `NoNewPrivileges`, `PrivateTmp`, a single writable path).
- Tether clients need only TCP 443 (TLS on port 80 as a fallback route): WebSocket over TLS through
  Caddy (`docs/corporate-networks.md`), which forwards `/ws/id` and `/ws/relay` to hbbs/hbbr's
  WebSocket ports 21118/21119 on 127.0.0.1. tether-api listens on 127.0.0.1 only, and so do the
  WebSocket ports 21118/21119 of hbbs and hbbr (`WS_BIND`, default `127.0.0.1`; the Helm chart
  sets `0.0.0.0` for its separate proxy pod). hbbs and hbbr bind 21115-21117 and their health
  endpoints (hbbr 21121, hbbs 21122: `/healthz`, `/readyz`, on hbbs `/pubkey`) on all interfaces.
  The host firewall rules from `install.sh` open 443/tcp, 80/tcp, 21115-21117/tcp and 21116/udp
  (stock RustDesk clients; UDP 21116 is also STUN/TURN for WebRTC), not 21118/21119 and not the
  health ports.
  Port 80: `install.sh` only opens it, on every firewall type; the front end answers it with a
  redirect to https. TLS on port 80, the clients' fallback route, works only on a relay installed with
  `TLS_PORT_80=on` ([docs/deployment.md](docs/deployment.md#port-80)): the same service and
  certificate as on 443.
- Client IPs behind Caddy: hbbs takes the last `X-Forwarded-For` hop, which Caddy sets to the
  peer it saw; Caddy overwrites `X-Real-IP` (read by hbbr) the same way. A client that goes through
  Caddy/nginx cannot choose the IP the brute-force and IP-change checks see. Since 21118/21119
  listen on loopback, a client can no longer reach them directly and send its own IP headers (W5);
  where `WS_BIND` is set to another address, a firewall or network policy must keep clients off
  these ports.
- The front end can be nginx instead of Caddy (`PROXY=nginx`, [docs/proxy-benchmark.md](docs/proxy-benchmark.md)):
  same routes and header rules (`X-Forwarded-For` and `X-Real-IP` overwritten with the peer),
  TLS 1.2/1.3 AEAD only, session tickets off, `/qcache/` reachable only through
  `X-Accel-Redirect`, no access log. nginx and its ACME module come from nginx.org's signed
  repository and are patched by the OS's automatic updates; under SELinux nginx runs confined
  (`httpd_t`, read-only on tether-api's data). Wrong IPs on `/_metrics/*` get 403 instead of a
  closed connection. Basic-auth hashes are bcrypt cost 5 (the passwords are 24 random bytes;
  nginx checks the hash in the worker that also carries the WebSockets).
- A host's signalling path (the connection hbbs sends its punch-hole, relay and ICE messages
  over) is only a connection whose registration hbbs accepted: `RegisterPeer` from the host's IP
  with its key known, or `RegisterPk` passing upstream's UUID/key checks. Naming an ID is not
  enough, and only the current path's heartbeats keep it alive.
- `RegisterPk` (`rendezvous_server.rs::register_pk`): over UDP, where the sender chooses the
  source address, a registered key is never replaced; over TCP/WebSocket another key is accepted for
  the device an administrator allowed (a signed approval that hbbs verifies itself), and, unless
  `HOST_KEYS=enforce` is set, for the same uuid from the same IP, which is counted (W8;
  [docs/encryption.md](docs/encryption.md), section 8). hbbs confirms a registration only when its
  record is stored: after a failed database write it answers `SERVER_ERROR` and keeps the old record. A UDP `RegisterPk` or `RegisterPeer`
  never moves the signalling path or stored address of a host whose TCP/WebSocket connection is
  open (all Tether hosts); for a host registered over UDP it still can (W17). The per-IP limiter table is
  pruned every 3 s and holds at most 50 000 source IPs; when it is full a new IP is refused, and
  a host re-sending its registered key still passes.
- TURN on hbbs's UDP port takes only datagrams from the exact address an allocation sent to in
  the last 5 minutes, never a rendezvous message. Requests that are not authenticated (no valid
  MESSAGE-INTEGRITY, or an expired credential from an address other than its own session's) share
  a budget of 500/s, of which one source address (IPv6: its /64) gets at most 25/s, so one sender
  cannot use it up; many (or forged) addresses together still can, and new sessions then go through
  hbbr. Send indications and ChannelData are accepted only from client addresses that
  authenticated (the 10 000 most recent ones: at the limit the address heard of longest ago goes,
  so a new authenticated client always gets in). At most `TURN_MAX_ALLOCATIONS_PER_IP` (default
  16) allocations per client IP, besides the global `TURN_MAX_ALLOCATIONS`. The nonce table is bounded at 200 000 (patched `turn` 0.10.0 crate in
  `server/patched/turn`; upstream never removed unused nonces)
  ([docs/stun-turn.md](docs/stun-turn.md)).
- tether-api serves up to 32 requests at once with 30 s read/write timeouts and a whole-body
  deadline, reading bodies outside its state lock, so a slow or stalled client holds only its own
  request. A body that averages under 16 KiB/s after 30 s is cut off (`408`). The large uploads it
  streams to disk have separate slots, 4 for releases and 4 for diagnostics (more: `503` +
  `Retry-After`), so heartbeats always keep 23 of the 32 workers, and are refused before their
  body is read when they cannot succeed: no admin keys, no `Tether-Sig` header or its timestamp
  outside ±300 s, an invalid path, no open diagnostics ticket. A release upload names the hash of its
  body, so its signature is verified before it gets a slot; uploads that do not name it (Tether Manage
  up to 0.7.1) share one slot of their own (W16). The session audit log is read once at a time for
  the whole relay, so its answers never add up in memory. A device that signs its heartbeats (0.7.2)
  keeps its row in the device list: heartbeats for its uuid without that signature change nothing
  until the relay has not heard of the device for 7 days. A request that is not POST/PUT and announces a body, and any upgrade request, gets
  `400 unexpected request body` before anything is read; the `503 busy` answer and `/metrics`
  read no body. A refused body is not read on: the socket's read side is shut and
  the connection closed with `Connection: close` (tiny_http, patched in
  `server/api/patched/tiny_http`, used to read the
  rest, and allocated the whole declared `Content-Length` to do so, so one request with a huge one
  ended the process). The patch also gives each accepted connection a 30 s read and write timeout (stalled
  request heads, small bodies, idle keep-alive connections and clients that do not read their answer are dropped), serves a burst of
  connections at once and bounds the request head (a line over 8 KiB, more than 100 headers or
  over 64 KiB in all: `431`, closed; unbounded, a few dozen 1 MB headers had the process
  killed at MemoryMax). Caddy refuses heads over 32 KB (`max_header_size`), nginx lines over
  8 KiB. Reached directly (not through the proxies), 32 stalled POST bodies can
  still hold all workers for up to 30 s; Caddy buffers request bodies up to 600 KiB on `/api/*`,
  `/q/*` and the release-index route, and nginx buffers them except on the two upload routes.
  tether-api closes an idle connection after 30 s, and Caddy and nginx keep idle connections to
  it for 20 s only, so the new proxy configuration goes out together with the new tether-api.
  The nonce of a release upload is remembered for about 70 minutes (other requests: 601 s), so a
  captured upload cannot be replayed as a slow upload that ends after the nonce was forgotten.
  Per-IP limits count an IPv6 client by its /64 and an IPv4 client reported in the mapped form
  (`::ffff:a.b.c.d`) as that IPv4 address. `PUT /api/admin/policy` validates the bundle
  strictly. The release signature (over up to 200 MiB), audit log queries and preparing
  a `/q/` copy run outside the state lock. Device lists and `devices.json` are written from the
  device map without copying it, the lists through a temp file (MemoryMax 64M at 50 000 devices,
  [docs/scaling.md](docs/scaling.md)); custom-app profiles are read from disk when needed.
- hbbs: messages for a host on its WebSocket/TCP signalling path go through a queue of 64 per
  connection (more are dropped), and a write that does not complete within 5 s closes that
  connection, so a host that stops reading costs neither unbounded memory nor a stuck task.
  Every rendezvous write gives up after 5 s. A controller's punch socket is written by its own
  task from a queue of 64, so the main loop never waits for it. Rendezvous messages are limited
  to 512 KiB (TCP and WebSocket), SDP fields to 8 KiB and `relay_server` to 1024 bytes.
- hbbs stores its key pair and a registry of ID, machine uuid, device public key and IP
  (`vendor/rustdesk-server/src/database.rs`); tether-api stores heartbeats, policies, releases,
  the team roster and the audit log ([docs/api.md](docs/api.md)). No relay process sees session
  content; hbbs with the server key could impersonate hosts ([threat model](#threat-model)).
- Monitoring ([docs/monitoring.md](docs/monitoring.md)): every metrics endpoint (hbbs 21123, hbbr
  21124, tether-api `/metrics` on 21120, Caddy 21125, node_exporter 9100, blackbox_exporter 9115,
  Prometheus 9090, Alertmanager 9093 with clustering off, Grafana 3000) listens on 127.0.0.1;
  tether-api answers `/metrics` to loopback peers only and Caddy never forwards that path. Metrics
  carry no peer IDs, IPs, keys or tokens, only fixed label sets (plus the relay names from hbbs's
  `-r` list). Exposed through Caddy on 443: on a scraped node `/_metrics/*`, which closes the
  connection for every IP except the monitoring node's and then needs the scrape password (bcrypt
  in the Caddy snippet); on the monitoring node `/grafana/`, behind Caddy basic auth and then
  Grafana's own login (no anonymous access, no sign-up, basic auth to Grafana off). Whoever has
  the scrape password and the monitoring node's IP can also make the other node's
  blackbox_exporter probe targets of their choice (`/_metrics/probe`); the password never leaves
  the monitoring node. No firewall port is opened. The passwords
  (`/etc/tether-monitoring/*.pass`) are generated on the node and never committed.
- Keep `/var/lib/tether/id_ed25519` secret and back it up (the daily backup on the relay holds it, readable by root only; encrypt every
  copy that leaves the server, [docs/deployment.md](docs/deployment.md#backup-and-restore)): with it, whoever controls a rendezvous
  path can impersonate any host. hbbs (or hbbr, if it starts first on a fresh node) creates it `0600` inside the `0750`
  directory; `rotate-key.sh` installs keys `0600`, and `install.sh` corrects owner and mode of
  existing key files. `rotate-key.sh rollback` refuses a second run. Losing it, or a suspected leak, means a
  server key rotation ([docs/key-rotation.md](docs/key-rotation.md)); clients without key-list
  support (before this version) must be updated before that.

## Known weaknesses

Details and code references: [docs/encryption.md §11](docs/encryption.md#11-known-weaknesses).
Update the status here and there together.

| ID | Weakness | Status |
| --- | --- | --- |
| W1 | Key exchange version 0 (one key, same nonces both ways) was accepted from and used with non-Tether peers | fixed in 0.5.23: refused outside WebRTC |
| W2 | Legacy (non-multiplexed) TCP tunnels had no inner encryption (needed `permission.tunnel`, default N) | fixed in 0.5.23: refused; from 0.8.0 a host refuses every tunnel |
| W3 | The trusted server key and custom server are local options (UI only with `settings.server`; a machine admin always) | fixed in 0.5.23 |
| W4 | Rendezvous/relay endpoints given as IP addresses used plain `ws://` | fixed in 0.5.23 |
| W5 | hbbs/hbbr WebSocket ports 21118/21119 bound all interfaces; reached directly (no host firewall) they took client-sent IP headers and had no TLS | fixed, deployed 2026-11-07 |
| W6 | Host authenticity rests on hbbs and the server key; fingerprints can be compared by hand | from 1.0 closed for known computers (another key stops the technician's app before the login); open for the first connection to a computer; from 1.0 a host with an access list set to `required` does not let such a man in the middle in |
| W7 | Connecting by IP address skipped the handshake and the refusal | fixed in 0.5.23: refused |
| W8 | `RegisterPk` with an ID's uuid from the same IP replaces its key (upstream rule); with the replaced key a Tether proof for that ID passes too ([Device status](#device-status-health-reports)) | over UDP a registered key is never changed; over TCP/WebSocket closed by `HOST_KEYS=enforce` (0.7.2: a changed key needs an approval signed with the admin key); open while a relay runs the default `count`, which accepts and reports it |
| W9 | Update manifest unsigned (rollback to an older signed build, blocking via `minimum_version`); neither app checked the signed trusted comment, so an older signed build could be offered under a higher version | fixed in 0.5.24 (trusted-comment check, signed release index with serial floor); 0.5.25 accepts nothing else |
| W10 | macOS direct listener is not limited to the local subnet | open; from 1.0 the access list is checked there too |
| W11 | Traffic analysis: frame sizes and keystroke timing visible to relay and proxy | open |
| W12 | A captured challenge response allows offline password guessing | open |
| W13 | Audit records are unauthenticated and can be forged | open — by design today |
| W14 | A v1 `Tether-Sig` names no relay: a captured admin or team request can be replayed at another relay within ±300 s (the replayer needs a view inside TLS: a relay that received it, or an inspecting proxy) | relays accept v2 (host-bound) since 2026-11-10, apps sign it from 0.6.0; open while relays accept v1: set `TETHER_SIG_V1=off` once every app signs v2 |
| W15 | The recording upload token travels in the public policy bundle (`GET /api/policy` needs no authentication): anyone who reaches the relay can read it | open — by design today: the token must be write-only (PUT/create; no list, read or overwrite) |
| W16 | A release upload slot was granted on an unverified `Tether-Sig` header (the signature covers the body), so made-up uploads could hold the 4 release slots | fixed in 0.7.2: the signature is checked before the body, over the hash the upload names; uploads of older Tether Manage versions share one separate slot |
| W17 | A forged UDP `RegisterPk` (an ID's uuid and its unchanged key) or `RegisterPeer` (from the host's IP) moves the address hbbs stores for a host registered over UDP until it registers again. Hosts registered over TCP/WebSocket (all Tether hosts) are not affected while their connection is open | fixed for TCP/WebSocket hosts, deployed 2026-11-10; open for UDP hosts (stock clients) |
| W18 | Own-window guard: Windows Mouse Keys (a key press becomes a click at the pointer while another window is in front) and the On-Screen Keyboard (clicks on its window type into a focused Tether window) get past it | open |

## Reporting

Report vulnerabilities privately to the maintainers. Do not open a public issue.

## Known limits

- An attacker with code execution on the endpoint can read whatever that endpoint displays.
  Endpoint security is out of scope.
- The ID ↔ IP registry on the relay is metadata visible to the relay operator. Self-host the relay
  to keep it in-house.
- At the first connection to a computer, host authenticity rests on hbbs and the server key
  ([docs/encryption.md](docs/encryption.md#active-attacks-with-the-server-key)).
- hbbs lets a registration over TCP/WebSocket with an ID's uuid from the same IP replace that
  ID's key (upstream rule; over UDP no longer); the uuid is not secret
  ([docs/encryption.md](docs/encryption.md#related-replacing-a-hosts-key-at-hbbs-without-the-server-key)).
- The recording upload token is public: it is delivered in the policy bundle, which every device
  and anyone else who reaches the relay can read. Use a token that can only create objects (no
  list, read or overwrite) ([docs/recording.md](docs/recording.md)).
- While a relay accepts v1 request signatures, a captured admin or team request can be replayed at
  another relay within ±300 s. Remedy: update the relays first (with `RELAY_HOST`), then the apps,
  then set `TETHER_SIG_V1=off` (W14).
- Staff sign-in: a valid access token is accepted once by every relay of the deployment, so whoever
  obtains one (a relay that received it, a log, a compromised desktop) can open a session as that
  person at a relay that has not seen it, for at most the token's lifetime and the session bound;
  disabling an account or removing a role takes effect at the next renewal (at most 60 minutes by
  default), the deny list at once. The Entra ID set-up was tested against a mock provider only
  ([docs/sign-in.md](docs/sign-in.md#what-was-checked)).
- The team audit log shows changes only against a chain head kept elsewhere: whoever controls a
  relay can rewrite or stop its log ([Team access](#team-access)).
- Tether Manage as a service gives no protection against the people who administer its server, and its local accounts have no
  end date ([Tether Manage as a service](#tether-manage-as-a-service)).
- A device's Tether ID in the health view rests on a Tether proof (which rests on hbbs's record of
  the ID's key, W8), or on a token issued for that ID or a technician's confirmation, both the word
  of a trusted person ([Device status](#device-status-health-reports)). On a machine with Tether's
  service a remote session, where the policy allows it, can have the organisation's signed agent
  installed as a LocalSystem service without the signed-in user being an administrator
  ([Installing the agent through Tether](#installing-the-agent-through-tether)). Reports are readable
  by the relay operator and the team members their permissions allow, not end-to-end encrypted. The same holds for the
  software list ([The software list](#the-software-list)), which also holds the hardware identity.
- A custom app's settings apply above the policy profile, except for features the profile locks:
  it can add restrictions and defaults, and its branding (title, accent, welcome text) applies,
  but it cannot unlock what the policy locks.
- The device id that selects a PC's policy group (`tether-install-uuid`) is an address, not a
  proof. From 0.7.2 only the service and administrators set it on a Windows PC with the service;
  an id from before the update is kept, so check the group of shared PCs in Tether Manage once. A
  group cannot open `security.user-settings`, and machine policy (GPO/MDM) wins over it.
- After the update to 0.7.2 set a new permanent password on Windows PCs that several people use:
  the update keeps the existing one. The device key stays too. To renew it on a PC you do not
  trust, uninstall Tether with "Delete the application data" and install it again; viewers then see
  a changed key.
- On a Mac the signed-in user's process hosts and needs the device key and the password hash, so
  the rule "the settings belong to the service" cannot hold there: whoever is signed in can read
  and change them.
- Windows pipe names belong to the whole PC: another program can take Tether's names first. It is
  not accepted as Tether, but it can keep sessions from starting.
- File transfer: a junction inside an allowed folder that points into Tether's configuration is
  followed by a recursive download.
- Uninstalling with "Delete the application data" removes `%APPDATA%\Tether` of the signed-in user
  and of the elevating administrator and the service's copy, and (Windows, from 0.7.2) the team
  sign-in in the Windows credentials of both accounts; other users' profiles on the PC keep theirs.
- macOS builds must be signed and notarized, and Windows builds code-signed, before distribution.
  Unsigned binaries cannot be authenticated by users. Signing keys stay with the machines that build
  the releases: never in the repo, and not in CI, whose workflows use none and pin every action to a commit.
