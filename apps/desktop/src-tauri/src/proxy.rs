//! The system proxy of this PC: environment, Windows (static, PAC, WPAD, machine) and macOS (static,
//! PAC). Of several the first that lets this PC through is used, and one that asks for a sign-in gets
//! the Windows account's (mod `sign_in`).
//! Shared: TetherQS and Tether Manage include this file with `#[path]`, so it uses nothing of the core.

use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use reqwest::Url;

/// The proxies the settings name for one address, best first.
#[derive(Default, PartialEq)]
struct Proxies {
    list: Vec<String>,
    /// Somebody set them up. Not so with WPAD: any device of the network can announce a proxy, so
    /// Windows signs in at none of those.
    set: bool,
    /// A PAC file can name others, but was not run yet.
    later: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Answer {
    /// It lets this PC through, or does not say so in time.
    Open,
    /// It wants a sign-in that this PC cannot give.
    SignIn,
    /// Gone, or it refuses the address.
    No,
}

impl Answer {
    /// Of the status a proxy gave a CONNECT.
    fn of(status: Result<u16, &io::Error>) -> Self {
        match status {
            Ok(200..=299) => Answer::Open,
            Ok(407) => Answer::SignIn,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Answer::Open,
            _ => Answer::No,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Found {
    /// May carry a user name and password: `real` and the caller's `without_credentials` before it is shown.
    pub url: String,
    pub answer: Answer,
}

/// Proxy for reaching `target`, or None for a direct connection. May block for seconds (PAC, WPAD,
/// a proxy that is gone). `service`: this process runs as the Windows service. `exceptions`: also
/// None when `NO_PROXY` or the exceptions of the Windows proxy settings name the host.
#[allow(dead_code)] // Manage only
pub fn detect_proxy(target: &str, service: bool, exceptions: bool) -> Option<Found> {
    choose(&proxies(target, service, exceptions, true), target)
}

/// Tells `set` the proxy for `target()`, once before it returns and then whenever it changes (a laptop
/// moves between office, home and VPN). `failing`: the last connection through the proxy did not work.
#[allow(dead_code)] // not in Manage
pub fn watch(target: fn() -> String, service: bool, failing: fn() -> bool, set: fn(Option<&Found>)) {
    watch_with(move |wait| proxies(&target(), service, false, wait), target, failing, set)
}

/// `look(false)`: what is known without waiting for a PAC file (macOS).
fn watch_with(look: impl Fn(bool) -> Proxies + Send + 'static, target: fn() -> String, failing: fn() -> bool, set: fn(Option<&Found>)) {
    let mut seen = look(false);
    let wait = seen.later || !seen.list.is_empty();
    let first = seen.list.first().map(|url| Found { url: url.clone(), answer: Answer::Open });
    set(first.as_ref());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if seen.later {
            seen = look(true);
        }
        let mut found = choose(&seen, &target());
        set(found.as_ref());
        let _ = tx.send(());
        loop {
            std::thread::sleep(Duration::from_secs(60));
            let now = look(true);
            // One that works is not asked again and again: many PCs share it.
            if now != seen || failing() || found.as_ref().is_some_and(|f| f.answer != Answer::Open) {
                found = choose(&now, &target());
                seen = now;
            }
            set(found.as_ref());
        }
    });
    // The first connection should already go through the right one; a dead proxy or PAC server does not hold up the start.
    if wait {
        let _ = rx.recv_timeout(Duration::from_millis(500));
    }
}

/// What the user must know about the proxy: "sign-in" (it wants one), "pac" (the Mac's automatic proxy
/// configuration cannot be read), "wpad" (the Mac looks for a proxy by itself, which is not supported), "".
#[allow(dead_code)] // not in Manage
pub fn notice(found: Option<&Found>) -> &'static str {
    match found {
        Some(f) if f.answer == Answer::SignIn => "sign-in",
        Some(_) => "",
        None => *MAC_NOTE.lock().unwrap(),
    }
}

static MAC_NOTE: std::sync::Mutex<&'static str> = std::sync::Mutex::new("");

/// The proxy behind `url`: another one when this process signs in there (mod `sign_in`).
#[allow(dead_code)] // not in Manage
pub fn real(url: &str) -> String {
    #[cfg(windows)]
    if let Some(p) = sign_in::behind(url) {
        return p;
    }
    url.to_owned()
}

fn proxies(target: &str, service: bool, exceptions: bool, wait: bool) -> Proxies {
    let env = |k: &str| std::env::var(k).ok();
    let host = if exceptions { host_of(target) } else { "" };
    if ["NO_PROXY", "no_proxy"].iter().find_map(|k| env(k)).is_some_and(|l| in_no_proxy(&l, host)) {
        return Proxies::default();
    }
    match from_env(env) {
        Some(p) => Proxies { list: vec![p], set: true, later: false },
        None => platform_proxies(target, service, host, wait),
    }
}

/// The first proxy that lets this PC through to `target`; else one that wants a sign-in; else the first.
fn choose(p: &Proxies, target: &str) -> Option<Found> {
    let mut best: Option<Found> = None;
    for url in &p.list {
        let f = ask(url, target, p.set);
        if f.answer == Answer::Open {
            return Some(f);
        }
        if best.as_ref().is_none_or(|b| b.answer == Answer::No && f.answer == Answer::SignIn) {
            best = Some(f);
        }
    }
    best
}

fn ask(proxy: &str, target: &str, set: bool) -> Found {
    let is = |answer| Found { url: proxy.to_owned(), answer };
    let (Ok(p), Ok(t)) = (Url::parse(proxy), Url::parse(target)) else { return is(Answer::No) };
    let Some(mut s) = dial(&p) else { return is(Answer::No) };
    if p.scheme() != "http" {
        return is(Answer::Open); // TLS or SOCKS up to the proxy: only that it is there is seen here
    }
    let to = format!("{}:{}", t.host_str().unwrap_or_default(), t.port_or_known_default().unwrap_or(443));
    let r = connect(&mut s, &to, basic(&p).as_deref());
    let answer = Answer::of(r.as_ref().map(|r| r.code));
    #[cfg(windows)]
    if let (Answer::SignIn, Ok(r), true) = (answer, &r, set && p.username().is_empty()) {
        return sign_in::start(&p, &to, &r.offers).unwrap_or(is(answer));
    }
    let _ = set;
    is(answer)
}

fn dial(proxy: &Url) -> Option<TcpStream> {
    let port = if proxy.scheme() == "socks5" { 1080 } else { 80 };
    let addrs = proxy.socket_addrs(|| Some(port)).ok()?;
    let s = addrs.iter().take(2).find_map(|a| TcpStream::connect_timeout(a, Duration::from_secs(1)).ok())?;
    s.set_nodelay(true).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    Some(s)
}

/// `Basic …` from the user name and password in the address.
fn basic(proxy: &Url) -> Option<String> {
    let [user, password] = [proxy.username(), proxy.password().unwrap_or_default()].map(decoded);
    (!user.is_empty() || !password.is_empty()).then(|| format!("Basic {}", B64.encode([&user[..], b":", &password[..]].concat())))
}

/// `%40` → `@`.
fn decoded(s: &str) -> Vec<u8> {
    let (mut out, mut rest) = (Vec::new(), s.as_bytes());
    while let [c, tail @ ..] = rest {
        let hex = tail.get(..2).filter(|_| *c == b'%').and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(*c));
        rest = &tail[if hex.is_some() { 2 } else { 0 }..];
    }
    out
}

