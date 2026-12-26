//! Checking for signed documents (policy, server key list) on the relays, the same in both apps.

use rand_core::RngCore;
use std::{sync::mpsc, time::Duration};

/// Asks every relay at the same time. `each` gets an answer as soon as it is there, one after the
/// other: a relay that is gone holds back nobody else's.
pub fn ask_all<T: Send>(relays: &[String], ask: impl Fn(&str) -> T + Sync, mut each: impl FnMut(&str, T)) {
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|s| {
        for relay in relays {
            let (tx, ask) = (tx.clone(), &ask);
            s.spawn(move || tx.send((relay, ask(relay))));
        }
        drop(tx);
        for (relay, answer) in rx {
            each(relay, answer);
        }
    });
}

/// Pause until the next check: `normal` after a good one. After `failed` failed ones in a row 5 s,
/// twice as long each time, up to `normal`, and up to half of it more at random: computers that
/// lost the relays together do not come back together.
pub fn pause(failed: u32, normal: Duration) -> Duration {
    if failed == 0 {
        return normal;
    }
    let step = 5_000 << (failed - 1).min(16);
    Duration::from_millis(step + u64::from(rand_core::OsRng.next_u32()) % (step / 2)).min(normal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_relay_is_asked_and_a_slow_one_holds_back_nobody() {
        let relays = ["slow", "a", "b"].map(str::to_owned);
        let (tx, rx) = mpsc::channel();
        let rx = std::sync::Mutex::new(rx);
        let mut seen = Vec::new();
        ask_all(
            &relays,
            // "slow" answers only once both others were handled.
            |r| if r == "slow" { (0..2).for_each(|_| rx.lock().unwrap().recv_timeout(Duration::from_secs(20)).unwrap()) },
            |r, ()| {
                seen.push(r.to_owned());
                let _ = tx.send(());
            },
        );
        assert_eq!(seen[2], "slow");
        seen.sort();
        assert_eq!(seen, ["a", "b", "slow"]);
    }

    #[test]
    fn quick_after_a_failure_and_never_a_storm() {
        let normal = Duration::from_secs(900);
        assert_eq!(pause(0, normal), normal);
        for _ in 0..50 {
            // The network comes up 20 s after the start.
            let (mut t, mut failed) = (Duration::ZERO, 0);
            while t < Duration::from_secs(20) {
                failed += 1;
                t += pause(failed, normal);
            }
            assert!(t < Duration::from_secs(60), "{t:?}");
            // Every relay down for six hours: hardly more checks than the 24 normal ones.
            while t < Duration::from_secs(6 * 3600) {
                failed += 1;
                t += pause(failed, normal);
            }
            assert!(failed < 24 + 9, "{failed}");
        }
        assert_eq!(pause(u32::MAX, normal), normal);
        assert_eq!(pause(9, Duration::from_secs(60)), Duration::from_secs(60), "never slower than normal");
        assert!((0..50).map(|_| pause(3, normal)).any(|p| p != pause(3, normal)), "not all at the same moment");
    }
}
