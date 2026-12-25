//! The system proxy of this PC: environment, Windows (static, PAC, WPAD, machine) and macOS.
//! Shared: Tether Manage includes this file with `#[path]`, so it uses nothing of the core.

use std::collections::HashMap;

/// Proxy URL (`http://host:port`) for reaching `target`, or None for a direct connection. May block
/// for seconds (PAC, WPAD). `service`: this process runs as the Windows service. `exceptions`: also
/// None when `NO_PROXY` or the exceptions of the Windows proxy settings name the host.
pub fn detect_proxy(target: &str, service: bool, exceptions: bool) -> Option<String> {
    let env = |k: &str| std::env::var(k).ok();
    let host = if exceptions { host_of(target) } else { "" };
    if ["NO_PROXY", "no_proxy"].iter().find_map(|k| env(k)).is_some_and(|l| in_no_proxy(&l, host)) {
        return None;
    }
    from_env(env).or_else(|| platform_proxy(target, service, host))
}

/// The host in `scheme://host[:port]/…`.
fn host_of(target: &str) -> &str {
    let at = target.split("://").last().unwrap_or_default().split('/').next().unwrap_or_default();
    at.rsplit_once(':').filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit())).map_or(at, |(h, _)| h)
}

/// `host` matches `pattern`, where `*` stands for any text.
fn glob(pattern: &str, host: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern.eq_ignore_ascii_case(host),
        Some((head, tail)) => host.get(..head.len()).is_some_and(|h| h.eq_ignore_ascii_case(head)) && (head.len()..=host.len()).any(|i| host.get(i..).is_some_and(|r| glob(tail, r))),
    }
}

/// `NO_PROXY`: names (each with its subdomains), addresses and networks, separated by commas.
fn in_no_proxy(list: &str, host: &str) -> bool {
    // shortcut: IPv4 networks only; add IPv6 ones when a relay is entered by such an address.
    let in_net = |e: &str| {
        let (net, bits) = e.split_once('/')?;
        let (net, ip, bits) = (net.parse::<std::net::Ipv4Addr>().ok()?, host.parse::<std::net::Ipv4Addr>().ok()?, bits.parse::<u32>().ok().filter(|b| *b <= 32)?);
        Some((u32::from(net) ^ u32::from(ip)).checked_shr(32 - bits).unwrap_or(0) == 0)
    };
    !host.is_empty() && list.split(',').map(|e| e.trim().trim_start_matches('.')).filter(|e| !e.is_empty()).any(|e| glob(e, host) || glob(&format!("*.{e}"), host) || in_net(e) == Some(true))
}

/// The exceptions of the Windows proxy settings: `*.corp.example;10.*;<local>`.
#[cfg_attr(not(windows), allow(dead_code))]
fn in_bypass(list: &str, host: &str) -> bool {
    !host.is_empty()
        && list.split([';', ',']).flat_map(str::split_whitespace).any(|e| {
            let e = e.strip_prefix("https://").unwrap_or(e);
            glob(e.strip_suffix(":443").unwrap_or(e), host) || (e.eq_ignore_ascii_case("<local>") && !host.contains('.'))
        })
}

fn from_env(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .filter_map(|k| get(k))
        .map(|v| v.trim().to_owned())
        .find(|v| !v.is_empty())
        .map(|v| normalize(&v))
}

/// `host:port` or `scheme://host:port` → `scheme://host:port` (http by default).
fn normalize(p: &str) -> String {
    let p = p.trim().trim_end_matches('/');
    if p.contains("://") {
        p.to_owned()
    } else {
        format!("http://{p}")
    }
}

/// Parse a WinHTTP/IE proxy list: `host:port`, or `http=a:1;https=b:2`, possibly several entries
/// separated by `;` or whitespace. Prefers the https entry, then a scheme-less one, then http.
fn parse_proxy_list(list: &str) -> Option<String> {
    let mut by_scheme: HashMap<String, String> = HashMap::new();
    let mut plain = None;
    for entry in list.split([';', ' ', '\t']).map(str::trim).filter(|e| !e.is_empty()) {
        // PAC-style keywords ("PROXY host:port; DIRECT") arrive as separate tokens.
        if ["DIRECT", "PROXY", "HTTPS", "HTTP", "SOCKS", "SOCKS5"].iter().any(|k| entry.eq_ignore_ascii_case(k)) {
            continue;
        }
        match entry.split_once('=') {
            Some((scheme, addr)) => {
                by_scheme.insert(scheme.to_ascii_lowercase(), addr.to_owned());
            }
            None if plain.is_none() => plain = Some(entry.to_owned()),
            None => {}
        }
    }
    by_scheme
        .remove("https")
        .or(plain)
        .or_else(|| by_scheme.remove("http"))
        .map(|p| normalize(&p))
}