struct Reply {
    code: u16,
    /// The sign-in methods it offers (`Proxy-Authenticate`).
    #[cfg_attr(not(windows), allow(dead_code))]
    offers: Vec<String>,
}

fn connect(s: &mut TcpStream, to: &str, auth: Option<&str>) -> io::Result<Reply> {
    let auth = auth.map(|a| format!("Proxy-Authorization: {a}\r\n")).unwrap_or_default();
    s.write_all(format!("CONNECT {to} HTTP/1.1\r\nHost: {to}\r\n{auth}Proxy-Connection: Keep-Alive\r\n\r\n").as_bytes())?;
    let head = read_head(s)?;
    let code = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or(ErrorKind::InvalidData)?;
    let all = |name: &str| head.lines().filter_map(|l| l.split_once(':')).filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_owned()).collect::<Vec<_>>();
    if code == 407 {
        // Its page, so that a second request on this connection finds its own answer.
        // shortcut: only with a Content-Length; read chunks when a proxy that signs in sends its page so.
        let len = all("Content-Length").first().and_then(|n| n.parse().ok()).unwrap_or(0u64);
        io::copy(&mut s.take(len.min(1 << 20)), &mut io::sink())?;
    }
    Ok(Reply { code, offers: all("Proxy-Authenticate") })
}

/// Up to the empty line and not a byte further: what follows belongs to the tunnel.
fn read_head(s: &mut TcpStream) -> io::Result<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0];
        if head.len() > 64 << 10 {
            return Err(ErrorKind::InvalidData.into());
        }
        s.read_exact(&mut b)?;
        head.push(b[0]);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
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
/// separated by `;` or whitespace. The https entries, else the scheme-less ones, else the http ones.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_proxy_list(list: &str) -> Vec<String> {
    let (mut https, mut plain, mut http) = (Vec::new(), Vec::new(), Vec::new());
    for entry in list.split([';', ' ', '\t']).map(str::trim).filter(|e| !e.is_empty()) {
        // PAC-style keywords ("PROXY host:port; DIRECT") arrive as separate tokens.
        if ["DIRECT", "PROXY", "HTTPS", "HTTP", "SOCKS", "SOCKS5"].iter().any(|k| entry.eq_ignore_ascii_case(k)) {
            continue;
        }
        match entry.split_once('=') {
            Some((s, addr)) if s.eq_ignore_ascii_case("https") => https.push(normalize(addr)),
            Some((s, addr)) if s.eq_ignore_ascii_case("http") => http.push(normalize(addr)),
            Some(_) => {}
            None => plain.push(normalize(entry)),
        }
    }
    [https, plain, http].into_iter().find(|l| !l.is_empty()).unwrap_or_default()
}

#[cfg(windows)]
fn platform_proxies(target: &str, service: bool, host: &str, _wait: bool) -> Proxies {
    // The service (LocalSystem) has no IE settings of its own: like other Windows services it also
    // honours the machine WinHTTP proxy (`netsh winhttp set proxy`, GPO). User apps are unchanged.
    let p = winhttp::proxies_for(target, host);
    if p.list.is_empty() && service {
        return Proxies { list: winhttp::machine_proxies(), set: true, later: false };
    }
    p
}

