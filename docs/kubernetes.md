# Tether relay on Kubernetes

Helm chart: `deploy/helm/tether-relay`. Same design as [relay-ha.md](relay-ha.md), with each pod
acting as a node:

```
client ──wss──► LB / ingress (TLS) ──► proxy (Caddy, Deployment ×2)
                                         /ws/id/<n>    → Service <rel>-hbbs-<n>  → pod hbbs-<n>
                                         /ws/id        → hbbs-0 (single-server clients)
                                         /ws/relay/<n> → Service <rel>-hbbr-<n>  → pod hbbr-<n>
                                         /readyz/relay/<n> → health port of pod hbbr-<n>
                                         /api, /q, /download, / → api pod's Caddy :8081
                                           → tether-api 127.0.0.1:21120 (optional, PVC)
hbbs-<n> -r "<publicUrl>/ws/relay/<i>|http://<rel>-hbbr-<i>:21121/readyz", for every i
```

**Why per-pod addressing.** hbbr pairs the two halves of a session only when both connect to the
same process. A host's RelayResponse has to reach the hbbs process that holds the viewer's
connection. Load balancing either one breaks sessions. So every pod is a separate server with a
stable URL:
- StatefulSets give stable ordinals.
- Each ordinal has its own Service with `publishNotReadyAddresses: true`, so a draining pod stays
  reachable for its open sessions and half-made pairs.
- The proxy maps the path ordinal to that Service. The mapping is a regex placeholder, so scaling
  never changes or restarts the proxy.

hbbs hands out full URLs (`wss://relay.example.com/ws/relay/1`). The client already uses
`ws(s)://` relay strings as they are (`check_port`/`check_ws`), and hosts reply to the hbbs URL
they registered with. For the client side see "Client requirements" below.

## Install

```bash
# Image: static musl binaries -> distroless (≈8 MB)
wsl -d Ubuntu-22.04 -e bash -lc 'bash scripts/build-relay.sh'        # binaries in ~/ha-build/bin
docker build -f server/Dockerfile.static -t <registry>/tether-relay:<tag> <dir with the binaries>

kubectl create namespace tether
kubectl -n tether create secret generic tether-relay-key --from-file=id_ed25519=/var/lib/tether/id_ed25519
helm -n tether install tether-relay deploy/helm/tether-relay \
  --set image.repository=<registry>/tether-relay --set image.tag=<tag> \
  --set publicUrl=wss://relay.example.com --set key.existingSecret=tether-relay-key \
  --set proxy.service.type=LoadBalancer --set proxy.tls.secretName=relay-example-com-tls \
  --set api.enabled=true --set api.adminPubKey=<Tether Manage admin public key>
```

Use the production key pair (the same as on the VMs) or clients will not trust the server.

## Values

