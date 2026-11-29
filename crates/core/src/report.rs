//! The weekly report: the last seven days in a few lines, made without the model, posted in the chat and pinged as "Your week".

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::cost::Cost;
use crate::tasks::{Board, Task};
use crate::usage::{Usage, pct};
use crate::util::{local_time, now};
use crate::watches::Watches;
use crate::workers::{Pool, Record, first_line};

pub const WEEK: f64 = 7.0 * 86400.0;
/// How many done items and failed shikigami it names.
const NAMED: usize = 5;

/// What the week held.
#[derive(Debug, Default)]
pub struct Week {
    /// Board items done in the week, by title, and how many are open or in review now.
    pub done: Vec<String>,
    pub open: usize,
    pub review: usize,
    /// Shikigami that finished in the week, and the ones that failed as "name: why".
    pub finished: usize,
    pub failed: Vec<String>,
    /// USD at API prices.
    pub usd: f64,
    /// The weekly limit's use (0 to 1) and reset, when the harness reports it.
    pub weekly: Option<(f64, f64)>,
    pub answered: usize,
    pub expired: usize,
    pub fired: usize,
    pub failing: Vec<String>,
}

impl Week {
    pub fn board(&mut self, tasks: &[&Task], since: f64) {
        let done = tasks.iter().filter(|t| t.state == "done" && t.done_at.is_some_and(|d| d >= since));
        self.done = done.map(|t| t.title.clone()).collect();
        self.review = tasks.iter().filter(|t| t.state == "review").count();
        self.open = tasks.iter().filter(|t| !matches!(t.state.as_str(), "done" | "review")).count();
    }

    pub fn shikigami(&mut self, recs: &[Record], since: f64) {
        let week = recs.iter().filter(|r| r.updated >= since);
        let (done, failed): (Vec<&Record>, Vec<&Record>) =
            week.filter(|r| r.state == "done" || r.state == "failed").partition(|r| r.state == "done");
        self.finished = done.len();
        let why = |r: &&Record| {
            format!("{}: {}", r.name, first_line(if r.summary.is_empty() { &r.result } else { &r.summary }, 120))
        };
        self.failed = failed.iter().map(why).collect();
    }

    /// Cards answered or left to expire in the week, from the event log.
    pub fn cards(&mut self, events: &[Arc<Value>], since: f64) {
        let week =
            events.iter().filter(|e| e["type"] == "approval_done" && e["t"].as_f64().is_some_and(|t| t >= since));
        for e in week {
            match e["outcome"].as_str() {
                Some("approved" | "denied") => self.answered += 1,
                Some("expired") => self.expired += 1,
                _ => {}
            }
        }
    }

    /// The report in the chat, and its one line for the ping.
    pub fn text(&self) -> (String, String) {
        let mut lines = vec!["**Your week**".to_string(), String::new()];
        let named = |list: &[String]| {
            let more = list.len().saturating_sub(NAMED);
            let shown = list.iter().take(NAMED).cloned().collect::<Vec<_>>().join("; ");
            if more > 0 { format!("{shown}; {more} more") } else { shown }
        };
        if !self.done.is_empty() || self.open + self.review > 0 {
            lines.push(format!("- Board: {} done, {} open, {} in review.", self.done.len(), self.open, self.review));
            if !self.done.is_empty() {
                lines.push(format!("  - Done: {}", named(&self.done)));
            }
        }
        if self.finished + self.failed.len() > 0 {
            lines.push(format!("- Shikigami: {} finished, {} failed.", self.finished, self.failed.len()));
            if !self.failed.is_empty() {
                lines.push(format!("  - Failed: {}", named(&self.failed)));
            }
        }
        lines.push(format!("- Spent ${:.2} at API prices, in Claude Code on this server.", self.usd));
        if let Some((used, resets)) = self.weekly {
            lines.push(format!("- Weekly limit: {}% used, resets {}.", pct(used), local_time(resets, "%a %H:%M")));
        }
        if self.answered + self.expired > 0 {
            lines.push(format!("- Cards: {} answered, {} expired unanswered.", self.answered, self.expired));
        }
        if self.fired > 0 {
            lines.push(format!("- Watch rules fired {} time{}.", self.fired, if self.fired == 1 { "" } else { "s" }));
        }
        if !self.failing.is_empty() {
            lines.push(format!("- Poll rules that fail: {}.", named(&self.failing)));
        }
        let failed = if self.failed.is_empty() { String::new() } else { format!(" ({} failed)", self.failed.len()) };
        let line = format!(
            "{} done on the board, {} shikigami{failed}, ${:.2} spent.",
            self.done.len(),
            self.finished + self.failed.len(),
            self.usd
        );
        (lines.join("\n"), line)
    }
}

