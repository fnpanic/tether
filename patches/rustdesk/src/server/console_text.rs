//! Tether: text typed into a console window of this Windows computer (Command Prompt, PowerShell,
//! Windows Terminal).
//!
//! Characters injected as such (`KEYEVENTF_UNICODE`) do not arrive there, so for a console in the
//! foreground, and only for one, `input_service` types a text with the keys of the layout in use.
//! The sign-in screen, admin prompts and all other windows keep getting the characters.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use winapi::{
    ctypes::c_int,
    shared::{
        minwindef::{HKL, UINT},
        windef::HWND,
    },
    um::{stringapiset::WideCharToMultiByte, winnls::*, winnt::*, winuser::*},
};

// winnls.h, missing in winapi.
const LOCALE_IDEFAULTANSICODEPAGE: u32 = 0x1004;
const LOCALE_RETURN_NUMBER: u32 = 0x2000_0000;

/// A key press with what is held meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stroke {
    vk: u8,
    scan: u8,
    shift: bool,
    altgr: bool,
}

/// The typing keys of a keyboard layout.
struct Layout {
    /// The simplest press first.
    keys: Vec<(char, Stroke)>,
    /// What a dead key makes of the key after it.
    composed: Vec<(char, [Stroke; 2])>,
}

impl Layout {
    fn new(
        keys: Vec<(char, Stroke)>,
        dead: &[Stroke],
        mut compose: impl FnMut(Stroke, Stroke) -> Option<char>,
    ) -> Self {
        let mut composed = vec![];
        for d in dead {
            for (_, k) in &keys {
                composed.extend(compose(*d, *k).map(|c| (c, [*d, *k])));
            }
        }
        Self { keys, composed }
    }
}

/// The presses that type `c`: one key, or a dead key and the key after it ("^" is the dead key and
/// Space on a German keyboard). `None`: the layout cannot type it.
fn strokes(c: char, layout: &Layout) -> Option<Vec<Stroke>> {
    let key = layout.keys.iter().find(|(k, _)| *k == c);
    key.map(|(_, k)| vec![*k]).or_else(|| {
        let pair = layout.composed.iter().find(|(k, _)| *k == c);
        pair.map(|(_, p)| p.to_vec())
    })
}

/// One event for `SendInput`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Press {
    vk: u8,
    scan: u8,
    extended: bool,
    up: bool,
}

const fn press(vk: c_int, scan: u8) -> Press {
    Press {
        vk: vk as u8,
        scan,
        extended: false,
        up: false,
    }
}

fn presses(strokes: &[Stroke]) -> Vec<Press> {
    // Both keys of AltGr: whether Windows adds the Ctrl itself depends on the layout.
    const ALTGR: [Press; 2] = [
        press(VK_LCONTROL, 0x1D),
        Press {
            extended: true,
            ..press(VK_RMENU, 0x38)
        },
    ];
    let mut all = vec![];
    for s in strokes {
        let mut held = vec![];
        if s.shift {
            held.push(press(VK_LSHIFT, 0x2A));
        }
        if s.altgr {
            held.extend(ALTGR);
        }
        held.push(press(s.vk as _, s.scan));
        all.extend(&held);
        all.extend(held.iter().rev().map(|p| Press { up: true, ..*p }));
    }
    all
}

/// Alt held while 0 and the number of an ANSI character are typed on the number pad.
fn alt_code(ansi: u8) -> Vec<Press> {
    const SCAN: [u8; 10] = [0x52, 0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49];
    let alt = press(VK_LMENU, 0x38);
    let mut all = vec![alt];
    for digit in format!("{ansi:04}").bytes().map(|b| b - b'0') {
        let key = press(VK_NUMPAD0 + digit as c_int, SCAN[digit as usize]);
        all.extend([key, Press { up: true, ..key }]);
    }
    all.push(Press { up: true, ..alt });
    all
}

