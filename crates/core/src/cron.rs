//! Five-field cron expressions in local time: minute, hour, day of the month, month, day of the week.
//!
//! The fields take *, numbers, a-b ranges, lists and /steps, with jan-dec and sun-sat names; 7 is Sunday too.
//! As in Vixie cron, a day matches by its date or by its weekday when both fields are set, and by the set one alone otherwise.
//! Across a DST change it does as cronie: a rule with * in its minute or hour runs by the clock, so through both passes of a repeated hour and not in a skipped one.
//! A rule at set times runs once in a repeated hour, at the first pass, and a time in a skipped hour runs when the jump ends.

use chrono::{Datelike, Days, Duration, Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone};

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
/// How far ahead the next run is looked for: a 29 February on a set weekday can be years away.
const SEARCH_DAYS: u64 = 366 * 8;
/// Hours a DST change may shift the clock by, at most.
const LOOK_AROUND: i64 = 3;
/// How far past a skipped local time the end of the jump is looked for: a zone has skipped a whole day.
const SKIP_MINUTES: i64 = 26 * 60;

#[derive(Debug, Clone, PartialEq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    /// Bits 1 to 31.
    days: u32,
    /// Bits 1 to 12.
    months: u16,
    /// Bits 0 to 6, Sunday first.
    weekdays: u8,
    any_day: bool,
    any_weekday: bool,
    /// A * in the minute or the hour: cronie's wildcard rule.
    wild: bool,
}

/// One field as a bit set over lo..=hi; names count from `base`.
fn field(text: &str, lo: u32, hi: u32, names: &[&str], base: u32) -> Result<u64, String> {
    let value = |s: &str| -> Result<u32, String> {
        let low = s.to_ascii_lowercase();
        if let Some(i) = names.iter().position(|n| *n == low) {
            return Ok(i as u32 + base);
        }
        s.parse::<u32>().map_err(|_| format!("\"{s}\" is not a number"))
    };
    let mut bits = 0u64;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((r, s)) => (r, s.parse::<u32>().ok().filter(|s| *s > 0).ok_or(format!("bad step in \"{item}\""))?),
            None => (item, 1),
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a)?, value(b)?)
        } else {
            let a = value(range)?;
            // "5/15" runs from 5 to the end, as in Vixie cron.
            (a, if step > 1 { hi } else { a })
        };
        if a < lo || b > hi || a > b {
            return Err(format!("\"{item}\" is outside {lo}-{hi}"));
        }
        for v in (a..=b).step_by(step as usize) {
            bits |= 1 << v;
        }
    }
    Ok(bits)
}

impl Cron {
    pub fn parse(text: &str) -> Result<Cron, String> {
        let t = text.trim();
        let t = match t {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            _ => t,
        };
        let f: Vec<&str> = t.split_whitespace().collect();
        if f.len() != 5 {
            return Err("a cron expression has five fields: minute hour day month weekday, like 0 9 * * 1".into());
        }
        let mut weekdays = field(f[4], 0, 7, &DAYS, 0)?;
        // 7 is Sunday too.
        if weekdays & (1 << 7) != 0 {
            weekdays = (weekdays | 1) & 0x7f;
        }
        Ok(Cron {
            minutes: field(f[0], 0, 59, &[], 0)?,
            hours: field(f[1], 0, 23, &[], 0)? as u32,
            days: field(f[2], 1, 31, &[], 0)? as u32,
            months: field(f[3], 1, 12, &MONTHS, 1)? as u16,
            weekdays: weekdays as u8,
            any_day: f[2].starts_with('*'),
            any_weekday: f[4].starts_with('*'),
            wild: f[0].starts_with('*') || f[1].starts_with('*'),
        })
    }

    /// Whether a text reads as a cron expression rather than a time or a delay.
    pub fn looks_like(text: &str) -> bool {
        let t = text.trim();
        t.starts_with('@') || t.split_whitespace().count() == 5
    }

    fn runs_on(&self, d: NaiveDate) -> bool {
        let date = self.days & (1 << d.day()) != 0;
        let weekday = self.weekdays & (1 << d.weekday().num_days_from_sunday()) != 0;
        let day = match (self.any_day, self.any_weekday) {
            (false, false) => date || weekday,
            (true, false) => weekday,
            (false, true) => date,
            (true, true) => true,
        };
        day && self.months & (1 << d.month()) != 0
    }

    /// The unix times a matching local time runs at, a repeated time's two readings sorted: chrono's own order is not to be trusted.
    fn runs_at(&self, local: NaiveDateTime) -> Vec<i64> {
        match Local.from_local_datetime(&local) {
            LocalResult::Single(t) => vec![t.timestamp()],
            LocalResult::Ambiguous(a, b) => {
                let (a, b) = (a.timestamp().min(b.timestamp()), a.timestamp().max(b.timestamp()));
                if self.wild { vec![a, b] } else { vec![a] }
            }
            LocalResult::None if self.wild => vec![],
            LocalResult::None => (1..=SKIP_MINUTES)
                .find_map(|m| Local.from_local_datetime(&(local + Duration::minutes(m))).earliest())
                .map(|t| t.timestamp())
                .into_iter()
                .collect(),
        }
    }

