//! Cron runs across the DST changes of Central European time, set as a POSIX TZ before any thread starts: this test has its own main for that.

use chrono::{TimeZone, Utc};
use seimei_core::cron::Cron;

/// Central European time: CET, and CEST from the last Sunday of March to the last Sunday of October.
const TZ: &str = "CET-1CEST,M3.5.0,M10.5.0/3";

fn utc(mo: u32, d: u32, h: u32, mi: u32) -> f64 {
    Utc.with_ymd_and_hms(2026, mo, d, h, mi, 0).unwrap().timestamp() as f64
}

fn runs(expr: &str, from: f64, to: f64) -> Vec<f64> {
    let cron = Cron::parse(expr).unwrap();
    let mut at = vec![];
    let mut t = from;
    while let Some(n) = cron.next(t).filter(|n| *n <= to) {
        at.push(n);
        t = n;
    }
    at
}

fn main() {
    // SAFETY: no other thread runs yet.
    unsafe { std::env::set_var("TZ", TZ) }

    // 2026-10-25: 03:00 CEST goes back to 02:00 CET, 01:00 UTC.
    let every5 = runs("*/5 * * * *", utc(10, 24, 23, 0), utc(10, 25, 3, 0));
    assert_eq!(every5.len(), 48, "{every5:?}");
    assert!(every5.windows(2).all(|w| w[1] - w[0] == 300.0), "*/5 runs every 5 minutes through both passes");
    assert_eq!(every5[0], utc(10, 24, 23, 5));
    // A set time runs once, at the first pass, then a day later.
    let set = runs("30 2 * * *", utc(10, 24, 12, 0), utc(10, 26, 12, 0));
    assert_eq!(set, vec![utc(10, 25, 0, 30), utc(10, 26, 1, 30)]);
    let hourly = runs("0 * * * *", utc(10, 24, 23, 30), utc(10, 25, 2, 30));
    assert_eq!(hourly, vec![utc(10, 25, 0, 0), utc(10, 25, 1, 0), utc(10, 25, 2, 0)]);

    // 2026-03-29: 02:00 CET jumps to 03:00 CEST, 01:00 UTC.
    let set = runs("30 2 * * *", utc(3, 28, 12, 0), utc(3, 30, 12, 0));
    assert_eq!(set, vec![utc(3, 29, 1, 0), utc(3, 30, 0, 30)], "a skipped time runs when the jump ends");
    let both = runs("0,30 2 * * *", utc(3, 28, 12, 0), utc(3, 30, 12, 0));
    assert_eq!(both, vec![utc(3, 29, 1, 0), utc(3, 30, 0, 0), utc(3, 30, 0, 30)]);
    let every5 = runs("*/5 * * * *", utc(3, 29, 0, 50), utc(3, 29, 1, 10));
    assert_eq!(every5, vec![utc(3, 29, 0, 55), utc(3, 29, 1, 0), utc(3, 29, 1, 5), utc(3, 29, 1, 10)]);
    assert_eq!(runs("30 3 * * *", utc(3, 28, 12, 0), utc(3, 29, 12, 0)), vec![utc(3, 29, 1, 30)]);
    println!("dst: ok");
}