/// Types `text` if a console window is in the foreground; `false`: it is not, nothing was typed.
/// `as_character` gets what neither a key nor an Alt code can type.
pub fn type_text(text: &str, mut as_character: impl FnMut(&str)) -> bool {
    let Some((conhost, hkl)) = foreground_console() else {
        return false;
    };
    let layout = known_layout(hkl);
    release_held();
    let mut known = HashMap::new();
    for c in text.replace("\r\n", "\r").replace('\n', "\r").chars() {
        let keys = known.entry(c).or_insert_with(|| {
            strokes(c, &layout)
                .map(|s| presses(&s))
                // Windows Terminal takes characters it is sent, and not every version Alt codes.
                .or_else(|| ansi(c, hkl).filter(|_| conhost).map(alt_code))
        });
        match keys {
            Some(keys) => send(keys),
            None => as_character(c.encode_utf8(&mut [0; 4])),
        }
    }
    true
}

/// Whether the foreground window is a classic console (`true`) or Windows Terminal, and the
/// layout its keys go through. `None` also with an input method, which would take the keys.
fn foreground_console() -> Option<(bool, HKL)> {
    #[link(name = "imm32")]
    extern "system" {
        fn ImmGetDefaultIMEWnd(hwnd: HWND) -> HWND;
    }
    unsafe {
        let window = GetForegroundWindow();
        let mut class = [0u16; 64];
        let len = GetClassNameW(window, class.as_mut_ptr(), class.len() as _);
        let conhost = match String::from_utf16_lossy(&class[..len.max(0) as usize]).as_str() {
            "ConsoleWindowClass" => true,
            "CASCADIA_HOSTING_WINDOW_CLASS" => false,
            _ => return None,
        };
        // A classic console window claims to belong to the program in it, whose thread has no
        // layout; its input method window belongs to the thread that really gets the keys.
        let ime = ImmGetDefaultIMEWnd(window);
        let owner = if ime.is_null() { window } else { ime };
        let hkl = GetKeyboardLayout(GetWindowThreadProcessId(owner, std::ptr::null_mut()));
        let input_method = matches!(
            PRIMARYLANGID(hkl as usize as u16),
            LANG_CHINESE | LANG_JAPANESE | LANG_KOREAN | LANG_VIETNAMESE
        );
        (!hkl.is_null() && !input_method).then_some((conhost, hkl))
    }
}

/// What the key types: its character, `Err` for a dead key. `flags` 4: the state of the keyboard
/// (a dead key waiting for its letter) stays as it is, from Windows 10 1607 on.
fn typed(s: Stroke, flags: UINT, hkl: HKL) -> Result<Option<char>, ()> {
    let mut state = [0u8; 256];
    let held = [
        (s.shift, [VK_SHIFT, VK_LSHIFT]),
        (s.altgr, [VK_CONTROL, VK_LCONTROL]),
        (s.altgr, [VK_MENU, VK_RMENU]),
    ];
    for (_, keys) in held.iter().filter(|(on, _)| *on) {
        keys.iter().for_each(|k| state[*k as usize] = 0x80);
    }
    let mut out = [0u16; 8];
    let (vk, scan) = (s.vk as _, s.scan as _);
    let n = unsafe { ToUnicodeEx(vk, scan, state.as_ptr(), out.as_mut_ptr(), 8, flags, hkl) };
    match n {
        1 => Ok(char::from_u32(out[0] as _)),
        n if n < 0 => Err(()),
        _ => Ok(None),
    }
}

const SPACE: Stroke = Stroke {
    vk: VK_SPACE as _,
    scan: 0x39,
    shift: false,
    altgr: false,
};

/// Read once per layout, before its first key is sent: asking what a dead key does uses the state in
/// which the console's own dead key waits for its letter, so between two keys it garbles the text.
fn known_layout(hkl: HKL) -> Arc<Layout> {
    static KNOWN: Mutex<Vec<(usize, Arc<Layout>)>> = Mutex::new(vec![]);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, layout)) = known.iter().find(|(h, _)| *h == hkl as usize) {
        return layout.clone();
    }
    let layout = Arc::new(read_layout(hkl));
    known.push((hkl as usize, layout.clone()));
    layout
}

