//! Network policy: every connection Tether makes leaves on TCP 443 as TLS/WebSocket, so it works
//! behind corporate proxies and zero-trust filters (e.g. Zscaler) that only allow HTTPS.
//!
//! - Rendezvous and relay run over `wss://<relay>/ws/id` and `wss://<relay>/ws/relay` (443).
//! - Direct paths (policy `network.direct`, default auto), raced against the relay; the key
//!   exchange is the same on every path, the first secured one wins:
//!   - LAN: the viewer asks the LAN for the host (UDP broadcast lookup) beside the relay request
//!     and tries a direct TCP connection.
//!   - WebRTC/ICE (IPv6 direct, NAT hole punching): offer/answer/candidates travel over the
//!     rendezvous WebSocket; STUN is the hbbs UDP port of our own relays. With a proxy ICE runs
//!     LAN-only (core `WebRTCStream::lan_only`: no STUN/TURN, private addresses only), so it
//!     never passes the proxy towards the internet; each side checks per connection.
//!   - No legacy RustDesk UDP/IPv6 punch: it needs plain UDP/TCP rendezvous instead of 443.
//! - Otherwise sessions are relayed (WebSocket mode forces relay); end-to-end encryption between the
//!   two peers is unchanged, the relay and any TLS-inspecting proxy only see ciphertext.
//! - The system proxy (env, Windows static/PAC/WPAD, macOS) is detected (proxy.rs) and used automatically;
//!   a proxy configured explicitly by the user still wins.

use std::time::Duration;

use hbb_common::config::{DEFAULT_SETTINGS, OVERWRITE_LOCAL_SETTINGS, OVERWRITE_SETTINGS};

/// Relay host compiled into this build (also used by hbb_common for the rendezvous server).
const RELAY: Option<&str> = option_env!("TETHER_SERVER");

pub fn apply() {
    let mut o = OVERWRITE_SETTINGS.write().unwrap();
    for (k, v) in enforced(RELAY) {
        o.insert(k, v);
    }
    // Every role, before policy (apply_direct adds policy servers): never the public STUN defaults.
    o.insert("ice-servers".to_owned(), stun_servers(&hbb_common::config::own_rendezvous_servers()));
    drop(o);
    let mut l = OVERWRITE_LOCAL_SETTINGS.write().unwrap();
    for k in ["enable-webrtc", "enable-udp-punch", "enable-ipv6-punch"] {
        // enable-webrtc follows policy network.direct (apply_direct).
        l.insert(k.to_owned(), "N".to_owned());
    }
    drop(l);
    refresh_system_proxy();
    // Laptops move between office, home and VPN: keep the detected proxy current.
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(60));
        refresh_system_proxy();
    });
}

/// Windows firewall rule the installer creates for the direct listener (hooks.nsh).
const FIREWALL_RULE: &str = crate::APP_NAME;

/// Policy `network.direct`: `auto` races direct paths (LAN) beside the relay, `off` keeps every
/// session on the relay. The host side listens only where that raises no firewall prompt.
pub fn apply_direct(mode: &str) {
    let on = mode != "off";
    let listen = on && host_may_listen(FIREWALL_RULE);
    let mut o = OVERWRITE_SETTINGS.write().unwrap();
    o.insert("tether-direct".to_owned(), if on { "Y" } else { "N" }.to_owned());
    o.insert("direct-server".to_owned(), if listen { "Y" } else { "N" }.to_owned());
    o.insert("ice-servers".to_owned(), stun_servers(&hbb_common::config::own_rendezvous_servers()));
    drop(o);
    let mut l = OVERWRITE_LOCAL_SETTINGS.write().unwrap();
    l.insert("enable-webrtc".to_owned(), if on { "Y" } else { "N" }.to_owned());
    // Seconds a ready relay waits for a WebRTC attempt still in flight (core default 2.5 s).
    l.insert("relay-fallback-delay".to_owned(), RELAY_HOLD_SECS.to_owned());
}

/// See `apply_direct`: long enough for ICE + DTLS after the relay is ready, short enough that a
/// network that drops UDP costs little.
const RELAY_HOLD_SECS: &str = "0.4";