#[cfg(windows)]
fn platform_proxy(target: &str, service: bool, host: &str) -> Option<String> {
    // The service (LocalSystem) has no IE settings of its own: like other Windows services it also
    // honours the machine WinHTTP proxy (`netsh winhttp set proxy`, GPO). User apps are unchanged.
    winhttp::proxy_for(target, host).or_else(|| if service { winhttp::machine_proxy() } else { None })
}

#[cfg(target_os = "macos")]
fn platform_proxy(_target: &str, _service: bool, _host: &str) -> Option<String> {
    // shortcut: static HTTPS proxy only (a PAC/WPAD-only network goes direct); PAC needs
    // CFNetwork. Upgrade when a customer's Macs show `ProxyAutoConfigEnable : 1` in `scutil --proxy`.
    let out = std::process::Command::new("/usr/sbin/scutil").arg("--proxy").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let get = |k: &str| {
        text.lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix(k).and_then(|r| r.trim().strip_prefix(':')).map(|v| v.trim().to_owned()))
    };
    if get("HTTPSEnable").as_deref() != Some("1") {
        return None;
    }
    Some(format!("http://{}:{}", get("HTTPSProxy")?, get("HTTPSPort").unwrap_or_else(|| "8080".into())))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_proxy(_target: &str, _service: bool, _host: &str) -> Option<String> {
    None
}

