# Relay high availability

Tether can run any number of **independent relay nodes**. Each node is the full stack that runs
on the production VM today (hbbs, hbbr, Caddy, tether-api, see [deployment.md](deployment.md)).
The nodes share no state: there is no cluster protocol and no shared database. What they share is
the server key pair, so clients' pinned `TETHER_PUB_KEY` (or the signed server key list) works with
all of them. During a key rotation the nodes may sign with different keys for a while: devices with
the list trust both, and every node accepts both ([key-rotation.md](key-rotation.md)). Availability
comes from the clients, which register with and race across all nodes, and from each hbbs being
able to hand out any node's relay.

Running nodes: `tether-desk.duckdns.org` (relay 1) and `tether-desk2.duckdns.org` (relay 2), both
Oracle Always Free E2.1.Micro VMs. Kubernetes runs the same design with per-pod nodes
([kubernetes.md](kubernetes.md)).

## Topology

```mermaid
flowchart LR
  subgraph N1["node 1  tether-desk"]
    C1[Caddy :443/:80] --> S1[hbbs]
    C1 --> R1[hbbr]
    C1 --> A1[tether-api]
  end
  subgraph N2["node 2  tether-desk2"]
    C2[Caddy :443/:80] --> S2[hbbs]
    C2 --> R2[hbbr]
    C2 --> A2[tether-api]
  end
  H[host] -- "registers (WS /ws/id)" --> C1
  H -- "registers (WS /ws/id)" --> C2
  V[viewer] -- "races PunchHoleRequest" --> C1
  V -.-> C2
  S1 -. "/readyz every 3 s" .-> R1
  S1 -. "https /readyz/relay" .-> C2
  S2 -. "/readyz every 3 s" .-> R2
  S2 -. "https /readyz/relay" .-> C1
```

## Connection flow

1. **Hosts register with every node** (client list, client side). Each node's hbbs keeps the
   host's WebSocket as its signalling path once it accepted the registration (known key from the
   host's IP, or a `RegisterPk` with the right UUID), the same as today.
2. **The viewer races its PunchHoleRequest across the nodes.** The first hbbs that knows the host
   wins. That hbbs picks a relay and sends `PunchHole{relay_server}` to the host over the host's
   registration.
3. **Relay choice (hbbs, server side).** Each hbbs has a relay list (`-r`, systemd
   `RELAY_SERVERS`). An entry has the form `<address>[|<health URL>][|backup]`:
   - Every 3 s hbbs fetches every health URL. hbbr's `/readyz` answers `200 ready sessions=N`, or
     `503 draining sessions=N` while it drains. A failed fetch (2.5 s timeout) or a non-200 status
     removes the relay from the healthy set until a later check passes.
   - hbbs hands out the **least loaded** healthy relay, by open sessions. Ties rotate. Locality
     does not matter: the relay path is client to relay, whichever hbbs answered.
   - Entries without a health URL keep the old TCP connect check on port 21117. `ws://`/`wss://`
     entries without one are always treated as healthy.
   - **Backup relays.** A trailing `|backup` (with or without a health URL, e.g.
     `relay.example|backup`) marks a backup. hbbs picks among healthy primaries (least loaded,
     ties rotate) even when a backup carries less load; only when no primary is healthy does it
     pick among healthy backups by the same rule. Failover takes one to two checks: a dead primary
     leaves the healthy set after its check fails (every 3 s, 2.5 s timeout), so new sessions move
     to a backup within about 3–6 s, and back to the primary on the first check it passes again.
     Running sessions stay on their relay. hbbs logs each switch once at INFO:
     `relay failover: no healthy primary relay, using backups` and
     `relay failover: primary relay healthy again`.
   - When **no** relay passes a check, hbbs keeps the last set that did (unchanged behaviour), so
     it keeps handing out the relay(s) that were healthy last. Before the first check (start or
     reload) every entry counts as healthy with load 0, so primaries come first. With a single
     entry hbbs does no checks at all.
   - hbbs's `/readyz` (port 21122) does not list relays: its `ready sessions=N` format is read by
     probes. The admin command `rs` (hbbs TCP 21115 on localhost) lists the healthy set as
     `<address> sessions=N primary|backup`.
4. The host connects to the relay and returns `RelayResponse` **to the same hbbs**
   (`rendezvous_mediator` sends it to the server the PunchHole came from). That hbbs forwards it
   to the viewer, which connects to the same relay. hbbr pairs the two connections by uuid.

Production relay lists:

```
relay 1: tether-desk.duckdns.org|http://127.0.0.1:21121/readyz,tether-desk2.duckdns.org|https://tether-desk2.duckdns.org/readyz/relay
relay 2: tether-desk2.duckdns.org|http://127.0.0.1:21121/readyz,tether-desk.duckdns.org|https://tether-desk.duckdns.org/readyz/relay
```

One primary with backups (e.g. Hetzner primary, Oracle nodes only when it is down), the same
line on every node's hbbs; on the primary itself its own entry may use
`http://127.0.0.1:21121/readyz` instead:

```
RELAY_SERVERS='<hetzner host>|https://<hetzner host>/readyz/relay,<oracle 1>|https://<oracle 1>/readyz/relay|backup,<oracle 2>|https://<oracle 2>/readyz/relay|backup'
```

The node checks its own hbbr directly and the other node through Caddy's `/readyz/relay` route.
Until relay 1 runs the new Caddyfile, `/readyz/relay` on relay 1 hits Caddy's catch-all
`200 Tether relay`. Relay 2's hbbs reads that as healthy with load 0, so the two versions work
together.