| Key | Default | Meaning |
| --- | --- | --- |
| `publicUrl` | `wss://relay.example.com` | Base URL clients reach the proxy at; relay URLs handed out are `<publicUrl>/ws/relay/<n>`. Its host name is also what the api container gets as `RELAY_HOST`: tether-api accepts signed requests (v2) only for that name ([api.md](api.md#admin-endpoints-signed-requests)). |
| `key.existingSecret` / `key.privateKey` | – | Secret with key `id_ed25519`, or the key itself. Required. |
| `key.accept` | – | More public keys hbbs and hbbr accept (`KEYS_ACCEPT`, comma-separated) during a server key rotation ([key-rotation.md](key-rotation.md)). |
| `hbbs.replicas` | 2 | Independent rendezvous servers at `/ws/id/<n>`. |
| `hbbs.drainSeconds` | 2 | Not-ready time before a terminating hbbs exits. |
| `hbbs.extraRelays` | `[]` | Relays outside the cluster, `<address>[\|<health URL>]` (e.g. the VMs). |
| `hbbs.persistence.*` | on, 256Mi | Peer DB (ID → key binding) per pod. |
| `hbbr.replicas` | 2 | Relay pods at `/ws/relay/<n>`; ≥ 2 so one can drain. |
| `hbbr.drainSeconds` | 3600 | Drain window. `terminationGracePeriodSeconds` = drain + 30. |
| `hbbs.env` | `{}` | More settings of hbbs, e.g. `PEER_LOOKUP_FROM` (below). |
| `hbbr.env` | `{}` | `TOTAL_BANDWIDTH`, `SINGLE_BANDWIDTH`, `LIMIT_SPEED` (Mb/s). |
| `proxy.enabled` | true | Caddy front end. Off: use your own ingress (`examples/ingress-nginx.yaml`, timeouts 3600 s). |
| `proxy.service.*` | ClusterIP :80 | `LoadBalancer`/`NodePort`. TLS on `tlsPort` when `proxy.tls.secretName` is set (e.g. cert-manager); With `proxy.tls.secretName` set, the plain HTTP port answers only `/proxy-healthz` (200 `ok`) and redirects everything else to https with a 308: a load-balancer or ingress health check on that port must use the path `/proxy-healthz`, or check the TLS port instead. |
| `proxy.service.externalTrafficPolicy` | `""` (cluster default, `Cluster`) | `Local` (LoadBalancer/NodePort) keeps the client IP for the per-IP limits and the audit log; with `Cluster` the proxy sees a node's address. With `Local` the load balancer must health-check the nodes. **With `Cluster`** (and no `proxy.trustedProxies`) every per-IP limit becomes one limit for all clients behind a node: anyone sending 60 bad device requests a minute (failed signatures, unknown uuids) gets every device's health reports, enrolment and software lists `429` for the rest of that minute, 60 failed member signatures lock out every technician, and the session-audit posts (120 a minute) and new-device heartbeats (30 a minute) are capped for the whole cluster. Use `Local` with a LoadBalancer/NodePort service, or a load balancer that reports the client in `X-Forwarded-For` with `trustedProxies`. |
| `proxy.trustedProxies` | `[]` | Address ranges of a load balancer or ingress in front that hides the client IP and reports it in `X-Forwarded-For`, e.g. `["10.0.0.0/8"]`. Rendered as Caddy `trusted_proxies static …` with `trusted_proxies_strict`: the client is the last address a trusted proxy added, not the first in the header. Empty: the connecting peer is the client. Never list ranges clients can connect from: they could then name any address as theirs. |
| `api.enabled` | false | tether-api + file server sidecar on a PVC (`api.persistence.size` 5Gi; uploads need 2 GiB free). |
| `api.env` | `{}` | More settings of tether-api: `TETHER_SIG_V1`, `STATUS*`, `TEAM_*`, `AUDIT_*` ([api.md](api.md#storage-limits-and-settings)). Quote every value, numbers too (`TETHER_SIG_V1: "off"`; with `--set` use `--set-string`): YAML reads a bare `off` as false, so the chart refuses unquoted ones. `ADMIN_PUB_KEY` and `RELAY_HOST` come from `api.adminPubKey` and `publicUrl`. |
| `podDisruptionBudget.maxUnavailable` | 1 | For hbbs and hbbr (node drains evict one pod at a time). |
| `*.resources` | 50m/32Mi requests, 1 CPU/256Mi limits | Sized for small nodes; for 10 000 devices / 3 000 sessions use `examples/scale-10k.yaml` (hbbs 768Mi, proxy 3Gi, 4 hbbr; [scaling.md](scaling.md)). |

Pods run as non-root (65532) with a read-only root filesystem, all capabilities dropped (Caddy
keeps `NET_BIND_SERVICE`, which its binary needs to start) and RuntimeDefault seccomp.
Relays outside the cluster (an hbbs on a VM, a monitoring probe) check one hbbr pod at
`<publicUrl as https>/readyz/relay/<n>`: list it there as
`wss://relay.example.com/ws/relay/0|https://relay.example.com/readyz/relay/0`. It answers `200 ready
sessions=N`, 503 while the pod drains, 502 when it is down; every other `/readyz` path is 404.
Probes: `/readyz` (readiness, every 2 s) and `/healthz` (liveness) on the health ports
21121/21122. Pods prefer to spread over nodes (soft anti-affinity).
hbbs answers `/peer-pk/<id>` (the key it holds for an ID, read by tether-api for a Tether proof
enrolment) only to loopback and to `PEER_LOOKUP_FROM` (comma-separated CIDRs, unset in the chart):
tether-api runs in its own pod here, so set `hbbs.env.PEER_LOOKUP_FROM` to the api pods' range for that
enrolment, and keep it narrow, since anyone inside it can look up any ID's key. tether-api asks
`HBBS_PEER_URL`: the chart sets it to the health port of every hbbs pod (`http://<rel>-hbbs-0:21122`,
`…-1`, …), `api.env.HBBS_PEER_URL` replaces that ([api.md](api.md#storage-limits-and-settings)); the first
answer with a key wins. So `hbbs.env.PEER_LOOKUP_FROM` is the only setting this enrolment needs. It is plain HTTP: keep that path on loopback or a trusted private network,
since whoever can answer on it decides which ID a device is linked to. hbbs answers `404` to a relay
outside `PEER_LOOKUP_FROM`, so a range that misses the api pods shows as `409 tether id unknown to
this relay` on every such enrolment. The health port listens on IPv4 only, so an IPv6 range in
`PEER_LOOKUP_FROM` never matches.

Leave `HOST_KEYS` ([deployment.md](deployment.md#changed-device-keys-host_keys)) on its default `count`
here: hbbs and tether-api share no volume, so an approval from Tether Manage does not reach hbbs. A
Tether that is refused takes a new ID with its button *Use a new ID*.

The WebSocket ports (hbbs 21118, hbbr 21119) listen on 127.0.0.1 by default (`WS_BIND`), because
hbbs and hbbr take the client IP from `X-Forwarded-For`/`X-Real-IP`. The proxy runs in its own pod
here, so the chart sets `WS_BIND=0.0.0.0`: keep these ports on the cluster network (ClusterIP
Services, a NetworkPolicy if other workloads share the cluster), never on a LoadBalancer.

tether-api trusts `X-Forwarded-For` only from a loopback peer (its per-IP heartbeat, audit and
`/q/` limits). So every API request goes through the Caddy in the api pod (`<rel>-api:8081`),
which keeps the proxy pods' `X-Forwarded-For` (trusted: private ranges) and connects to tether-api
over loopback; the Service has no tether-api port. Before, the proxy sent `/api/*` to tether-api
directly and every client counted as the proxy pod's IP: 30 new devices per minute for the whole
cluster. A bring-your-own ingress points `/api` and `/q` at port 8081 too
(`examples/ingress-nginx.yaml`).

## Rollout procedure

- **hbbr** (`helm upgrade` or `kubectl -n tether rollout restart sts/tether-relay-hbbr`): one pod
  at a time, highest ordinal first. The terminating pod goes not-ready at once; every hbbs stops
  handing it out within 3 s. It keeps its sessions until they end or `drainSeconds` pass, then
  the next pod follows. A full rollout takes at most `replicas × drainSeconds`. To speed it up,
  delete a pod with a shorter `--grace-period`; its remaining sessions re-pair in tens of ms.
- **hbbs**: the rolling restart takes seconds. Relayed sessions do not depend on hbbs. Hosts stay
  reachable through the other hbbs pods and re-register.
- **proxy**: changes only with the Caddy version or its config. A proxy rollout cuts the
  WebSockets passing through the old pods; clients re-pair (measured ≤ 40 ms). Do it rarely.
- Scaling hbbr changes hbbs's relay list, so hbbs rolls; that is harmless (see above).
- Node maintenance: `kubectl drain` respects the PDBs (one hbbs and one hbbr pod at a time) and the
  pods' grace periods.

Silent node death: when a node dies without closing its connections, the relays on it are
re-paired through others as fast as the client detects the silence (measured 1.02 s with 1 s
detection). A **proxy** pod on the dead node is the weak spot. kube-proxy keeps routing new
connections to it until the node is NotReady and the endpoint is removed (about 40 s by default).
Clients behind a cloud LoadBalancer should use `externalTrafficPolicy: Local` with LB health
checks of a few seconds, so traffic only reaches nodes that are up. Keep `proxy.replicas` ≥ 2 on
different nodes.

## Measured (kind)

`tools/bench/results/k8s.json`, 2026-11-03: kind v0.33.0 (Kubernetes 1.37), 1 control plane and
2 workers on Docker Desktop. Chart values `deploy/kind/values-kind.yaml`: hbbs ×2, hbbr ×3
(drainSeconds 90), proxy ×2, api ×1.

The harness (`relay-harness`, a pod in the cluster) does what Tether clients do:
- hosts register over WebSocket with both hbbs pods (WS ping liveness, 2.5 s);
- the viewer races its PunchHoleRequest over both;
- both sides pair on the relay hbbs names, and the host streams 1 KiB frames every 20 ms;
- on a drop, or 1 s of silence, the viewer asks again and both re-pair.

Gap = time from the last frame on the old relay to the first frame on the new one, detection
included.

| Test | Sessions | Reconnects | Max gap |
| --- | --- | --- | --- |
| a1 hbbr `rollout restart` (57 s) during churn of 30 s sessions | 30 | **0** | 0 |
| a2 hbbs `rollout restart` (7 s) during churn of 20 s sessions | 30 | **0** | 0 |
| a3 proxy rollout during live sessions | 6 | 3 | **40 ms** |
| b1 `delete pod hbbr-1 --grace-period=0 --force` with live streams | 6 | 2 | **39 ms** |
| b2 `delete pod hbbr-2 --grace-period=15` (session outlives the grace) | 6 | 2 | **20 ms** (not-ready at once, kept streaming 15 s) |
| b3a worker node frozen (`docker pause`; hbbr-0, hbbr-1, hbbs-0), proxies on the other node | 6 | 5 | **1.02 s** (1 s detection + ~20 ms) |
| b3 same, with one proxy pod on the frozen node | 6 | 4 | 43.7 s (stale kube-proxy endpoint, see above) |

Relay latency inside the cluster: p50 0.3 ms. Within one connection, frames never stopped for
more than 73 ms during any rollout.

Reproduce:

```bash
kind.exe create cluster --config deploy/kind/kind-config.yaml        # proxy at http://localhost:18080
bash deploy/kind/rebuild-image.sh ha4                                # WSL build + image + kind load
kubectl create namespace tether
helm -n tether install tether-relay deploy/helm/tether-relay -f deploy/kind/values-kind.yaml --set image.tag=ha4
bash deploy/kind/harness.sh a1 sessions=6 seconds=150 session_seconds=30 &&
  sleep 10 && kubectl -n tether rollout restart sts/tether-relay-hbbr
kubectl -n tether logs a1        # JSON report once the pod has finished
```

## Client requirements (Tether client)

1. A rendezvous server entry can be a full URL (`wss://relay.example.com/ws/id/1`). It is used
   as-is, and the host sends its RelayResponse to the same entry.
2. Relay strings from hbbs can be `wss://…/ws/relay/<n>`; do not rewrite them. The route racer's
   port-80 fallback should treat a URL entry's host as "own".
3. The `relay-server` option must stay empty, otherwise the client ignores hbbs's relay choice.
   Every URL must be `wss://`: Tether refuses plain `ws://` to anything but loopback.
4. Liveness: WebSocket ping about every 1 s on rendezvous and relay connections, dead after
   about 2 s. hbbs and hbbr answer pings.
5. On relay drop, or when a relay closes right after `RequestRelay` (it is draining), ask again
   at once (race all hbbs) and re-pair.