#[cfg(windows)]
mod winhttp {
    //! WinHTTP resolves exactly what browsers use: IE/Edge static proxy, PAC URL, and WPAD.
    use windows_sys::Win32::{
        Foundation::GlobalFree,
        Networking::WinHttp::*,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn take(p: *mut u16) -> Option<String> {
        if p.is_null() {
            return None;
        }
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        GlobalFree(p as _);
        Some(s)
    }

    /// `host`: directly when the exceptions of a set proxy name it ("": they are not looked at).
    pub fn proxy_for(target: &str, host: &str) -> Option<String> {
        unsafe {
            let mut ie: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = std::mem::zeroed();
            let have_ie = WinHttpGetIEProxyConfigForCurrentUser(&mut ie) != 0;
            let static_proxy = if have_ie { take(ie.lpszProxy) } else { None };
            let pac_url = if have_ie { take(ie.lpszAutoConfigUrl) } else { None };
            let bypass = if have_ie { take(ie.lpszProxyBypass) } else { None };
            let auto_detect = have_ie && ie.fAutoDetect != 0;

            if pac_url.is_some() || auto_detect {
                if let Some(p) = resolve_pac(target, pac_url.as_deref(), auto_detect) {
                    return Some(p);
                }
            }
            static_proxy.filter(|_| !bypass.is_some_and(|b| super::in_bypass(&b, host))).as_deref().and_then(super::parse_proxy_list)
        }
    }

    /// Machine-wide WinHTTP default proxy (`netsh winhttp show proxy`), None for direct access.
    pub fn machine_proxy() -> Option<String> {
        unsafe {
            let mut info: WINHTTP_PROXY_INFO = std::mem::zeroed();
            if WinHttpGetDefaultProxyConfiguration(&mut info) == 0 {
                return None;
            }
            let list = take(info.lpszProxy);
            let _ = take(info.lpszProxyBypass);
            if info.dwAccessType != WINHTTP_ACCESS_TYPE_NAMED_PROXY {
                return None;
            }
            list.as_deref().and_then(super::parse_proxy_list)
        }
    }

    pub(super) unsafe fn resolve_pac(target: &str, pac_url: Option<&str>, auto_detect: bool) -> Option<String> {
        let agent = wide("Tether");
        let session = WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, std::ptr::null(), std::ptr::null(), 0);
        if session.is_null() {
            return None;
        }
        // PAC/WPAD can hang on broken networks; never block startup for long.
        WinHttpSetTimeouts(session, 3000, 3000, 3000, 3000);
        let url = wide(target);
        let pac = pac_url.map(wide);
        let mut opts: WINHTTP_AUTOPROXY_OPTIONS = std::mem::zeroed();
        opts.fAutoLogonIfChallenged = 1;
        if let Some(pac) = &pac {
            opts.dwFlags = WINHTTP_AUTOPROXY_CONFIG_URL;
            opts.lpszAutoConfigUrl = pac.as_ptr();
        } else if auto_detect {
            opts.dwFlags = WINHTTP_AUTOPROXY_AUTO_DETECT;
            opts.dwAutoDetectFlags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
        }
        let mut info: WINHTTP_PROXY_INFO = std::mem::zeroed();
        let ok = WinHttpGetProxyForUrl(session, url.as_ptr(), &mut opts, &mut info) != 0;
        WinHttpCloseHandle(session);
        if !ok {
            return None;
        }
        let list = take(info.lpszProxy);
        let _ = take(info.lpszProxyBypass);
        if info.dwAccessType == WINHTTP_ACCESS_TYPE_NO_PROXY {
            return None;
        }
        list.as_deref().and_then(super::parse_proxy_list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proxy_lists() {
        assert_eq!(parse_proxy_list("proxy.corp:8080").as_deref(), Some("http://proxy.corp:8080"));
        assert_eq!(parse_proxy_list("http=a:3128;https=b:8443").as_deref(), Some("http://b:8443"));
        assert_eq!(parse_proxy_list("http=a:3128").as_deref(), Some("http://a:3128"));
        assert_eq!(parse_proxy_list("PROXY gw.zscaler.net:80; DIRECT").as_deref(), Some("http://gw.zscaler.net:80"));
        assert_eq!(parse_proxy_list("DIRECT"), None);
        assert_eq!(parse_proxy_list(""), None);
    }

    #[test]
    fn env_proxy_wins_and_is_normalized() {
        let env = |k: &str| (k == "https_proxy").then(|| "corp-proxy:3128".to_owned());
        assert_eq!(from_env(env).as_deref(), Some("http://corp-proxy:3128"));
        assert_eq!(from_env(|_| None), None);
    }

    #[test]
    fn exceptions_name_hosts() {
        assert_eq!(["https://Relay.example/", "https://relay.example:8443/x", "https://10.1.2.3"].map(host_of), ["Relay.example", "relay.example", "10.1.2.3"]);
        for list in ["relay.corp.example", "a.example, .corp.example", "corp.example", "*.corp.example", "*", "RELAY.corp.example"] {
            assert!(in_no_proxy(list, "relay.corp.example"), "{list}");
        }
        for list in ["", ",", "orp.example", "x.relay.corp.example", "10.0.0.0/8"] {
            assert!(!in_no_proxy(list, "relay.corp.example"), "{list}");
        }
        assert!(in_no_proxy("10.0.0.0/8", "10.1.2.3") && in_no_proxy("0.0.0.0/0", "10.1.2.3") && !in_no_proxy("10.0.0.0/16", "10.1.2.3") && !in_no_proxy("10.0.0.0/99", "10.1.2.3"));
        for list in ["*.corp.example;<local>", "a.example relay.corp.example", "https://relay.corp.example:443", "relay.*.example"] {
            assert!(in_bypass(list, "relay.corp.example"), "{list}");
        }
        assert!(!in_bypass("corp.example;<local>;*.example.com", "relay.corp.example") && in_bypass("10.*;<local>", "relay") && in_bypass("10.*", "10.1.2.3"));
        assert!(!in_no_proxy("*", "") && !in_bypass("*;<local>", ""), "not asked for");
    }

    #[cfg(windows)]
    #[test]
    fn machine_proxy_is_a_proxy_url_or_direct() {
        // Whatever this machine has configured: direct (None) or a normalized URL, never garbage.
        if let Some(p) = winhttp::machine_proxy() {
            assert!(p.contains("://"), "{p}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_pac_file_names_the_proxy_of_an_address() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/proxy.pac", l.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let _ = s.read(&mut [0; 2048]);
                let pac = r#"function FindProxyForURL(url, host) { return host == "relay.example" ? "PROXY gw.example:3128" : "DIRECT"; }"#;
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{pac}", pac.len());
            }
        });
        assert_eq!(unsafe { winhttp::resolve_pac("https://relay.example/", Some(&url), false) }.as_deref(), Some("http://gw.example:3128"));
        assert_eq!(unsafe { winhttp::resolve_pac("https://other.example/", Some(&url), false) }, None);
    }
}