## Direct paths beside the relay

With policy `network.direct = auto` (default, [policy.md](policy.md#direct-connections-networkdirect))
the viewer races direct paths against the relay flow above.

| Path | Badge | Status | Needs |
| --- | --- | --- | --- |
| Same LAN | `Direct (LAN)` | shipped | host with the direct listener (see below); no relay change |
| IPv6, both global | `Direct (IPv6)` | WebRTC/ICE host candidates | hbbs with WebRTC signalling (below), both ends this version, no proxy |
| NAT hole punching | `P2P` | WebRTC/ICE server-reflexive candidates | same, plus UDP 21116 to the relays (STUN) |
| UDP relay (TURN on hbbs UDP 21116) | `Relay (UDP)` | WebRTC/ICE relay candidate of the host | new hbbs, both ends this version, no proxy ([stun-turn.md](stun-turn.md)) |
| Relay (WSS/443) | `Relay` | unchanged | – |

LAN flow:

1. When the session starts, the viewer broadcasts a lookup for the host's ID (UDP 21119, every
   IPv4 interface) while it sends the PunchHoleRequest. A host with direct connections on answers
   with its listener port (21118), nothing else.
2. When the relay answer (`RelayResponse`, step 4 above) arrives, the viewer connects to the relay
   **and** to the host's LAN address at the same time. The LAN attempt runs the normal key
   exchange (the host proves the key hbbs signed for its ID, `RelayResponse.pk`) before it
   can win; a ready relay is held up to 300 ms while it is in flight.
3. The first secured path carries the session; the other is dropped (the host's relay leg times
   out at hbbr, no Accept prompt appears for it because no login is sent).

Measured 2026-11-04 (Windows PC → TetherQS in the Hyper-V VM, same subnet): LAN lookup answered in
5 ms, LAN connection secured 2–56 ms after the relay answer, badge 1.3–1.7 s and first frame
1.5–1.9 s after `--connect` (relay run before: 1.8 s / 2.5 s). Corporate VM (technician inside
the VM, egress blocked): relay as before, relay leg 118–183 ms, 19/19 `vm-ft-e2e` checks.

When nobody answers the lookup within 300 ms (other network, corporate PC whose firewall blocks
outbound UDP, also a host whose firewall blocks its own outbound answer) there is no LAN attempt and the relay is used exactly as before. The host's
password / Accept / companion-secret and permission checks run on the LAN connection like on a
relayed one (same `Connection` code; an unencrypted handshake is refused).


### IPv6 and NAT hole punching (WebRTC/ICE)

Both use the core's WebRTC transport (the path RustDesk built for WebSocket deployments): ICE
host candidates cover LAN and global IPv6, server-reflexive candidates cover NAT hole punching,
and the DTLS channel is bound to the identity the server signed (`IdPk.dtls_fingerprint`, checked
fail-closed in `secure_connection`). RustDesk's older UDP punch / `socket_addr_v6` punch stays off
(`enable-udp-punch`, `enable-ipv6-punch` = N): it needs plain TCP/UDP rendezvous instead of the
WebSocket on 443 and does not run under the forced relay of WebSocket mode.

Flow (both ends with `network.direct = auto`, no proxy):

1. The viewer builds a WebRTC offer per rendezvous server it asks and sends it in
   `PunchHoleRequest.webrtc_sdp_offer` over the WebSocket (TLS, so the candidates are never in
   the clear).
2. hbbs forwards it in `PunchHole` to the host (over the host's WebSocket registration).
3. The host answers in `RelayResponse.webrtc_sdp_answer` (and dials the relay as before). hbbs
   forwards the answer and, because the response carries one, **keeps the viewer's socket** for
   the trickle.
4. `IceCandidate` (rendezvous field 29) both ways: from the host on its own WebSocket with
   `socket_addr` = the viewer's punch socket, from the viewer with `id` = the host. hbbs only
   routes them (size-capped, 2 KB); the peers drop candidates with a foreign session key.
5. The viewer races WebRTC (and the LAN attempt) against the relay. A ready relay is held
   `relay-fallback-delay` = 0.4 s while a direct attempt is still in flight; then the relay wins
   and WebRTC is closed. The first secured path carries the session; login, Accept and
   permissions are the same `Connection` code as on the relay.

STUN: hbbs answers STUN binding requests (RFC 5389, XOR-MAPPED-ADDRESS) on its UDP port 21116,
which both relays already open (firewalld + OCI security list). Clients use
`ice-servers = stun:<each rendezvous server>:21116` and never the core's public defaults
(Google/Cloudflare would see who connects to whom), so no extra service, port or cost.

TURN: hbbs also runs a TURN server on the same UDP port 21116 and hands the host a 5-minute
credential with each offer, so when no direct pair forms the session can still run over UDP
through the relay (badge `Relay (UDP)`) instead of the WebSocket relay, which suffers under packet
loss. Design, limits, measurements and deployment: [stun-turn.md](stun-turn.md).

With a proxy (detected system proxy or one set by the user) neither side makes or answers an
offer (ICE would leave past the proxy with the real IP); the session goes to the relay at once,
as before. Policy `network.direct = off` makes the viewer send no offer and the host decline
one. Hosts before this version answer offers whenever they have no proxy (upstream behaviour);
an org that sets `off` sets it for both ends.

Measured 2026-11-04 (local relays: new hbbs/hbbr on the Hyper-V host 172.30.240.1 plus one in WSL, two servers in the client list; Windows PC technician → TetherQS in the VM, VM egress direct, 3 runs each, badge = connection secured, from `--connect`):

| Case | Path | Badge | First frame | Race detail (technician log) |
| --- | --- | --- | --- | --- |
| LAN listener off (no `Tether QS` rule), WebRTC | `P2P` | 1.45–1.64 s | 1.67–1.97 s | WebRTC connected 50–264 ms after the host's answer |
| QS outbound UDP blocked, no proxy | `Relay` | 1.70–1.80 s | 2.14–2.46 s | relay held 408–417 ms (the 0.4 s window), then used |
| LAN listener on | `Direct (LAN)` | 1.18–1.39 s | 1.53–1.83 s | LAN TCP beats WebRTC on the same subnet |

Same day, production relays (old hbbs), builds with the production keys: corporate VM (technician and TetherQS inside, proxy, egress blocked) `vm-ft-e2e` 19/19, punch type `TCP` (no offer), relay leg 120–148 ms after the answer (old build the same hour: 125–131 ms). VM egress direct, technician on the PC: the offer goes out, the old hbbs drops it, `Relay` 1.56–1.78 s, relay leg 116–140 ms (no hold, since no answer came back).

PC and VM share a subnet, so ICE can pair their host candidates directly (the nominated pair type is not logged); a punch through two real NATs (server-reflexive pair) was not reproducible locally. STUN (hbbs on UDP 21116) answered locally and through the WSL NAT (mapped address 172.17.192.1, the NAT's).

Compatibility: a new client against an old hbbs loses only the offer (the old hbbs rebuilds
`PunchHole` without it), so the session is relayed as before; an old client against the new
hbbs sends no offer.

## Failures

| Event | Effect | Recovery |
| --- | --- | --- |
| hbbr process or node dies | Sessions on it drop. | The client notices (connection closed, or 3 s of silence with WS ping liveness), asks any live hbbs again and re-pairs on a healthy relay. kind measurements: 20–40 ms after a pod kill, 1.02 s after a silent node freeze with 1 s detection ([kubernetes.md](kubernetes.md)). The dead relay leaves every hbbs's healthy set within 3 s + 2.5 s; a pick that lands on it before then fails fast and the client asks again. |
| hbbs or node dies | Hosts stay registered with the other nodes. New sessions go through them (viewers race). Sessions that are already relayed do not use hbbs and continue. | The host re-registers when the node returns. |
| Planned hbbr restart (drain) | On SIGTERM hbbr reports not-ready at once and keeps relaying open sessions. For the first 5 s it still pairs new uuids (hbbs may hand it out until its next check); after that it refuses new pairings. It exits when the last session ends or after `DRAIN_TIMEOUT` (systemd 300 s, k8s 3600 s). A second signal exits at once. | Sessions still open at the timeout reconnect through another relay. |
| Planned hbbs restart | hbbs is not-ready for `DRAIN_TIMEOUT` (default 0), then exits. | Hosts re-register. Viewers use the other nodes meanwhile. |
| Caddy restart | The WebSockets through it are cut. | Clients reconnect (kind: 20–40 ms). Restart Caddy only for config changes. |
| DuckDNS or IP change | The name follows the VM (ddns timer every 5 min). | Clients use the other node meanwhile. |

Drain on a VM, with 2 nodes: `sudo systemctl restart tether-hbbr` on node 1 waits up to 300 s for
the sessions on it to end. New sessions go to node 2 within 3 s. Watch progress with
`curl -s localhost:21121/readyz`. `sudo systemctl kill -s KILL tether-hbbr` skips the wait.

## Health endpoints

Plain HTTP on every node. The OCI security list and firewalld do not open these ports; Caddy
exposes only `/readyz/relay` (hbbr) and `/rendezvous/pubkey` (hbbs `/pubkey`).

| Port | Process | `/healthz` | `/readyz` | `/pubkey` | `/peer-pk/<id>` |
| --- | --- | --- | --- | --- | --- |
| 21121 | hbbr | 200 while running | 200 `ready sessions=<paired sessions>` / 503 `draining …` | 404 | 404 |
| 21122 | hbbs | 200 while running | 200 `ready sessions=<hosts registered over WS>` / 503 `draining …` | 200 the public key hbbs signs with ([key-rotation.md](key-rotation.md#checking-the-switch)) | 200 the standard base64 key hbbs holds for the ID (tether-api's Tether proof enrolment), 404 when unknown; answered only to loopback and to `PEER_LOOKUP_FROM` (comma-separated CIDRs, default empty; a bad entry stops hbbs at start), 404 to everyone else and for an ID outside 6 to 16 of `A-Z a-z 0-9 _ -` |

`HEALTH_PORT=<port>` overrides the port, and `HEALTH_PORT=0` turns the endpoint off.
`DRAIN_TIMEOUT=<s>` sets the drain window (default 0: exit at once, the old behaviour).
Prometheus metrics are separate, on 127.0.0.1 only: hbbs 21123, hbbr 21124 (`METRICS_PORT`,
`METRICS_ADDR`), see [monitoring.md](monitoring.md).

## Policy, releases, devices and diagnostics on N nodes

Chosen approach: **Tether Manage writes to every node; the nodes stay independent.** Everything
Manage publishes is either signed and versioned (policy) or verified by the client (release
signatures). A node that missed a write is stale, not wrong, and Manage can see that and repair
it. Server-to-server replication would add a client, peer trust and failure modes to each
tether-api for no gain at this scale.

Server half (implemented):
- `POST /api/admin/diag-ticket` accepts an optional `"ticket":"<8 chars>"`. Manage gets the ticket
  from the first node and opens the **same ID** on the others, so the client's upload works on
  whichever node it uses. A wrong format is rejected with `400`, an existing ID with `409`
  (`server/api/tests/api.rs`).
- `GET /readyz/relay` per node (Caddy). Manage can show node health from it.

Tether Manage (implemented in 0.4.0; the server setting is a comma-separated relay list):
1. Setting: a relay list instead of one URL (default `tether-desk.duckdns.org`,
   `tether-desk2.duckdns.org`).
2. Policy: `PUT /api/admin/policy` to every node. Show the per-node result and
   `policy_serial` from `/api/admin/status`. Offer "re-publish" for nodes behind; the same signed
   document can be PUT again, and any node with a lower serial accepts it.
3. Releases and download page: upload to every node. Write each node's `latest.json` with that
   node's own host in `platforms.*.url`, so an update never depends on another node. Upload
   artifacts first and `latest.json` last on each node.
4. Devices: `GET /api/admin/devices` from every node. Merge by `uuid` and keep the newest
   `last_seen`, because a client heartbeats to whichever node it uses.
   Allowed device keys ([management.md](management.md#device-keys)) go to every node. Each hbbs keeps
   its own records, so one node can hold a device while another accepts it: the device keeps its ID and
   stays reachable through that one. A node that was away or was set up again is named in the card, and
   *Send to all relays* repairs it.
   Invitation links ([invitations.md](invitations.md)) are per relay too and are not written to every
   node: Tether creates one on the first relay that takes it, TetherQS asks all of them. While that
   relay is down its invitations cannot be used; ID and password work through the other.
5. Diagnostics: create the ticket on the first reachable node, then `{"ticket": …}` on the others.
   List `GET /api/admin/diag` from all nodes and download from the node that reports `uploaded`.

## Capacity

Sizing for 10 000 devices and 3 000 sessions, with measurements: [scaling.md](scaling.md). The
estimate below was for the Oracle micro VMs.

- Relays carry the session traffic; hbbs carries only signalling. One E2.1.Micro has 1/8 OCPU,
  1 GB RAM and up to 480 Mbit/s network. Oracle's Always Free outbound allowance is 10 TB/month.
  Estimate (not measured): a remote-desktop session averages 1–5 Mbit/s, so one micro VM is
  bandwidth-bound at a few dozen concurrent sessions before CPU limits matter. hbbr holds two
  WebSockets per session and a small buffer; memory is not the limit.
- Least-loaded choice spreads sessions across nodes. Load is sampled every 3 s, so a burst inside
  one interval goes to the same relay (`shortcut:` comment in `rendezvous_server.rs`).
- Add a node: provision as in [deployment.md](deployment.md), copy the key pair (during a rotation
  also `/etc/tether/keys.env`), then add the node
  to every node's `RELAY_SERVERS` and the client server list. Restarting hbbs to load the list
  does not interrupt relayed sessions.

## Code

- `vendor/rustdesk-server/src/common.rs`: `listen_signal_and_drain`, `serve_health`.
- `vendor/rustdesk-server/src/relay_server.rs`: session count, refuse new pairings while
  draining, health server, drain on SIGTERM.
- `vendor/rustdesk-server/src/rendezvous_server.rs`: `<address>|<health URL>|backup` entries
  (`relay_entry`), HTTP(S) checks, `pick_relay` (primaries before backups, least loaded, then
  rotation), hbbs drain and health.
- `vendor/rustdesk-server/src/rendezvous_server.rs`: WebRTC/IPv6 fields forwarded in
  `PunchHole`/`FetchLocalAddr`/`PunchHoleResponse`, `send_to_tcp_keep`, `relay_ice_candidate`;
  `common.rs`: `stun_binding_response` (unit test `stun_tests`).
- Patches: `patches/rustdesk-server.patch`, `patches/rustdesk-server-hbb_common.patch` (the
  rendezvous.proto of the client, without `IdPk`, which message.proto defines; regenerate with
  `scripts/make-patches.sh`).
- Builds and tests: `scripts/build-relay.sh`, `scripts/test-relay.sh` (WSL, static musl; also
  runs `scripts/test-relay-backup.sh`: hbbs + primary and backup hbbr on localhost, primary
  stopped and restarted, checked with `relay-harness`).

## Enabling HA on relay 1 (applied for 0.4.0)

Relay 1 and relay 2 both run the 0.4.0 bundle. How relay 1 was joined to relay 2:

```bash
# bundle from a checkout of this branch (LF line endings, see .gitattributes), with the new binaries
#   dist/linux-relay/{install.sh,backup.sh,bin/{hbbs,hbbr,tether-api},systemd/,caddy/}
scp -i ~/.ssh/tether_oracle -r dist/linux-relay opc@tether-desk.duckdns.org:/tmp/
ssh -i ~/.ssh/tether_oracle opc@tether-desk.duckdns.org
cd /tmp/linux-relay && sudo RELAY_SERVERS='tether-desk.duckdns.org|http://127.0.0.1:21121/readyz,tether-desk2.duckdns.org|https://tether-desk2.duckdns.org/readyz/relay' ./install.sh tether-desk.duckdns.org
# keeps /etc/tether/api.env and duckdns.env; rewrites its own three lines in server.env; restarts all services
# Re-runs (updates) keep server.env's RELAY_SERVERS and PROXY unless given (the install.sh of
# 0.5.25 and older reset RELAY_SERVERS to this host alone: pass it to those).
curl -s https://tether-desk.duckdns.org/readyz/relay     # -> ready sessions=0
```

The installer restarts hbbr, hbbs and Caddy, so sessions open on relay 1 at that moment
reconnect (through relay 2 once clients know it). Do it at a quiet time. Later restarts of the
new hbbr drain.

## Server update for key rotation (2026-11-06)

Both relays run hbbs/hbbr/tether-api from main 2e969d1 (static musl, `scripts/build-relay.sh`,
`scripts/test-relay.sh` green): hbbs `9055beb7`, hbbr `df8df398`, tether-api `a741296a`. Only the
binaries were swapped (relay 2 first, then relay 1; both had 0 relayed sessions, so no drain
wait) and hbbs/hbbr got a systemd drop-in `/etc/systemd/system/tether-hbb{s,r}.service.d/keys.conf`
with `EnvironmentFile=-/etc/tether/keys.env` (KEYS_ACCEPT, [key-rotation.md](key-rotation.md));
`server.env`, `api.env`, Caddy and DuckDNS were left alone. The previous binaries are kept as
`/usr/local/bin/<name>.bak-0515`; `/tmp/relay-0516/rollback.sh` on each node restores them.
Checks after each node: services active, `/api/policy` 200, `/api/server-keys` "no server key
list published" (new endpoint, no list yet), manifests and download page served, VM connection
through the corporate proxy OK.

The `Audit post dropped … 404` lines in client logs are unrelated: the upstream client posts to
`/api/audit/…`, an endpoint only RustDesk Pro has; tether-api does not implement it.

## Server update 0.5.17 (2026-11-06)

Both relays run hbbs `daead622`, hbbr `6e4caaa6` and tether-api `730e728e` (static musl from main,
`scripts/build-relay.sh` + `scripts/test-relay.sh` green) and the Caddyfile with
`/rendezvous/pubkey`. New on the relays: hbbs reports the key it signs with (Tether Manage's check
before "Every relay is switched"), and tether-api stores the session audit log
(`/api/audit/conn|file|alarm`, Tether Manage › Sessions). Order: relay 2, then relay 1; hbbr
drained the one open session (2.5 and 5 min). Backups on each node: `/usr/local/bin/<name>.bak-0516`
and `/etc/tether/Caddyfile.bak-0516`; `/tmp/relay-0517/rollback.sh` restores them.

Two things learned: `caddy validate` needs `RELAY_HOST` from `server.env` (the Caddyfile reads
`{$RELAY_HOST}`; sourcing the whole file in a shell fails on the `|` in `RELAY_SERVERS`), and
Caddy runs with the admin API off, so a new Caddyfile needs `systemctl restart tether-https`
(about a second without HTTPS), not `caddy reload`.

## Hetzner primary, Oracle backup (2026-11-06)

The Oracle free-tier relays delivered 4-7 Mbit/s to a 170 Mbit/s home line (the route from the
Oracle region drops packets: TCP connects of 1 s and 2 s = SYN retransmits), while Hetzner and
OVH test files arrived at 170-185 Mbit/s. Layout since 22:00:

| Name | Host | Role |
|---|---|---|
| `tether-desk.duckdns.org` | Hetzner CX23, Nuremberg (`tether-relay-hz1`, 46.224.17.114), AlmaLinux 9 | primary: hbbs, hbbr, tether-api, Caddy |
| `tether-desk2.duckdns.org` | Oracle relay 2 | backup: hbbs, hbbr (`|backup`), tether-api, Caddy |
| (none) | Oracle relay 1 (158.101.205.185) | retired 2026-11-06: all Tether services and the DuckDNS timer stopped and disabled; to be terminated in the OCI console with its boot volume (it still holds a copy of the server key) |

`RELAY_SERVERS` on both hbbs: Hetzner first, Oracle 2 with `|backup` (see "Relay choice"). Clients
did not change: same names, same server key (`fe8A7x…`, copied from Oracle 1), and the tether-api
data (policy, device list, audit log, 171 release files checked by SHA-256) and Caddy's
certificate moved with it. Hetzner keeps `tether-desk` pointed at itself (`tether-ddns.timer`).

Hardening on the Hetzner node: root login off (admin user `tadmin`, key only, modern KEX/ciphers,
no forwarding), SELinux enforcing, firewalld plus the Hetzner Cloud Firewall (22, 80, 443,
21115-21119/tcp, 21116/udp; SSH open to all because the admin's IP is dynamic), fail2ban for sshd,
sysctl hardening, no core dumps, dnf-automatic applies all updates at 02:30 and
`nightly-reboot.timer` reboots at 04:00 (Europe/Berlin); while it reboots the Oracle backup takes
the sessions.

Measured after the switch (VM behind the TLS-inspecting proxy, Auto, extra delay over idle, p95):
scrolling +53 ms (Oracle that evening: +492 ms), photo +45 ms (+818 ms), full-screen noise +2.2 s
(+42 s with reconnects), no stall. Download of a release file from the relay: 157-174 Mbit/s
(Oracle: 4-7).

Failover test (Hetzner hbbr killed with SIGKILL and kept stopped):
- Oracle's hbbs logged `relay failover: no healthy primary relay, using backups` after 4 s;
- the running session came back over `tether-desk2` by itself after 22 s;
- a new session went over Oracle at once (first frame 1.0 s);
- hbbr started again: Oracle's hbbs logged `primary relay healthy again` within 1 s and the next
  new session used Hetzner.

## Security update deployed (2026-11-06, 23:55)

hbbs `f36df28e`, tether-api `21730844` and the Caddyfile with `header_up X-Real-IP {remote_host}`
and `request_buffers 512k` (main 31af99a; CHANGELOG [Unreleased] › Security) on Oracle relay 2
(backup) first, then on Hetzner (primary); hbbr unchanged. The deploy script validates the new
Caddyfile with the node's `RELAY_HOST` before touching anything and keeps `*.bak-0520` backups
(`/tmp/relay-0521/rollback.sh`). Checks before the rollout: keyrot e2e against the hardened hbbs
and tether-api 22/22 (real host and viewer, registration, rotation, relay), audit e2e 15/15,
`test-relay.sh` (hbbs 19, tether-api 16, backup failover) all green. After: both relays answer
pubkey, policy, download page, audit (400 on an empty record) and the WebSocket upgrade (101);
cm-window e2e through the production hbbs 33/33; no hbbs errors, devices registering.

## Relay update 0.5.23 (2026-11-07)

Security fix W5 (docs/encryption.md §11): hbbs and hbbr bind their WebSocket ports 21118/21119 to
`WS_BIND`, default `127.0.0.1`; Caddy/nginx reach them there. Rolled out with
`C:ms
ightelay-0523\deploy.sh` (install.sh, backup in `/root/bak-0523`, `rollback.sh`), Oracle 2
first, then Hetzner. Binaries: hbbs `e54407712c521448`, hbbr `cf88ce4c5650a05b`, tether-api
`3960b37ad3e76309`. Verified on both nodes: all four services active, 21118/21119 listen on
127.0.0.1 only and are closed from outside, `/ws/id` and `/ws/relay` answer 101 through TLS, relay
port 21116 open, Prometheus 27/27 targets up.

SSH to Hetzner works by name again: the stale `known_hosts` entry (Oracle 1's old key) was removed
and the name pinned to the Hetzner key `SHA256:1E3Zw7qyBXy6xCERG2w6dMGvuAlnBcOr8gfRSSMd9oM`, the same key
pinned for `46.224.17.114` at creation.

## Relay update 0.5.24: update system (2026-11-07)

tether-api (release generation, signed `releases.json`, heartbeat `200 {"releases":G}`, release
metrics), hbbs (`ReleaseHint` push, tag 1001) and the Caddy/nginx config from `docs/update-design.md`.
Rolled out with `C:ms
ightelay-0524\deploy.sh` (backup `/root/bak-0524`, `rollback.sh`), Oracle 2
first, then Hetzner. Binaries: hbbs `b09f06d0d2a2f3a4`, hbbr `3f5f9cb56df4ef47`, tether-api
`51355464b3ae6f6e`. Verified on both nodes: services active, user `tether` in group `tether-api`,
WebSocket 101, `latest.json` 200 (old clients), `releases.json` 404 until the first signed publish,
`release-generation` absent until then (G = 0, metrics present). Monitoring re-installed on Hetzner
(`install.sh monitor`): 27/27 targets up, 27 rules incl. the five release alerts.

CDN: Worker `tether-dl` (Workers Static Assets, free plan) at
`https://tether-dl.thomas-schend.workers.dev`, first deployed with `server/cloudflare/worker/deploy.sh`
(test file + `stable/customer/windows-x86_64/TetherQS-0.5.24.exe.gz`). Measured from the office PC:
14.6 MB in 2.5 s cold, 0.9 s cached (`CF-Cache-Status: HIT`); sha256 and unpacked bytes identical; 404 for
missing files, 405 for POST. Tether Manage 0.5.7 replaces the contents on every publish.

## tether-api with release cleanup (2026-11-07)

Only tether-api changed (`POST /api/admin/releases/prune`, DELETE guard with `?force=1`,
`release-prune.jsonl`, release metrics; docs/release-cleanup.md). Installed with
`C:ms
ightelay-prune\deploy.sh` (backup `/root/bak-prune/tether-api`, restores it automatically if
the service or `/metrics` does not come up), Oracle 2 first, then Hetzner. Binary `7e397165c5de5410` on
both. Verified: service active, unsigned prune 401, `tether_api_release_bytes{channel="stable"}` 2.26 GB
per relay, `releases.json`, `latest.json` and `/` 200 on both. Monitoring re-installed on Hetzner for
the new Grafana panels: 27/27 targets up. The first clean-up run is done from Tether Manage 0.5.8.

## Relay update 0.5.25: macOS custom apps (2026-11-07)

tether-api (`/q/<token>` picks the platform by User-Agent, `/q/<token>/mac|windows`, the renamed
TetherQS zip, `GET /q/m/<mac id>` for the signed profile) and the Caddy/nginx config (Content-Type from
tether-api), deployed together with `C:ms
ightelay-0525\deploy.sh` (backup `/root/bak-0525`),
Oracle 2 first, then Hetzner. Binaries: hbbs `b09f06d0d2a2f3a4` (unchanged), hbbr `1dd0b5e5a30bbc75`,
tether-api `4ac5b001a796f53f`. Verified on both: services active, WebSocket 101, `/`, `releases.json`,
`latest.json` 200, unknown `/q/<token>`, `/q/<token>/mac` and `/q/m/<id>` 404, 27/27 targets up.
On the Mac (runner), the signed TetherQS 0.5.25 kept a valid signature after the rename and looked up
`/q/m/<id>` on the live relays (404 for an unknown id, then plain TetherQS).

## First release clean-up (2026-11-07, 22:05 CET)

Run from Tether Manage 0.5.8 (Releases › Clean up old releases…, keep 3). Both relays identical: one prune
run, 1.82 GB freed (`tether_api_release_prune_freed_bytes_total` 1819645947), releases now 549 MB in 62 files
(was 2.37 GB in 228), versions left 0.5.20-0.5.25. 0.5.20-0.5.22 were still inside the 24 h rule on Hetzner
because the relay move copied every release there on 2026-11-06 (file times = copy time); a later run
with keep 3 removes 0.5.20 and 0.5.21. `releases.json`, `latest.json`, the 0.5.25 installer and `/` answer
200. Disk: Hetzner 14 % used, Oracle 2 32 %. Log: `/var/lib/tether-api/release-prune.jsonl`.

## Relay update 0.5.26: audit hardening (2026-11-08, ~01:00 CET)

tether-api (upload cap and early refusal, minimum body rate, patched tiny_http so a huge
`Content-Length` no longer aborts the process, streamed device lists and flush, signature/audit/qcache
work outside the state lock, profiles on disk, index serial after rename) and hbbs (bounded
per-connection queue, 5 s send timeout). Deployed with `C:ms
ightelay-0526\deploy.sh` (backup
`/root/bak-0526`), Oracle 2 first, then Hetzner. Binaries: hbbs `0320ad9eb5848691`, hbbr
`e67273638390ef30`, tether-api `f7e69bcb7d81c103`. Verified on both: services active, RELAY_SERVERS kept,
WebSocket 101, `/`, `releases.json`, `latest.json`, `/api/policy` 200, unknown `/q/m/` 404; a PUT announcing
10 GB with no body got no answer (curl 000) and tether-api kept running (0 restarts, the next request 200);
27/27 targets up. A 0.5.26 viewer then connected to the test VM through these relays (end-to-end encrypted).

## Relay update 0.5.27: diagnostics tickets (2026-11-08)

tether-api: tickets can be closed (archived, kept 90 days) and deleted (`POST /api/admin/diag/<t>/close`,
`DELETE /api/admin/diag/<t>`, `GET /api/admin/diag?archived=1`, `state` per ticket); a used, expired or
closed code answers `404 ticket not open` (unknown: `404 not found`), so new apps stop instead of trying
the other relay; a body that ends before its `Content-Length` is refused (`400`) and the ticket stays open.
Deployed with `C:ms
ightelay-0527\deploy.sh` (backup `/root/bak-0527`), Oracle 2 first, then Hetzner.
tether-api `793caf1a2745440a` (hbbs unchanged `0320ad9eb5848691`). Verified on both: services active,
RELAY_SERVERS kept, WebSocket 101, `/`, `/api/policy`, `releases.json` 200, unknown ticket upload
`404 not found`, unsigned close 401, 27/27 targets up. Older apps keep working (plain 404s).

## Review fixes deployed (2026-11-10)

hbbs `d497e879cc10ba61`, tether-api `89bf6a0447d1edfd`, `tether-api.service` (now also reads
`/etc/tether/server.env` for `RELAY_HOST`), the Caddyfile (request buffers 600 KiB on `/api`, `/q`
and the release index, 20 s keep-alive to tether-api) and `tether-ddns.service` (DynamicUser, token
on stdin; works under SELinux on both nodes) from branch `review-fixes` (CHANGELOG [Unreleased] ›
Review fixes), with `scripts/deploy-relay-update.sh`: Oracle relay 2 (backup) first, then Hetzner
(primary). hbbr unchanged (`HBBR=1` replaces it too; its only change is the exit on an unreadable
key). The script checks before touching anything (key readable by `tether`, `RELAY_HOST` set, Caddy
active, new Caddyfile valid) and keeps `*.bak-review` copies beside the replaced files; rollback
commands are at its end. Retired Oracle relay 1 was not touched (the script stops there: no Caddy).

Checks before the rollout: `scripts/test-relay.sh` on the final tree (hbbs 40, hbbr 11, tether-api
55 with 2 ignored, backup failover) all green. After, on both relays: all four services active, no
hbbs errors, tether-api started with `RELAY_HOST`, `/api/policy`, `/readyz/relay`,
`/rendezvous/pubkey`, `/download/stable/releases.json` 200, `/ws/id` upgrade 101, a GET with a body
400, STUN ok and TURN Allocate 401 (`tools/turn-bench/turn-check.py`). Not run after the rollout:
the keyrot, audit and cm-window e2e against production, and Prometheus target checks.

The released apps and Tether Manage keep working (v1 request signatures are accepted). When the
next app release is out everywhere, set `TETHER_SIG_V1=off` in `/etc/tether/api.env` on both nodes.

Certificate files published the same day under `/var/lib/tether-api/download/` on both relays
(`Install Tether certificate.cmd`, `Remove Tether certificate.cmd`, `Trust Tether.mobileconfig`,
`tether-codesign.cer`, `tether-codesign-macos.cer`, `trust-windows-cert.ps1`, `trust-macos-cert.sh`);
checked over HTTPS: the macOS certificate has SHA-1 `BC:F5:36:42…FB:33` (the one releases are signed
with), the Windows one `9B:DF:E8:3E…C3:46`.

## Relay hotfix deployed (2026-12-24)

Build `v0.6.3-4-g4c33f77` from branch `release/0.6.x` (CHANGELOG [Unreleased] › Relay hotfix): hbbs
`54d17f838d2ace8e`, hbbr `1801f7b2fe7f4d03`, tether-api `439ba67e8739ff7a`, the hbbs and hbbr units
(`MemoryMax=70%`) and the Caddyfile (request heads up to 32 KB). With
`HBBR=1 scripts/deploy-relay-update.sh`: Oracle relay 2 (backup) first, then Hetzner (primary); no
relayed session was open on either. Restore points: `/var/backups/tether/20261224-154733` (Oracle)
and `/var/backups/tether/20261224-164820` (Hetzner), `sudo bash <folder>/restore.sh`, then the
restarts that the script printed. The `*.bak-review` copies of 2026-11-10 are obsolete.

Checks before: `scripts/test-relay.sh` (hbbs 42, hbbr 19, tether-api 57 with 2 ignored, backup
failover), `scripts/test-deploy-relay.sh`, and two released 0.6.3 apps over a local relay of the
same code (`apps/desktop/e2e/relay-gate-e2e.mjs`: picture, 64 MB up and down with equal bytes,
reconnect after an hbbr restart). After, on both: services active without restarts, running programs
have the hashes above, no warnings in the journal, a client registered again, `/`, `/api/policy`,
`/readyz/relay`, `/rendezvous/pubkey`, `releases.json` 200, `/ws/id` and `/ws/relay` upgrade 101.
Not checked: a session between two apps through the public relays, TURN, TetherQS and Tether Manage
against the new build.

## Second relay update of the day (2026-12-24)

Build `v0.6.3-6-g491fd2e`: hbbs `891a352baf8d4217`, hbbr `add231f7c0fb3ac8`, tether-api
`2712c634388100ab` (UDP answers only to callers that asked, limits for the hbbs handshake and for
connection offers, pairing race in hbbr; CHANGELOG [Unreleased] › Relay hotfix). Same way and order,
no relayed session open. Restore points `20261224-160648` (Oracle) and `20261224-170734` (Hetzner).

Checks before: `scripts/test-relay.sh` (hbbs 44, hbbr 21, tether-api 57 with 2 ignored, backup
failover) and `relay-gate-e2e.mjs` with two released 0.6.3 apps on these binaries (all passed). After,
on both: hashes as above, services active without restarts, no errors in the journal, a client
registered again, the same public answers as before. Not checked: as for the first update.

## Third relay update of the day: audit log, TURN limits, Caddy 2.11.9 (2026-12-24)

Build `v0.6.3-9-g186bf91`: hbbs `902639ee051da602`, hbbr `dacae065cee4d8d4`, tether-api
`70a81105873a96f9`, Caddy 2.11.9 `a563843e11cbce39` (from the official release, SHA-512 checked). Same
way and order, no relayed session open. Restore points `20261224-162847` (Oracle) and
`20261224-173008` (Hetzner); they put Caddy 2.10.2 back too. The new alert `AuditRecordsRefused` is
loaded on the monitoring node.

Checks before: `scripts/test-relay.sh` (hbbs 47, hbbr 21, tether-api 58 with 2 ignored, backup
failover), `scripts/test-deploy-relay.sh`, `relay-gate-e2e.mjs` with two released 0.6.3 apps (all
passed). After, on both: hashes as above, services active without restarts, the certificate still
served, a client registered again, the same public answers as before, a 40 KB request head answered
`431` (backup). Caddy uses 55 to 57 MB (before: 60 to 64 MB) with the few clients there are; its
memory per connection under load was not measured for 2.11.9 (2.11.7: see
[proxy-benchmark.md](proxy-benchmark.md)). Not checked: a session through the public relays, TURN
with real apps, TetherQS and Tether Manage against the new build.

## Relay of 0.7.0 deployed (2026-12-25)

Build `v0.6.4-160-g5140c8b`: hbbs `c0664b4764f7ef05`, hbbr `a1ede1bf50f47c20`, tether-api
`0b1e9e6386e40f21`, Caddy 2.11.9 unchanged. Same way and order, no relayed session open. New on both: the
daily backup (`tether-backup.timer`, `/var/backups/tether-relay`, only on the relay itself: copy it
elsewhere as docs/deployment.md says). Restore points `20261225-044427` (Oracle) and `20261225-054634`
(Hetzner). On the monitoring node the rules (`MonitorIndexExpiringSoon`) and the tether-api dashboard were
replaced; the old files are in the Hetzner restore point as `monitoring-*`.

Checks before: `scripts/test-relay.sh`, `scripts/test-version-skew.sh` against 0.6.4, backup and restore on
two empty Ubuntu 24.04, and `relay-gate-e2e.mjs` with two released 0.6.3 apps on these binaries (64 MB up
and down with equal bytes, reconnect after an hbbr restart). After, on both: hashes as above, services
active without restarts, no errors in the journal, the same public answers and key on both relays,
`/ws/id` and `/ws/relay` upgrade 101; sessions of 0.7.0 apps to a Mac that registers through them. Not
checked: TURN with real apps, Tether Manage against the new build.