fn read_layout(hkl: HKL) -> Layout {
    // The typing keys without the number pad, Escape and Backspace.
    let scans = (0x02..=0x0D)
        .chain(0x0F..=0x1C)
        .chain(0x1E..=0x29)
        .chain(0x2B..=0x35)
        .chain([0x39, 0x56, 0x73, 0x7D]);
    let (mut keys, mut dead) = (vec![], vec![]);
    for (altgr, shift) in [(false, false), (false, true), (true, false), (true, true)] {
        for scan in scans.clone() {
            let vk = unsafe { MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK_EX, hkl) } as u8;
            let (scan, s) = (scan as u8, |scan| Stroke { vk, scan, shift, altgr });
            match typed(s(scan), 4, hkl) {
                Ok(Some(c)) if vk != 0 && (!c.is_control() || matches!(c, '\r' | '\t')) => {
                    keys.push((c, s(scan)))
                }
                Err(()) => {
                    dead.push(s(scan));
                    // Before Windows 10 1607 the dead key waits now; elsewhere this does nothing.
                    typed(SPACE, 4, hkl).ok();
                }
                _ => {}
            }
        }
    }
    Layout::new(keys, &dead, |d, k| compose(d, k, hkl))
}

/// What `key` types right after the dead key `dead`.
fn compose(dead: Stroke, key: Stroke, hkl: HKL) -> Option<char> {
    typed(dead, 0, hkl).err()?;
    typed(key, 0, hkl).unwrap_or_else(|()| {
        typed(SPACE, 0, hkl).ok(); // another dead key: do not leave it waiting
        None
    })
}

/// `c` in the code page Alt codes use, that of the layout's language.
fn ansi(c: char, hkl: HKL) -> Option<u8> {
    let mut utf16 = [0u16; 2];
    if c.is_control() || c.encode_utf16(&mut utf16).len() != 1 {
        return None;
    }
    let (mut page, mut out, mut missing) = (0u32, 0u8, 0);
    unsafe {
        GetLocaleInfoW(
            hkl as usize as u16 as u32,
            LOCALE_IDEFAULTANSICODEPAGE | LOCALE_RETURN_NUMBER,
            &mut page as *mut u32 as _,
            2,
        );
        let n = WideCharToMultiByte(
            page,
            WC_NO_BEST_FIT_CHARS,
            utf16.as_ptr(),
            1,
            &mut out as *mut u8 as _,
            1,
            std::ptr::null(),
            &mut missing,
        );
        (page != 0 && n == 1 && missing == 0).then_some(out)
    }
}

/// A key held on either side would turn the text into shortcuts.
fn release_held() {
    let held = [
        (VK_LSHIFT, 0x2A, false),
        (VK_RSHIFT, 0x36, false),
        (VK_LCONTROL, 0x1D, false),
        (VK_RCONTROL, 0x1D, true),
        (VK_LMENU, 0x38, false),
        (VK_RMENU, 0x38, true),
        (VK_LWIN, 0x5B, true),
        (VK_RWIN, 0x5C, true),
    ];
    let up = held
        .into_iter()
        .filter(|(vk, ..)| unsafe { GetAsyncKeyState(*vk) } < 0)
        .map(|(vk, scan, extended)| Press {
            extended,
            up: true,
            ..press(vk, scan)
        });
    send(&up.collect::<Vec<_>>());
}