#[cfg(target_os = "macos")]
fn platform_proxies(target: &str, _service: bool, _host: &str, wait: bool) -> Proxies {
    let out = std::process::Command::new("/usr/sbin/scutil").arg("--proxy").output();
    let s = mac_settings(&out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default());
    let later = s.pac.is_some() && !wait;
    let pac = s.pac.as_deref().filter(|_| wait).and_then(|p| pac::proxies_for(target, p));
    *MAC_NOTE.lock().unwrap() = if later { "" } else if s.pac.is_some() && pac.is_none() { "pac" } else if s.pac.is_none() && s.wpad { "wpad" } else { "" };
    Proxies { list: pac.unwrap_or_else(|| s.fixed.into_iter().collect()), set: true, later }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn platform_proxies(_target: &str, _service: bool, _host: &str, _wait: bool) -> Proxies {
    Proxies::default()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, PartialEq)]
struct MacSettings {
    fixed: Option<String>,
    /// Address of the PAC file.
    pac: Option<String>,
    // shortcut: seen, not used (WPAD would hold up the start of every Mac that has it on without need);
    // resolve it when a network offers Macs nothing else.
    wpad: bool,
}

/// From `scutil --proxy`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_settings(text: &str) -> MacSettings {
    let get = |k: &str| {
        text.lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix(k).and_then(|r| r.trim().strip_prefix(':')).map(|v| v.trim().to_owned()))
    };
    let on = |k: &str| get(k).as_deref() == Some("1");
    MacSettings {
        fixed: get("HTTPSProxy").filter(|_| on("HTTPSEnable")).map(|h| format!("http://{h}:{}", get("HTTPSPort").unwrap_or_else(|| "8080".into()))),
        pac: get("ProxyAutoConfigURLString").filter(|_| on("ProxyAutoConfigEnable")),
        wpad: on("ProxyAutoDiscoveryEnable"),
    }
}

#[cfg(target_os = "macos")]
mod pac {
    //! macOS runs the PAC file itself (CFNetwork).
    #![allow(non_upper_case_globals)]
    use std::ffi::{c_char, c_void, CStr};

    type Ref = *const c_void;
    const UTF8: u32 = 0x0800_0100;
    const SINT32: isize = 3;

    /// CFStreamClientContext
    #[repr(C)]
    struct Client {
        version: isize,
        info: *mut c_void,
        retain: *const c_void,
        release: *const c_void,
        describe: *const c_void,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(r: Ref);
        fn CFRetain(r: Ref) -> Ref;
        fn CFEqual(a: Ref, b: Ref) -> u8;
        fn CFURLCreateWithBytes(alloc: Ref, bytes: *const u8, len: isize, encoding: u32, base: Ref) -> Ref;
        fn CFArrayGetCount(a: Ref) -> isize;
        fn CFArrayGetValueAtIndex(a: Ref, i: isize) -> Ref;
        fn CFDictionaryGetValue(d: Ref, key: Ref) -> Ref;
        fn CFStringCreateWithCString(alloc: Ref, s: *const c_char, encoding: u32) -> Ref;
        fn CFStringGetCString(s: Ref, buf: *mut c_char, size: isize, encoding: u32) -> u8;
        fn CFNumberGetValue(n: Ref, kind: isize, out: *mut c_void) -> u8;
        fn CFRunLoopGetCurrent() -> Ref;
        fn CFRunLoopAddSource(l: Ref, source: Ref, mode: Ref);
        fn CFRunLoopRunInMode(mode: Ref, seconds: f64, return_after_source: u8) -> i32;
        fn CFRunLoopStop(l: Ref);
        fn CFRunLoopSourceInvalidate(source: Ref);
    }

    #[link(name = "CFNetwork", kind = "framework")]
    extern "C" {
        static kCFProxyTypeKey: Ref;
        static kCFProxyTypeHTTP: Ref;
        static kCFProxyTypeHTTPS: Ref;
        static kCFProxyHostNameKey: Ref;
        static kCFProxyPortNumberKey: Ref;
        fn CFNetworkExecuteProxyAutoConfigurationURL(pac: Ref, target: Ref, done: extern "C" fn(*mut c_void, Ref, Ref), client: *mut Client) -> Ref;
    }

    extern "C" fn done(info: *mut c_void, list: Ref, _error: Ref) {
        unsafe {
            if !list.is_null() {
                *(info as *mut Ref) = CFRetain(list);
            }
            CFRunLoopStop(CFRunLoopGetCurrent());
        }
    }