/// What the report reads from.
pub struct Report {
    pub board: Arc<Mutex<Board>>,
    pub pool: Arc<Pool>,
    pub cost: Arc<Cost>,
    pub usage: Arc<Usage>,
}

impl Report {
    /// The week up to `at`. Blocking: it reads the transcripts for the spend.
    fn week(&self, at: f64, fired: usize, failing: Vec<String>) -> Week {
        let since = at - WEEK;
        let mut w = Week { fired, failing, ..Default::default() };
        {
            let board = self.board.lock().unwrap();
            let tasks: Vec<&Task> = board.tasks().iter().chain(board.archived("", usize::MAX)).collect();
            w.board(&tasks, since);
        }
        let recs: Vec<Record> = self.pool.all().iter().filter(|x| !x.is_thread()).map(|x| x.rec()).collect();
        w.shikigami(&recs, since);
        w.cards(&self.pool.events.after(0), since);
        self.cost.refresh();
        w.usd = self.cost.sessions(since, at).values().map(|s| s.usd).sum();
        let week = &self.usage.snapshot()["windows"]["seven_day"];
        w.weekly = week["utilization"].as_f64().zip(week["resets_at"].as_f64().filter(|r| *r > at));
        w
    }

    /// Makes the report on a blocking thread, posts it in the chat, pings the user and tells the dispatcher.
    pub fn send(self: &Arc<Self>, watches: &Watches) {
        let at = now();
        let (fired, failing) = (watches.fired_since(at - WEEK), watches.failing_polls());
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let (text, line) = me.week(at, fired, failing).text();
            me.pool.events.add(json!({"type": "assistant", "lane": "c", "text": text, "report": "week"}));
            if let Some(push) = me.pool.push.get() {
                push.ping("Your week", &line, "normal", Some("report"), false);
            }
            me.pool.notify(&format!("seimei posted the weekly report in the chat: {line}"), false, Some("report"));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_week_in_a_few_lines() {
        let task = |title: &str, state: &str, done_at: Option<f64>| -> Task {
            serde_json::from_value(
                json!({"id": "t1", "title": title, "project": "p", "owner": "seimei", "state": state,
                "done_at": done_at, "created": 0.0, "updated": 0.0}),
            )
            .unwrap()
        };
        let tasks = [
            task("#59 Fix the deploy test.", "done", Some(900.0)),
            task("old", "done", Some(10.0)),
            task("a", "review", None),
            task("b", "open", None),
        ];
        let rec = |name: &str, state: &str, updated: f64, summary: &str| Record {
            name: name.into(),
            state: state.into(),
            updated,
            summary: summary.into(),
            ..Default::default()
        };
        let recs = [
            rec("kaze", "done", 900.0, "ok"),
            rec("mizu", "failed", 950.0, "tests fail\nmore"),
            rec("yama", "failed", 5.0, ""),
        ];
        let events: Vec<Arc<Value>> =
            [("approved", 900.0), ("denied", 950.0), ("expired", 990.0), ("expired", 5.0), ("cancelled", 999.0)]
                .iter()
                .map(|(o, t)| Arc::new(json!({"type": "approval_done", "outcome": o, "t": t})))
                .collect();
        let mut w = Week { usd: 41.2, fired: 1, failing: vec!["Price".into()], ..Default::default() };
        w.board(&tasks.iter().collect::<Vec<_>>(), 100.0);
        w.shikigami(&recs, 100.0);
        w.cards(&events, 100.0);
        let (text, line) = w.text();
        assert_eq!(
            text,
            "**Your week**\n\n- Board: 1 done, 1 open, 1 in review.\n  - Done: #59 Fix the deploy test.\n- Shikigami: 1 finished, 1 failed.\n  - Failed: mizu: tests fail\n- Spent $41.20 at API prices, in Claude Code on this server.\n- Cards: 2 answered, 1 expired unanswered.\n- Watch rules fired 1 time.\n- Poll rules that fail: Price."
        );
        assert_eq!(line, "1 done on the board, 2 shikigami (1 failed), $41.20 spent.");
        assert_eq!(Week::default().text().1, "0 done on the board, 0 shikigami, $0.00 spent.");
    }
}