/// STUN on the hbbs UDP port (21116) of every rendezvous server: our own servers only, so no
/// third party sees who connects (the core's public defaults apply only when this is empty).
fn stun_servers(servers: &[String]) -> String {
    servers
        .iter()
        .map(|s| tether_trust::policy::server_host(s.trim()))
        .filter(|h| !h.is_empty())
        .map(|h| format!("stun:{h}:21116"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Whether the host can listen for direct connections without a firewall prompt: on Windows an
/// inbound rule named `rule` must exist (the installer adds it, admins add one for TetherQS); on
/// macOS the application firewall must be off. Checked once per process.
pub fn host_may_listen(rule: &str) -> bool {
    static MAY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *MAY.get_or_init(|| {
        let ok = may_listen(rule);
        hbb_common::log::info!("direct listener allowed: {ok}");
        ok
    })
}

#[cfg(windows)]
fn may_listen(rule: &str) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("netsh")
        .args(["advfirewall", "firewall", "show", "rule", &format!("name={rule}"), "dir=in"])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn may_listen(_rule: &str) -> bool {
    std::process::Command::new("/usr/libexec/ApplicationFirewall/socketfilterfw")
        .arg("--getglobalstate")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("disabled"))
        .unwrap_or(false)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn may_listen(_rule: &str) -> bool {
    true
}

/// Settings forced for every process role.
fn enforced(relay: Option<&str>) -> Vec<(String, String)> {
    let mut v = vec![
        ("allow-websocket", "Y".to_owned()),
        ("disable-udp", "Y".to_owned()),
        ("enable-lan-discovery", "N".to_owned()),
        // Off until the policy is applied (apply_direct).
        ("direct-server", "N".to_owned()),
        ("tether-direct", "N".to_owned()),
    ];
    // `TETHER_SERVER` may list several servers; they all share the scheme, the first decides it.
    let first = relay.and_then(|h| h.split(',').next()).map(str::trim);
    if let Some(host) = first.map(tether_trust::policy::server_host).filter(|h| !h.is_empty()) {
        // hbb_common picks wss:// (TLS on 443) only when api-server is https.
        v.push(("api-server", format!("https://{host}")));
    }
    v.into_iter().map(|(k, val)| (k.to_owned(), val)).collect()
}

fn refresh_system_proxy() {
    let host = crate::policy::primary_host();
    let target = format!("https://{}/", if host.is_empty() { "example.com" } else { host });
    let detected = crate::proxy::detect_proxy(&target, librustdesk::platform::is_root(), false);
    let mut d = DEFAULT_SETTINGS.write().unwrap();
    match detected {
        Some(url) => {
            if d.get("proxy-url") != Some(&url) {
                hbb_common::log::info!("using system proxy {}", crate::diag::without_credentials(&url));
            }
            d.insert("proxy-url".to_owned(), url);
        }
        None => {
            if d.remove("proxy-url").is_some() {
                hbb_common::log::info!("system proxy removed, connecting directly");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn firewall_rule_is_the_app_name() {
        assert_eq!(FIREWALL_RULE, crate::APP_NAME);
        if env!("TETHER_INSTANCE").is_empty() {
            assert_eq!(FIREWALL_RULE, "Tether");
        }
    }

    #[test]
    fn stun_on_own_servers_only() {
        let v = ["a.example", "wss://k.example/ws/id", "1.2.3.4:21116", ""].map(String::from);
        assert_eq!(stun_servers(&v), "stun:a.example:21116,stun:k.example:21116,stun:1.2.3.4:21116");
    }

    #[test]
    fn enforces_443_only_settings() {
        let e: HashMap<_, _> = enforced(Some("relay.example.com")).into_iter().collect();
        assert_eq!(e["allow-websocket"], "Y");
        assert_eq!(e["disable-udp"], "Y");
        assert_eq!(e["enable-lan-discovery"], "N");
        assert_eq!(e["api-server"], "https://relay.example.com");
        let e: HashMap<_, _> = enforced(Some("relay.example.com:21116")).into_iter().collect();
        assert_eq!(e["api-server"], "https://relay.example.com");
        let e: HashMap<_, _> = enforced(Some("relay.example.com, relay2.example.com")).into_iter().collect();
        assert_eq!(e["api-server"], "https://relay.example.com");
    }
}