    unsafe fn url(s: &str) -> Ref {
        CFURLCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, std::ptr::null())
    }

    /// None: the file could not be read or run. An empty list: directly.
    pub fn proxies_for(target: &str, pac: &str) -> Option<Vec<String>> {
        unsafe {
            let (pac, target) = (url(pac), url(target));
            let mode = CFStringCreateWithCString(std::ptr::null(), c"tether-pac".as_ptr(), UTF8);
            let mut list: Ref = std::ptr::null();
            if !pac.is_null() && !target.is_null() {
                let mut client = Client { version: 0, info: &mut list as *mut Ref as *mut c_void, retain: std::ptr::null(), release: std::ptr::null(), describe: std::ptr::null() };
                let source = CFNetworkExecuteProxyAutoConfigurationURL(pac, target, done, &mut client);
                if !source.is_null() {
                    CFRunLoopAddSource(CFRunLoopGetCurrent(), source, mode);
                    // As on Windows: a PAC server that does not answer is not waited for longer.
                    CFRunLoopRunInMode(mode, 3.0, 0);
                    CFRunLoopSourceInvalidate(source);
                    CFRelease(source);
                }
            }
            for r in [pac, target, mode] {
                if !r.is_null() {
                    CFRelease(r);
                }
            }
            if list.is_null() {
                return None;
            }
            let out = (0..CFArrayGetCount(list)).filter_map(|i| entry(CFArrayGetValueAtIndex(list, i))).collect();
            CFRelease(list);
            Some(out)
        }
    }

    unsafe fn entry(d: Ref) -> Option<String> {
        let kind = CFDictionaryGetValue(d, kCFProxyTypeKey);
        if kind.is_null() || (CFEqual(kind, kCFProxyTypeHTTPS) == 0 && CFEqual(kind, kCFProxyTypeHTTP) == 0) {
            return None;
        }
        let (host, number) = (CFDictionaryGetValue(d, kCFProxyHostNameKey), CFDictionaryGetValue(d, kCFProxyPortNumberKey));
        let (mut buf, mut port): ([c_char; 256], i32) = ([0; 256], 80);
        if host.is_null() || CFStringGetCString(host, buf.as_mut_ptr(), buf.len() as isize, UTF8) == 0 {
            return None;
        }
        if !number.is_null() {
            CFNumberGetValue(number, SINT32, &mut port as *mut i32 as *mut c_void);
        }
        Some(format!("http://{}:{port}", CStr::from_ptr(buf.as_ptr()).to_str().ok()?))
    }
}