    /// The local times that match, from `from` on and in order.
    fn locals(&self, from: NaiveDateTime) -> impl Iterator<Item = NaiveDateTime> + '_ {
        let first = from.date();
        (0..SEARCH_DAYS)
            .map_while(move |i| first.checked_add_days(Days::new(i)))
            .filter(|d| self.runs_on(*d))
            .flat_map(move |d| {
                (0..24).filter(|h| self.hours & (1 << h) != 0).flat_map(move |h| {
                    (0..60).filter(|m| self.minutes & (1 << m) != 0).filter_map(move |m| d.and_hms_opt(h, m, 0))
                })
            })
            .filter(move |t| *t >= from)
    }

    /// The first run after `after`, a unix time; None when it never runs again.
    pub fn next(&self, after: f64) -> Option<f64> {
        let now = Local.timestamp_opt(after.floor() as i64, 0).single()?.naive_local();
        // A repeated hour's second pass comes after later local times, so the look starts back and goes on past the first run found.
        let mut best: Option<(i64, NaiveDateTime)> = None;
        for local in self.locals(now - Duration::hours(LOOK_AROUND)) {
            if best.is_some_and(|(_, at)| local > at + Duration::hours(LOOK_AROUND)) {
                break;
            }
            for t in self.runs_at(local) {
                if t as f64 > after && best.is_none_or(|(b, _)| t < b) {
                    best = Some((t, local));
                }
            }
        }
        best.map(|(b, _)| b as f64)
    }

    /// The shortest wait between two runs in a day, in seconds, the wait from the last run to the next day's first included.
    pub fn least_gap(&self) -> f64 {
        let mut times = vec![];
        for h in (0..24).filter(|h| self.hours & (1 << h) != 0) {
            for m in (0..60).filter(|m| self.minutes & (1 << m) != 0) {
                times.push(h * 60 + m);
            }
        }
        let mut least = 24 * 60;
        for (i, t) in times.iter().enumerate() {
            let next = times.get(i + 1).copied().unwrap_or(times[0] + 24 * 60);
            least = least.min(next - t);
        }
        least as f64 * 60.0
    }
}

#[cfg(test)]
mod tests {
    use super::Cron;
    use chrono::{Local, TimeZone};

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> f64 {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).earliest().unwrap().timestamp() as f64
    }

    #[test]
    fn next_runs() {
        // 2026-11-30 is a Monday.
        let mon = at(2026, 11, 30, 8, 0);
        let want = [
            ("0 9 * * 1", at(2026, 11, 30, 9, 0)),
            ("0 9 * * mon-fri", at(2026, 11, 30, 9, 0)),
            ("30 8 * * *", at(2026, 11, 30, 8, 30)),
            ("0 8 * * *", at(2026, 12, 1, 8, 0)),
            ("*/15 * * * *", at(2026, 11, 30, 8, 15)),
            ("0 0 1 * *", at(2026, 12, 1, 0, 0)),
            ("0 12 * jan *", at(2027, 1, 1, 12, 0)),
            ("0 9 * * 0", at(2026, 12, 6, 9, 0)),
            ("0 9 * * 7", at(2026, 12, 6, 9, 0)),
            // Both day fields set: the 15th or a Friday, whichever comes first.
            ("0 9 15 * fri", at(2026, 12, 4, 9, 0)),
            ("@daily", at(2026, 12, 1, 0, 0)),
            ("0 9 29 2 *", at(2028, 2, 29, 9, 0)),
        ];
        for (expr, t) in want {
            assert_eq!(Cron::parse(expr).unwrap().next(mon), Some(t), "{expr}");
        }
    }

    #[test]
    fn bad_expressions_say_why() {
        for bad in
            ["0 9 * *", "60 * * * *", "* 24 * * *", "0 9 * * funday", "*/0 * * * *", "5-1 * * * *", "0 9 31 2 1-"]
        {
            assert!(Cron::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(Cron::parse("0 9 31 2 *").unwrap().next(at(2026, 1, 1, 0, 0)), None);
    }

    #[test]
    fn gaps() {
        assert_eq!(Cron::parse("*/5 * * * *").unwrap().least_gap(), 300.0);
        assert_eq!(Cron::parse("0-4 9 * * *").unwrap().least_gap(), 60.0);
        assert_eq!(Cron::parse("0,58 0,23 * * *").unwrap().least_gap(), 120.0);
        assert_eq!(Cron::parse("0 9 * * 1").unwrap().least_gap(), 86400.0);
        assert!(Cron::looks_like("0 9 * * 1") && Cron::looks_like("@weekly") && !Cron::looks_like("09:00"));
    }
}