/// In one call: nothing typed at the computer gets in between.
fn send(keys: &[Press]) {
    let mut inputs: Vec<INPUT> = keys
        .iter()
        .map(|p| unsafe {
            let mut input: INPUT = std::mem::zeroed();
            input.type_ = INPUT_KEYBOARD;
            let ki = input.u.ki_mut();
            ki.wVk = p.vk as _;
            ki.wScan = p.scan as _;
            ki.dwFlags = if p.extended { KEYEVENTF_EXTENDEDKEY } else { 0 }
                | if p.up { KEYEVENTF_KEYUP } else { 0 };
            ki.dwExtraInfo = enigo::ENIGO_INPUT_EXTRA_VALUE;
            input
        })
        .collect();
    if inputs.is_empty() {
        return;
    }
    let (n, size) = (inputs.len() as _, std::mem::size_of::<INPUT>() as _);
    if unsafe { SendInput(n, inputs.as_mut_ptr(), size) } != n {
        hbb_common::throttled_log!(
            std::time::Duration::from_secs(60),
            warn,
            "Not all keys of a text reached the console"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// First scan code, what the keys from there on type, the same with Shift.
    type Rows = &'static [(u8, &'static str, &'static str)];
    const US: Rows = &[
        (0x02, "1234567890-=", "!@#$%^&*()_+"),
        (0x0F, "\tqwertyuiop[]\r", " QWERTYUIOP{} "),
        (0x1E, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (0x2B, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
        (0x39, " ", " "),
    ];
    const GERMAN: Rows = &[
        (0x02, "1234567890ß", "!\"§$%&/()=?"),
        (0x0F, "\tqwertzuiopü+\r", " QWERTZUIOPÜ* "),
        (0x1E, "asdfghjklöä", "ASDFGHJKLÖÄ"),
        (0x29, "", "°"),
        (0x2B, "#yxcvbnm,.-", "'YXCVBNM;:_"),
        (0x39, " ", " "),
        (0x56, "<", ">"),
    ];
    const GERMAN_ALTGR: &[(u8, char)] = &[
        (0x03, '²'),
        (0x04, '³'),
        (0x08, '{'),
        (0x09, '['),
        (0x0A, ']'),
        (0x0B, '}'),
        (0x0C, '\\'),
        (0x10, '@'),
        (0x12, '€'),
        (0x1B, '~'),
        (0x32, 'µ'),
        (0x56, '|'),
    ];

    fn key(scan: u8, shift: bool, altgr: bool) -> Stroke {
        Stroke {
            vk: 0,
            scan,
            shift,
            altgr,
        }
    }

    fn layout(rows: Rows, altgr: &[(u8, char)], dead: &[Stroke], compose: fn(Stroke, Stroke) -> Option<char>) -> Layout {
        let row = |shift: bool| {
            rows.iter().flat_map(move |(first, plain, shifted)| {
                let row = if shift { shifted } else { plain }.chars();
                row.enumerate().map(move |(i, c)| (c, key(first + i as u8, shift, false)))
            })
        };
        let altgr = altgr.iter().map(|(scan, c)| (*c, key(*scan, false, true)));
        Layout::new(row(false).chain(row(true)).chain(altgr).collect(), dead, compose)
    }

    const CIRCUMFLEX: Stroke = Stroke { vk: 0, scan: 0x29, shift: false, altgr: false };
    const ACUTE: Stroke = Stroke { vk: 0, scan: 0x0D, shift: false, altgr: false };
    const GRAVE: Stroke = Stroke { vk: 0, scan: 0x0D, shift: true, altgr: false };

    fn german() -> Layout {
        layout(GERMAN, GERMAN_ALTGR, &[ACUTE, CIRCUMFLEX, GRAVE], german_compose)
    }

    /// The German dead keys with Space and with "e".
    fn german_compose(dead: Stroke, after: Stroke) -> Option<char> {
        let all = [(CIRCUMFLEX, '^', 'ê'), (ACUTE, '´', 'é'), (GRAVE, '`', 'è')];
        let (_, alone, e) = all.into_iter().find(|(d, ..)| *d == dead)?;
        match after.scan {
            0x39 => Some(alone),
            0x12 if !after.shift && !after.altgr => Some(e),
            _ => None,
        }
    }

    #[test]
    fn types_with_a_german_keyboard() {
        let layout = german();
        let of = |c| strokes(c, &layout);
        assert_eq!(of('z'), Some(vec![key(0x15, false, false)]));
        assert_eq!(of('Y'), Some(vec![key(0x2C, true, false)]));
        assert_eq!(of('@'), Some(vec![key(0x10, false, true)]));
        assert_eq!(of('\\'), Some(vec![key(0x0C, false, true)]));
        assert_eq!(of('|'), Some(vec![key(0x56, false, true)]));
        let space = key(0x39, false, false);
        assert_eq!(of('^'), Some(vec![CIRCUMFLEX, space]));
        assert_eq!(of('`'), Some(vec![GRAVE, space]));
        assert_eq!(of('é'), Some(vec![ACUTE, key(0x12, false, false)]));
        assert_eq!(of('\r'), Some(vec![key(0x1C, false, false)]));
        assert_eq!(of('ł'), None);
        assert!((' '..='~').all(|c| of(c).is_some()));
    }

    #[test]
    fn types_with_an_english_keyboard() {
        let layout = layout(US, &[], &[], |_, _| None);
        let of = |c| strokes(c, &layout);
        assert_eq!(of('z'), Some(vec![key(0x2C, false, false)]));
        assert_eq!(of('@'), Some(vec![key(0x03, true, false)]));
        assert_eq!(of('^'), Some(vec![key(0x07, true, false)]));
        assert_eq!(of('\\'), Some(vec![key(0x2B, false, false)]));
        assert_eq!(of('ä'), None);
        assert!((' '..='~').all(|c| of(c).is_some()));
    }

    #[test]
    fn holds_and_releases_shift_altgr_and_alt() {
        let show = |keys: Vec<Press>| {
            let keys = keys.iter().map(|p| format!("{}{:X}", if p.up { "-" } else { "+" }, p.vk));
            keys.collect::<Vec<_>>().join(" ")
        };
        let q = |shift, altgr| Stroke { vk: b'Q', scan: 0x10, shift, altgr };
        assert_eq!(show(presses(&[q(true, false)])), "+A0 +51 -51 -A0");
        assert_eq!(show(presses(&[q(false, true)])), "+A2 +A5 +51 -51 -A5 -A2");
        assert_eq!(show(presses(&[q(false, false), SPACE])), "+51 -51 +20 -20");
        // Alt+0228
        assert_eq!(show(alt_code(228)), "+A4 +60 -60 +62 -62 +62 -62 +68 -68 -A4");
    }

    /// The layouts this computer has loaded, read from Windows.
    #[test]
    fn reads_the_layouts_of_this_computer() {
        let mut loaded = [std::ptr::null_mut(); 16];
        let n = unsafe { GetKeyboardLayoutList(16, loaded.as_mut_ptr()) };
        for hkl in &loaded[..n.max(0) as usize] {
            // Language and layout: the plain German and US keyboards, not a variant of them.
            let known = match *hkl as usize as u32 {
                0x0407_0407 => german(),
                0x0409_0409 => layout(US, &[], &[], |_, _| None),
                _ => continue,
            };
            let real = read_layout(*hkl);
            for (c, _) in &known.keys {
                let want = strokes(*c, &known).unwrap();
                let found = strokes(*c, &real).unwrap();
                assert_eq!(want, plain(&found), "{c}");
            }
            assert_eq!(real.composed.is_empty(), known.composed.is_empty());
            if known.composed.is_empty() {
                assert_eq!(ansi('ä', *hkl), Some(228));
                assert_eq!(ansi('€', *hkl), Some(128));
                assert_eq!(ansi('ł', *hkl), None);
            }
            for c in "^´`éèêâ".chars().filter(|_| !known.composed.is_empty()) {
                let found = strokes(c, &real).unwrap();
                assert_eq!(found.len(), 2, "{c}");
                assert_eq!(compose(found[0], found[1], *hkl), Some(c));
            }
        }
    }

    fn plain(strokes: &[Stroke]) -> Vec<Stroke> {
        strokes.iter().map(|s| Stroke { vk: 0, ..*s }).collect()
    }
}