#[cfg(windows)]
mod sign_in {
    //! The Windows account signs in at a proxy that asks for it (Negotiate or NTLM), as in the browser:
    //! Windows makes the tokens, no password is known here. The clients of the relays know no such
    //! sign-in, so they get a proxy on this PC, inside this process, that passes their connections on.
    use super::{connect, dial, read_head, Answer, Found, B64};
    use base64::Engine;
    use reqwest::Url;
    use std::io::{self, ErrorKind, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Security::{Authentication::Identity::*, Credentials::SecHandle};

    /// The proxies signed in at: `(address, method, the one here)`.
    static HERE: Mutex<Vec<(String, &str, String)>> = Mutex::new(Vec::new());
    /// Proxies that did not take the account, each with the method. Not tried again for a while: each try can count as a
    /// wrong password and lock the account.
    static REFUSED: Mutex<Vec<(String, String, Instant)>> = Mutex::new(Vec::new());
    const PAUSE: Duration = Duration::from_secs(30 * 60);

    pub fn behind(url: &str) -> Option<String> {
        HERE.lock().unwrap().iter().find(|(_, _, here)| here == url.trim_end_matches('/')).map(|(p, ..)| p.clone())
    }

    /// The proxy on this PC in front of `proxy`, and whether it gets through to `to`. None: the account
    /// is not taken there, by none of the methods it offers.
    pub fn start(proxy: &Url, to: &str, offers: &[String]) -> Option<Found> {
        let offered = |m: &str| offers.iter().any(|o| o.split_whitespace().next().is_some_and(|w| w.trim_end_matches(',').eq_ignore_ascii_case(m)));
        ["Negotiate", "NTLM"].into_iter().filter(|m| offered(m)).find_map(|method| {
            let answer = Answer::of(tunnel(proxy, to, method).as_ref().map(|(_, code)| *code));
            // Signed in, but the relay is away or blocked: nothing a sign-in could change.
            (answer != Answer::SignIn).then(|| listen(proxy, method)).flatten().map(|url| Found { url, answer })
        })
    }

    fn listen(proxy: &Url, method: &'static str) -> Option<String> {
        let mut here = HERE.lock().unwrap();
        if let Some((.., url)) = here.iter().find(|(p, m, _)| p == proxy.as_str() && *m == method) {
            return Some(url.clone());
        }
        let l = TcpListener::bind("127.0.0.1:0").ok()?;
        // Other users of this PC reach the port too, but the account is not theirs to use.
        let secret: String = tether_trust::generate_key().to_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let url = format!("http://tether:{secret}@{}", l.local_addr().ok()?);
        here.push((proxy.as_str().to_owned(), method, url.clone()));
        let (proxy, want) = (proxy.clone(), format!("Basic {}", B64.encode(format!("tether:{secret}"))));
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (proxy, want) = (proxy.clone(), want.clone());
                std::thread::spawn(move || pass_on(s, &proxy, method, &want));
            }
        });
        Some(url)
    }

    fn pass_on(mut s: TcpStream, proxy: &Url, method: &str, want: &str) -> io::Result<()> {
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        let head = read_head(&mut s)?;
        let to = head.strip_prefix("CONNECT ").and_then(|r| r.split_whitespace().next()).ok_or(ErrorKind::InvalidData)?;
        let known = head.lines().filter_map(|l| l.split_once(':')).any(|(k, v)| k.eq_ignore_ascii_case("Proxy-Authorization") && v.trim() == want);
        let (up, code) = if known { tunnel(proxy, to, method).map_or((None, 502), |(up, code)| (Some(up), code)) } else { (None, 407) };
        let end = if (200..300).contains(&code) { "" } else { "Content-Length: 0\r\nConnection: close\r\n" };
        s.write_all(format!("HTTP/1.1 {code} proxy\r\n{end}\r\n").as_bytes())?;
        let Some(up) = up.filter(|_| end.is_empty()) else { return Ok(()) };
        s.set_read_timeout(None)?;
        up.set_read_timeout(None)?;
        let (s2, up2) = (s.try_clone()?, up.try_clone()?);
        std::thread::spawn(move || copy(s2, up2));
        copy(up, s);
        Ok(())
    }

    /// Until either side ends; then neither has anything more to say.
    fn copy(mut from: TcpStream, mut to: TcpStream) {
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Both);
        let _ = from.shutdown(Shutdown::Both);
    }

    /// CONNECT to `to` through `proxy`, signed in: the connection and the proxy's answer.
    fn tunnel(proxy: &Url, to: &str, method: &str) -> io::Result<(TcpStream, u16)> {
        let refused = || REFUSED.lock().unwrap();
        refused().retain(|(.., at)| at.elapsed() < PAUSE);
        let mut s = dial(proxy).ok_or(ErrorKind::NotConnected)?;
        if refused().iter().any(|(p, m, _)| p == proxy.as_str() && m == method) {
            return Ok((s, 407));
        }
        let Some(mut account) = Account::new(method, proxy.host_str().unwrap_or_default()) else { return Ok((s, 407)) };
        let mut challenge = Vec::new();
        for _ in 0..4 {
            let Some(token) = account.answer(&challenge) else { return Ok((s, 407)) };
            let r = connect(&mut s, to, Some(&format!("{method} {}", B64.encode(token))))?;
            if r.code != 407 {
                return Ok((s, r.code));
            }
            let next = r.offers.iter().filter_map(|o| o.split_once(' ')).find(|(m, _)| m.eq_ignore_ascii_case(method)).and_then(|(_, t)| B64.decode(t.trim()).ok());
            match next.filter(|t| !t.is_empty()) {
                Some(t) => challenge = t,
                None => break,
            }
        }
        refused().push((proxy.as_str().to_owned(), method.to_owned(), Instant::now()));
        Ok((s, 407))
    }

    /// A sign-in of the account this process runs as.
    struct Account {
        credentials: SecHandle,
        context: Option<SecHandle>,
        /// The service signed in at: `HTTP/<proxy>`.
        name: Vec<u16>,
    }

    impl Account {
        fn new(method: &str, host: &str) -> Option<Self> {
            let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
            let null = std::ptr::null();
            let mut a = Account { credentials: SecHandle { dwLower: 0, dwUpper: 0 }, context: None, name: wide(&format!("HTTP/{host}")) };
            let mut until = 0;
            let r = unsafe { AcquireCredentialsHandleW(null as _, wide(method).as_ptr(), SECPKG_CRED_OUTBOUND, null, null, None, null, &mut a.credentials, &mut until) };
            if r != 0 {
                std::mem::forget(a); // no handle to free
                return None;
            }
            Some(a)
        }

        /// The next token for the proxy's challenge (empty: the first one).
        fn answer(&mut self, challenge: &[u8]) -> Option<Vec<u8>> {
            let mut out = vec![0u8; 64 << 10];
            let mut in_buf = SecBuffer { cbBuffer: challenge.len() as u32, BufferType: SECBUFFER_TOKEN, pvBuffer: challenge.as_ptr() as _ };
            let mut out_buf = SecBuffer { cbBuffer: out.len() as u32, BufferType: SECBUFFER_TOKEN, pvBuffer: out.as_mut_ptr() as _ };
            let in_desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 1, pBuffers: &mut in_buf };
            let mut out_desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 1, pBuffers: &mut out_buf };
            let old = self.context;
            let mut new = old.unwrap_or(SecHandle { dwLower: 0, dwUpper: 0 });
            let (mut flags, mut until) = (0, 0);
            let r = unsafe {
                InitializeSecurityContextW(
                    &self.credentials,
                    old.as_ref().map_or(std::ptr::null(), |c| c),
                    self.name.as_ptr(),
                    ISC_REQ_CONNECTION,
                    0,
                    SECURITY_NATIVE_DREP,
                    if challenge.is_empty() { std::ptr::null() } else { &in_desc },
                    0,
                    &mut new,
                    &mut out_desc,
                    &mut flags,
                    &mut until,
                )
            };
            if r < 0 {
                return None;
            }
            self.context = Some(new);
            out.truncate(out_buf.cbBuffer as usize);
            Some(out)
        }
    }

    impl Drop for Account {
        fn drop(&mut self) {
            unsafe {
                if let Some(c) = &self.context {
                    DeleteSecurityContext(c);
                }
                FreeCredentialsHandle(&self.credentials);
            }
        }
    }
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
    pub fn proxies_for(target: &str, host: &str) -> super::Proxies {
        unsafe {
            let mut ie: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = std::mem::zeroed();
            let have_ie = WinHttpGetIEProxyConfigForCurrentUser(&mut ie) != 0;
            let static_proxy = if have_ie { take(ie.lpszProxy) } else { None };
            let pac_url = if have_ie { take(ie.lpszAutoConfigUrl) } else { None };
            let bypass = if have_ie { take(ie.lpszProxyBypass) } else { None };
            let auto_detect = have_ie && ie.fAutoDetect != 0;

            if pac_url.is_some() || auto_detect {
                let list = resolve_pac(target, pac_url.as_deref(), auto_detect);
                if !list.is_empty() {
                    return super::Proxies { list, set: pac_url.is_some(), later: false };
                }
            }
            let list = static_proxy.filter(|_| !bypass.is_some_and(|b| super::in_bypass(&b, host)));
            super::Proxies { list: list.as_deref().map(super::parse_proxy_list).unwrap_or_default(), set: true, later: false }
        }
    }

    /// Machine-wide WinHTTP default proxies (`netsh winhttp show proxy`), none for direct access.
    pub fn machine_proxies() -> Vec<String> {
        unsafe {
            let mut info: WINHTTP_PROXY_INFO = std::mem::zeroed();
            if WinHttpGetDefaultProxyConfiguration(&mut info) == 0 {
                return Vec::new();
            }
            let list = take(info.lpszProxy);
            let _ = take(info.lpszProxyBypass);
            if info.dwAccessType != WINHTTP_ACCESS_TYPE_NAMED_PROXY {
                return Vec::new();
            }
            list.as_deref().map(super::parse_proxy_list).unwrap_or_default()
        }
    }

    pub(super) unsafe fn resolve_pac(target: &str, pac_url: Option<&str>, auto_detect: bool) -> Vec<String> {
        let agent = wide("Tether");
        let session = WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_NO_PROXY, std::ptr::null(), std::ptr::null(), 0);
        if session.is_null() {
            return Vec::new();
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
            return Vec::new();
        }
        let list = take(info.lpszProxy);
        let _ = take(info.lpszProxyBypass);
        if info.dwAccessType == WINHTTP_ACCESS_TYPE_NO_PROXY {
            return Vec::new();
        }
        list.as_deref().map(super::parse_proxy_list).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proxy_lists() {
        for (list, want) in [
            ("proxy.corp:8080", &["http://proxy.corp:8080"][..]),
            ("http=a:3128;https=b:8443", &["http://b:8443"]),
            ("http=a:3128;socks=c:1080", &["http://a:3128"]),
            ("PROXY gw.zscaler.net:80; DIRECT", &["http://gw.zscaler.net:80"]),
            ("a:8080;b:8080", &["http://a:8080", "http://b:8080"]),
            ("DIRECT", &[]),
            ("", &[]),
        ] {
            assert_eq!(parse_proxy_list(list), want, "{list}");
        }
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
    fn machine_proxies_are_proxy_urls() {
        // Whatever this machine has configured: direct (none) or normalized URLs, never garbage.
        for p in winhttp::machine_proxies() {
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
                let pac = r#"function FindProxyForURL(url, host) { return host == "relay.example" ? "PROXY gw.example:3128; PROXY backup.example:3128" : "DIRECT"; }"#;
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{pac}", pac.len());
            }
        });
        assert_eq!(unsafe { winhttp::resolve_pac("https://relay.example/", Some(&url), false) }, ["http://gw.example:3128", "http://backup.example:3128"]);
        assert_eq!(unsafe { winhttp::resolve_pac("https://other.example/", Some(&url), false) }, [""; 0]);
    }

    /// A stand-in proxy that answers each request with `answer(head)`, on the same connection until it
    /// lets one through; that tunnel then echoes. The heads it saw.
    fn stand_in(answer: impl Fn(&str) -> String + Send + Sync + 'static) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (url, seen) = (format!("http://{}", l.local_addr().unwrap()), std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));
        let (log, answer) = (seen.clone(), std::sync::Arc::new(answer));
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let (log, answer) = (log.clone(), answer.clone());
                std::thread::spawn(move || {
                    while let Ok(head) = read_head(&mut s) {
                        log.lock().unwrap().push(head.clone());
                        let a = answer(&head);
                        s.write_all(a.as_bytes()).unwrap();
                        if a.starts_with("HTTP/1.1 200") {
                            let mut back = s.try_clone().unwrap();
                            let _ = io::copy(&mut s, &mut back);
                            return;
                        }
                    }
                });
            }
        });
        (url, seen)
    }

    const TO: &str = "https://relay.invalid/";
    const OK: &str = "HTTP/1.1 200 Connection established\r\n\r\n";
    fn wants(methods: &str) -> String {
        format!("HTTP/1.1 407 Proxy Authentication Required\r\n{methods}Content-Length: 5\r\n\r\nlogin")
    }

    #[test]
    fn a_dead_proxy_gives_way_to_its_backup() {
        // The near end of a connection listens to nobody, and nobody else gets its port while this runs.
        let far = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let nobody = std::net::TcpStream::connect(far.local_addr().unwrap()).unwrap();
        let gone = format!("http://{}", nobody.local_addr().unwrap());
        let (works, seen) = stand_in(|_| OK.into());
        let (refuses, _) = stand_in(|_| "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n".into());
        let (asks, _) = stand_in(|_| wants("Proxy-Authenticate: Basic realm=\"x\"\r\n"));
        let pick = |list: &[&String]| choose(&Proxies { list: list.iter().map(|s| s.to_string()).collect(), set: true, later: false }, TO);
        let found = |url: &String, answer| Some(Found { url: url.clone(), answer });
        assert_eq!(pick(&[&gone, &refuses, &asks, &works]), found(&works, Answer::Open));
        assert!(seen.lock().unwrap()[0].starts_with("CONNECT relay.invalid:443 HTTP/1.1\r\n"));
        // None works: the one the user can do something about.
        assert_eq!(pick(&[&gone, &asks, &refuses]), found(&asks, Answer::SignIn));
        assert_eq!(notice(pick(&[&asks]).as_ref()), "sign-in");
        assert_eq!(pick(&[&gone]), found(&gone, Answer::No));
        assert_eq!((pick(&[]), notice(None)), (None, ""));
    }

    #[test]
    fn name_and_password_of_the_address_are_sent_as_they_are() {
        let good = format!("Proxy-Authorization: Basic {}\r\n", B64.encode(r"DOM\u:p@s:%ü"));
        let (url, _) = stand_in(move |head| if head.contains(&good) { OK.into() } else { wants("Proxy-Authenticate: Negotiate\r\n") });
        let with = |who: &str| ask(&url.replace("//", &format!("//{who}@")), TO, true).answer;
        assert_eq!(with("DOM%5Cu:p%40s%3A%25%C3%BC"), Answer::Open);
        assert_eq!(with("DOM%5Cu:wrong"), Answer::SignIn, "the Windows account does not stand in");
        assert_eq!(decoded("100%"), b"100%");
    }

    #[test]
    fn mac_settings_are_read() {
        let text = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : *.local\n  }\n  HTTPSEnable : 0\n  HTTPSPort : 3128\n  HTTPSProxy : gw.example\n  ProxyAutoConfigEnable : 1\n  ProxyAutoConfigURLString : http://pac.example:81/proxy.pac\n  ProxyAutoDiscoveryEnable : 0\n}\n";
        assert_eq!(mac_settings(text), MacSettings { fixed: None, pac: Some("http://pac.example:81/proxy.pac".into()), wpad: false });
        let text = text.replace("HTTPSEnable : 0", "HTTPSEnable : 1").replace("ConfigEnable : 1", "ConfigEnable : 0").replace("DiscoveryEnable : 0", "DiscoveryEnable : 1");
        assert_eq!(mac_settings(&text), MacSettings { fixed: Some("http://gw.example:3128".into()), pac: None, wpad: true });
        assert_eq!(mac_settings(""), MacSettings { fixed: None, pac: None, wpad: false });
    }

    /// The proxy side of a Windows sign-in: the challenge to a token, and whether the account is known now.
    #[cfg(windows)]
    fn accept(context: &mut Option<windows_sys::Win32::Security::Credentials::SecHandle>, method: &str, token: &[u8]) -> (Vec<u8>, bool) {
        use windows_sys::Win32::Security::{Authentication::Identity::*, Credentials::SecHandle};
        let name: Vec<u16> = method.encode_utf16().chain([0]).collect();
        let null = std::ptr::null();
        let (mut cred, mut until, mut flags) = (SecHandle { dwLower: 0, dwUpper: 0 }, 0, 0);
        let mut out = vec![0u8; 64 << 10];
        let mut a = SecBuffer { cbBuffer: token.len() as u32, BufferType: SECBUFFER_TOKEN, pvBuffer: token.as_ptr() as _ };
        let mut b = SecBuffer { cbBuffer: out.len() as u32, BufferType: SECBUFFER_TOKEN, pvBuffer: out.as_mut_ptr() as _ };
        let input = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 1, pBuffers: &mut a };
        let mut output = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 1, pBuffers: &mut b };
        let old = *context;
        let mut new = old.unwrap_or(cred);
        let r = unsafe {
            assert_eq!(AcquireCredentialsHandleW(null as _, name.as_ptr(), SECPKG_CRED_INBOUND, null, null, None, null, &mut cred, &mut until), 0);
            AcceptSecurityContext(&cred, old.as_ref().map_or(std::ptr::null(), |c| c), &input, ASC_REQ_CONNECTION, SECURITY_NATIVE_DREP, &mut new, &mut output, &mut flags, &mut until)
        };
        assert!(r >= 0, "{method}: {r:x}");
        *context = Some(new);
        out.truncate(b.cbBuffer as usize);
        (out, r == 0)
    }

    /// A stand-in proxy that checks a sign-in by `method` with Windows, answers `then` to a known
    /// account, and also offers `more`.
    #[cfg(windows)]
    fn signs_in(method: &'static str, more: &'static str, then: impl Fn() -> String + Send + Sync + 'static) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        // shortcut: one sign-in at a time, which is what these tests make.
        let context = std::sync::Mutex::new(None);
        stand_in(move |head| {
            let line = format!("Proxy-Authorization: {method} ");
            let Some(token) = head.lines().find_map(|l| l.strip_prefix(&line)) else {
                *context.lock().unwrap() = None;
                return wants(&format!("{more}Proxy-Authenticate: {method}\r\nProxy-Authenticate: Basic realm=\"x\"\r\n"));
            };
            let mut c = context.lock().unwrap();
            let (challenge, known) = accept(&mut c, method, &B64.decode(token).unwrap());
            if known {
                *c = None;
                return then();
            }
            wants(&format!("Proxy-Authenticate: {method} {}\r\n", B64.encode(challenge)))
        })
    }

    /// Windows signs in at a stand-in proxy that checks the sign-in with Windows too, and the proxy on
    /// this PC carries a connection there and back.
    #[cfg(windows)]
    #[test]
    fn the_windows_account_signs_in_at_the_proxy() {
        for method in ["Negotiate", "NTLM"] {
            let (proxy, seen) = signs_in(method, "", || OK.into());
            // A proxy that the network announced: no sign-in, and nothing of the account is sent.
            assert_eq!(ask(&proxy, TO, false), Found { url: proxy.clone(), answer: Answer::SignIn });
            assert!(seen.lock().unwrap().iter().all(|h| !h.contains("Proxy-Authorization")));

            let found = ask(&proxy, TO, true);
            assert_eq!(found.answer, Answer::Open, "{method}");
            assert_ne!(found.url, proxy);
            assert_eq!(real(&found.url).trim_end_matches('/'), proxy);
            assert_eq!(ask(&proxy, TO, true), found, "one per proxy");

            let here = Url::parse(&found.url).unwrap();
            let mut s = dial(&here).unwrap();
            assert!(connect(&mut s, "relay.invalid:80", basic(&here).as_deref()).unwrap().code == 200);
            assert!(seen.lock().unwrap().last().unwrap().starts_with("CONNECT relay.invalid:80 "));
            let mut back = [0; 5];
            s.write_all(b"hello").and_then(|_| s.read_exact(&mut back)).unwrap();
            assert_eq!(&back, b"hello");
            // Another program of this PC does not get the account.
            assert_eq!(connect(&mut dial(&here).unwrap(), "relay.invalid:80", None).unwrap().code, 407);
        }
    }

    /// The proxy took the account, but the relay is away or blocked: that is no missing sign-in, and
    /// once the relay is back the same address works.
    #[cfg(windows)]
    #[test]
    fn a_relay_that_is_away_is_not_a_missing_sign_in() {
        let code = std::sync::Arc::new(std::sync::Mutex::new("502 Bad Gateway"));
        let now = code.clone();
        let (proxy, _) = signs_in("NTLM", "", move || match *now.lock().unwrap() {
            "200" => OK.into(),
            c => format!("HTTP/1.1 {c}\r\nContent-Length: 0\r\n\r\n"),
        });
        let away = ask(&proxy, TO, true);
        assert_eq!((away.answer, notice(Some(&away))), (Answer::No, ""));
        *code.lock().unwrap() = "403 Forbidden";
        assert_eq!(ask(&proxy, TO, true), away);
        *code.lock().unwrap() = "200";
        assert_eq!(ask(&proxy, TO, true), Found { answer: Answer::Open, ..away });
    }

    /// Negotiate is refused (no Kerberos for this proxy), NTLM is taken.
    #[cfg(windows)]
    #[test]
    fn the_next_method_is_tried() {
        let (proxy, seen) = signs_in("NTLM", "Proxy-Authenticate: Negotiate\r\n", || OK.into());
        for _ in 0..2 {
            assert_eq!(ask(&proxy, TO, true).answer, Answer::Open);
        }
        assert_eq!(seen.lock().unwrap().iter().filter(|h| h.contains("Proxy-Authorization: Negotiate")).count(), 1);
    }

    /// A Mac's PAC server that does not answer: the start goes on, its proxy comes later.
    #[test]
    fn a_slow_pac_file_does_not_hold_up_the_start() {
        static SET: std::sync::Mutex<Vec<Option<String>>> = std::sync::Mutex::new(Vec::new());
        let (works, _) = stand_in(|_| OK.into());
        let named = works.clone();
        let look = move |wait: bool| {
            if wait {
                std::thread::sleep(Duration::from_secs(2));
            }
            Proxies { list: if wait { vec![named.clone()] } else { vec![] }, set: true, later: !wait }
        };
        let start = std::time::Instant::now();
        watch_with(look, || TO.into(), || false, |f| SET.lock().unwrap().push(f.map(|f| f.url.clone())));
        assert!(start.elapsed() < Duration::from_millis(1500), "{:?}", start.elapsed());
        assert_eq!(*SET.lock().unwrap(), [None]);
        while SET.lock().unwrap().len() < 2 && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(*SET.lock().unwrap(), [None, Some(works)]);
    }

    /// A proxy that does not take the account is not asked with it again: that could lock the account.
    #[cfg(windows)]
    #[test]
    fn a_refused_account_is_not_tried_again() {
        let (proxy, seen) = stand_in(|_| wants("Proxy-Authenticate: NTLM\r\n"));
        for _ in 0..3 {
            assert_eq!(ask(&proxy, TO, true).answer, Answer::SignIn);
        }
        assert_eq!(seen.lock().unwrap().iter().filter(|h| h.contains("Proxy-Authorization")).count(), 1);
    }
}
