//! Only these typed local actions can run unattended. No agent/tool dispatch here.
use crate::{engine, local::Endpoint, now};
use anyhow::{Context, Result, ensure};
use chrono::{Local, TimeZone};
use croner::Cron;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Debug)]
pub struct Proposal {
    pub when: String,
    pub action: String,
    pub message: String,
}
// Built once per check and dropped right away, so the size gap between variants costs nothing.
#[allow(clippy::large_enum_variant)]
enum Trigger {
    Clock(Cron),
    Disk(u64),
    Ram(u64),
}
#[test]
fn catchup_and_threshold_are_not_replayed() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    init(&db)?;
    let at = now();
    let mut sample = Sample {
        disk: Some(1000),
        ram: 800_000_000,
    };
    for when in ["* * * * *", "disk_below_gb:5"] {
        Proposal::parse(&json!({"action":"system_check","message":"free","when":when}))?
            .save(&db, at)?;
    }
    assert_eq!(due(&mut db, at + 3600, &sample)?.len(), 2);
    assert!(due(&mut db, at + 3600, &sample)?.is_empty());
    assert_eq!(due(&mut db, at + 3660, &sample)?.len(), 1);
    sample.disk = Some(9_000_000_000);
    assert_eq!(due(&mut db, at + 3720, &sample)?.len(), 1);
    sample.disk = Some(1);
    assert_eq!(due(&mut db, at + 3780, &sample)?.len(), 2);
    assert!(
        Proposal::parse(&json!({"action":"run_command","message":"anything","when":"* * * * *"}))
            .is_err()
    );
    Ok(())
}
pub(crate) const ACTIONS: [&str; 3] = ["reminder", "system_check", "report"];

fn trigger(s: &str) -> Result<Trigger> {
    ensure!(s.len() <= 64, "Schedule too long");
    if let Some((name, val)) = s.split_once(':') {
        let limit: u64 = val.parse()?;
        ensure!((1..=1_000_000).contains(&limit), "Threshold out of range");
        return Ok(match name {
            "disk_below_gb" => Trigger::Disk(limit * 1_000_000_000),
            "ram_below_mb" => Trigger::Ram(limit * 1_000_000),
            _ => anyhow::bail!("Unknown threshold"),
        });
    }
    ensure!(
        s.split_whitespace().count() == 5
            && s.bytes()
                .all(|b| b.is_ascii_digit() || b" *,-/".contains(&b)),
        "Use five numeric cron fields, e.g. 0 9 * * *"
    );
    Ok(Trigger::Clock(s.parse()?))
}
fn next(t: &Trigger, at: i64) -> Result<i64> {
    match t {
        Trigger::Clock(c) => Ok(c
            .find_next_occurrence(
                &Local
                    .timestamp_opt(at, 0)
                    .single()
                    .context("Invalid time")?,
                false,
            )?
            .timestamp()),
        _ => Ok(at + 60),
    }
}
fn stamp(time: i64) -> String {
    Local
        .timestamp_opt(time, 0)
        .single()
        .map(|d| d.format("%a %b %d %H:%M").to_string())
        .unwrap_or_default()
}
/// The hours "5pm", "5:30 pm", "17:30", "noon" or a bare "7" can mean, the minute, and how many
/// words it took.
fn clock(words: &[&str]) -> Option<(Vec<u32>, u32, usize)> {
    let word = *words.first()?;
    match word {
        "noon" => return Some((vec![12], 0, 1)),
        "midnight" => return Some((vec![0], 0, 1)),
        _ => {}
    }
    let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let (half, used) = match (&word[digits.len()..], words.get(1)) {
        ("", Some(next @ (&"am" | &"pm"))) => (*next, 2),
        (half @ ("" | "am" | "pm"), _) => (half, 1),
        _ => return None,
    };
    let (h, m) = digits.split_once(':').unwrap_or((digits, "0"));
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    let hours = match (half, h) {
        ("", 13..24) => vec![h],
        ("am", 1..=12) => vec![h % 12],
        ("pm", 1..=12) => vec![h % 12 + 12],
        ("", 1..=12) => vec![h % 12, h % 12 + 12],
        _ => return None,
    };
    (m < 60).then_some((hours, m, used))
}

/// "monday and wednesday" or "monday through friday" as cron days, and how many words it took.
fn day_list(words: &[&str]) -> Option<(String, usize)> {
    let day = |i: usize| {
        let word = words.get(i)?;
        match word.strip_suffix('s').unwrap_or(word) {
            "sunday" => Some(vec![0]),
            "monday" => Some(vec![1]),
            "tuesday" => Some(vec![2]),
            "wednesday" => Some(vec![3]),
            "thursday" => Some(vec![4]),
            "friday" => Some(vec![5]),
            "saturday" => Some(vec![6]),
            "weekday" => Some(vec![1, 2, 3, 4, 5]),
            "weekend" => Some(vec![0, 6]),
            _ => None,
        }
    };
    let (mut days, mut used) = (day(0)?, 1);
    if matches!(words.get(1), Some(&("through" | "thru" | "to")))
        && let Some(last) = day(2)
    {
        if days.len() > 1 || last.len() > 1 || days[0] >= last[0] {
            return None;
        }
        return Some((format!("{}-{}", days[0], last[0]), 3));
    }
    while used < words.len() {
        let glue = words[used..]
            .iter()
            .take_while(|w| matches!(**w, "and" | "every" | "each" | "on"))
            .count();
        let Some(more) = day(used + glue) else { break };
        days.extend(more);
        used += glue + 1;
    }
    days.sort();
    days.dedup();
    let list: Vec<_> = days.iter().map(u32::to_string).collect();
    let list = match list.join(",").as_str() {
        "1,2,3,4,5" => "1-5".into(),
        "0,1,2,3,4,5,6" => "*".into(),
        other => other.to_owned(),
    };
    Some((list, used))
}

/// The timing a request spells out. Small models often get it wrong, and a wrong time still looks
/// like a valid one. It has to be in one piece, with nothing else about time in the request.
/// Anything else is None, which leaves it to the model.
fn explicit_time(request: &str) -> Result<Option<String>> {
    /// Outside the timing, any of these could change it.
    const ELSEWHERE: &str = "sunday monday tuesday wednesday thursday friday saturday sun mon tue \
        tues wed thu thur thurs fri sat weekday weekend january february march april may june july \
        august september october november december spring summer autumn winter holiday morning \
        afternoon evening night noon midnight pm minute hour days week fortnight month year hourly \
        daily everyday nightly weekly biweekly fortnightly monthly quarterly yearly annually today \
        tonight tomorrow last next first second third other alternate once twice time half quarter \
        past start starting begin beginning end ending until till through during between from \
        before after by except excluding unless not no skip only if when while whenever below above \
        under less";
    /// Right after the timing, these carry it on.
    const JOINED: &str = "and or but plus for in on at of as with within utc gmt est edt cst cdt \
        mst mdt pst pdt cet bst eastern central mountain pacific";
    let text = request
        .to_ascii_lowercase()
        .replace("a.m", "am")
        .replace("p.m", "pm");
    let words: Vec<_> = text
        .split_whitespace()
        .map(|w| w.trim_matches(['.', ',', '!', '?']))
        .collect();
    let part_of = |w: &str| {
        let name = w.strip_suffix('s').unwrap_or(w);
        ["morning", "afternoon", "evening", "night"]
            .into_iter()
            .find(|p| *p == name)
    };
    let (mut every, mut days, mut part, mut at) = (None, None, None, None);
    let (mut start, mut i) = (0, 0);
    while i < words.len() {
        let used = match &words[i..] {
            ["hourly", ..] if every.is_none() => {
                every = Some("0 * * * *".to_owned());
                1
            }
            ["every", "hour", ..] if every.is_none() => {
                every = Some("0 * * * *".to_owned());
                2
            }
            ["every", n, "minutes" | "minute" | "min" | "mins", ..] if every.is_none() => {
                let n: u32 = n.parse().context("Specify a numeric minute interval")?;
                ensure!(
                    n > 0 && n <= 60 && 60 % n == 0,
                    "Use a minute interval that divides one hour evenly"
                );
                every = Some(if n == 60 {
                    "0 * * * *".into()
                } else {
                    format!("*/{n} * * * *")
                });
                3
            }
            [
                "every",
                n @ ("2" | "3" | "4" | "6" | "8" | "12"),
                "hours",
                ..,
            ] if every.is_none() => {
                every = Some(format!("0 */{n} * * *"));
                3
            }
            [
                "on",
                "the",
                "first" | "1st",
                "of",
                "each" | "every",
                "month",
                ..,
            ] if days.is_none() => {
                days = Some("1 * *".to_owned());
                6
            }
            ["daily" | "everyday", ..] if days.is_none() => {
                days = Some("* * *".to_owned());
                1
            }
            ["every" | "each", "day", ..] if days.is_none() => {
                days = Some("* * *".to_owned());
                2
            }
            ["every" | "each", word, ..] if days.is_none() && part_of(word).is_some() => {
                (days, part) = (Some("* * *".to_owned()), part_of(word));
                2
            }
            ["in", "the", word, ..] if part.is_none() && part_of(word).is_some() => {
                part = part_of(word);
                3
            }
            [word, ..] if part.is_none() && part_of(word).is_some() => {
                part = part_of(word);
                1
            }
            ["at", time @ ..] if at.is_none() && clock(time).is_some() => {
                at = clock(time);
                1 + at.as_ref().map_or(0, |(_, _, used)| *used)
            }
            time if at.is_none() && clock(time).is_some_and(|(hours, ..)| hours.len() == 1) => {
                at = clock(time);
                at.as_ref().map_or(0, |(_, _, used)| *used)
            }
            // "Every Monday" and "on Mondays" repeat. "On Monday" is once.
            [lead, named @ ..] if days.is_none() => {
                let lead = usize::from(matches!(*lead, "every" | "each" | "on"));
                let named = if lead == 1 { named } else { &words[i..] };
                match day_list(named) {
                    Some((list, used))
                        if words[i] == "every" || words[i] == "each" || named[0].ends_with('s') =>
                    {
                        days = Some(format!("* * {list}"));
                        lead + used
                    }
                    _ => 0,
                }
            }
            _ => 0,
        };
        if used == 0 && start < i {
            break;
        }
        i += used.max(1);
        if used == 0 {
            start = i;
        }
    }
    let (before, after) = (&words[..start], &words[i..]);
    let listed = |list: &str, w: &str| {
        list.split(' ')
            .any(|l| l == w || w.strip_suffix('s') == Some(l))
    };
    if after.first().is_some_and(|w| listed(JOINED, w))
        || before
            .iter()
            .chain(after)
            .any(|w| w.contains(|c: char| c.is_ascii_digit()) || listed(ELSEWHERE, w))
    {
        return Ok(None);
    }
    Ok(match (every, days, at) {
        (Some(every), None, None) if part.is_none() => Some(every),
        (None, Some(days), Some((mut hours, m, _))) => {
            let every_day = days == "* * *";
            let sure = hours.len() == 1;
            hours.retain(|h| match part {
                Some("morning") => (1..12).contains(h),
                Some("afternoon") => (12..18).contains(h),
                Some("evening") => (16..24).contains(h),
                // Sunday night at 12:30 could be either side of midnight.
                Some(_) => *h >= 18 || every_day && (*h == 0 || sure && *h < 5),
                None => *h > 0 || every_day || !words[start..i].contains(&"midnight"),
            });
            match hours[..] {
                [h] => Some(format!("{m} {h} {days}")),
                _ => None,
            }
        }
        _ => None,
    })
}
#[test]
fn correct_model_timing_before_approval() -> Result<()> {
    for (q, wrong, right) in [
        ("Stretch every day at 2 PM", "0 2 * * *", "0 14 * * *"),
        (
            "Check memory every 15 minutes",
            "ram_below_mb:500",
            "*/15 * * * *",
        ),
        ("Stretch daily at 12:30am", "0 12 * * *", "30 0 * * *"),
        ("Stretch daily at 12 PM", "0 0 * * *", "0 12 * * *"),
        (
            "Remind me every weekday at 5pm to stretch",
            "every weekday",
            "0 17 * * 1-5",
        ),
        (
            "Every Friday at 4:30 PM remind me to back up",
            "0 4 * * *",
            "30 16 * * 5",
        ),
    ] {
        let p = Proposal::from_request(
            q,
            &json!({"action":"reminder","message":"Test","when":wrong}),
        )?;
        assert_eq!(p.when, right);
    }
    assert!(explicit_time("Check every 17 minutes").is_err());
    Ok(())
}

#[test]
fn explicit_time_is_right_or_left_to_the_model() -> Result<()> {
    let cases = [
        // One time on one kind of day.
        (
            "Remind me at 7:30 every morning to take my vitamins",
            "30 7 * * *",
        ),
        (
            "Remind me on weekends at 10am to water the plants",
            "0 10 * * 0,6",
        ),
        ("Pay rent on the first of each month at noon", "0 12 1 * *"),
        ("At 17:30 every day, remind me to stretch", "30 17 * * *"),
        ("Water the plants on Tuesdays at 6 p.m.", "0 18 * * 2"),
        ("Remind me every weekday at 7:30 to stretch", ""),
        ("Remind me on Monday at 9am to call Sam", ""),
        ("Remind me every day to leave at 5pm", ""),
        // Several days.
        ("Gym every monday and wednesday at 5pm", "0 17 * * 1,3"),
        (
            "Gym every monday, wednesday and friday at 5pm",
            "0 17 * * 1,3,5",
        ),
        ("Gym at 5pm every friday and every monday", "0 17 * * 1,5"),
        ("Gym every monday through friday at 5pm", "0 17 * * 1-5"),
        ("Gym on saturdays and sundays at 9am", "0 9 * * 0,6"),
        (
            "Gym every weekday and saturday at 5pm",
            "0 17 * * 1,2,3,4,5,6",
        ),
        ("Gym every friday to monday at 5pm", ""),
        ("Gym every tuesday or thursday at 5pm", ""),
        ("Gym at 5pm every friday, mon", ""),
        ("Gym every monday at 5pm and wednesday at 6pm", ""),
        ("Gym every weekday except friday at 5pm", ""),
        ("Gym every other friday at 9am", ""),
        // The part of the day settles the hour, or the hour stays open.
        ("Lock up at 12 every night", "0 0 * * *"),
        ("Lock up every night at 9", "0 21 * * *"),
        ("Lock up every night at 1am", "0 1 * * *"),
        ("Lock up every monday evening at 6:15", "15 18 * * 1"),
        ("Lock up every afternoon at 12:30", "30 12 * * *"),
        ("Lock up every night at 2", ""),
        ("Lock up every sunday night at 12:30", ""),
        ("Lock up every sunday at midnight", ""),
        ("Lock up every morning at 7pm", ""),
        ("Lock up every day at 12", ""),
        // More than one time, or only for a while.
        ("Stretch every monday at 5pm to 6pm", ""),
        ("Stretch every day at 9am and at 5pm", ""),
        ("Stretch every day at 9am for two weeks", ""),
        ("Stretch every day at 9am starting january", ""),
        ("Stretch every day at 9am in march", ""),
        ("Stretch every day at 9am until friday", ""),
        ("Stretch every day at 9am Pacific", ""),
        ("Stretch biweekly, every friday at 9am", ""),
        // Every so many minutes or hours.
        ("Drink water every 2 hours", "0 */2 * * *"),
        ("Drink water every hour", "0 * * * *"),
        ("Drink water every 5 hours", ""),
        ("Drink water every hour during the morning", ""),
        ("Drink water every hour from 9am to 5pm", ""),
        ("Drink water every hour and a half", ""),
        ("Drink water every 10 minutes on weekdays", ""),
        ("Drink water every hour on mondays", ""),
    ];
    for (request, when) in cases {
        assert_eq!(
            explicit_time(request)?.unwrap_or_default(),
            when,
            "{request}"
        );
    }
    Ok(())
}
impl Proposal {
    pub fn from_request(request: &str, args: &Value) -> Result<Self> {
        if let Some(when) = explicit_time(request)? {
            ensure!(args.is_object(), "Expected routine fields");
            let mut corrected = args.clone();
            corrected["when"] = json!(when);
            Self::parse(&corrected)
        } else {
            Self::parse(args)
        }
    }
    pub fn parse(args: &Value) -> Result<Self> {
        let get = |k| crate::tools::arg(args, k).to_owned();
        let p = Self {
            when: get("when"),
            action: get("action"),
            message: get("message"),
        };
        ensure!(
            ACTIONS.contains(&p.action.as_str()),
            "Only reminder, system_check or report"
        );
        ensure!(
            !p.message.is_empty()
                && p.message.len() <= 160
                && !p.message.chars().any(char::is_control),
            "Use a short title"
        );
        next(&trigger(&p.when)?, now())?;
        Ok(p)
    }
    pub fn preview(&self) -> String {
        let when = match trigger(&self.when) {
            Ok(Trigger::Clock(c)) => {
                let mut t = now();
                let mut times = vec![];
                let clock = Trigger::Clock(c);
                for _ in 0..2 {
                    if let Ok(x) = next(&clock, t) {
                        times.push(stamp(x));
                        t = x
                    }
                }
                format!("Local time: {}\nNext: {}", self.when, times.join(", "))
            }
            Ok(Trigger::Disk(n)) => {
                format!("When Twyn's drive drops below {} GB", n / 1_000_000_000)
            }
            _ => format!(
                "When available RAM drops below {} MB",
                self.when.split(':').next_back().unwrap_or_default()
            ),
        };
        format!("{when}\nAction: {}\nLabel: {}", self.action, self.message)
    }
    pub fn save(&self, db: &Connection, at: i64) -> Result<()> {
        crate::lockdown::require_online()?;
        let t = trigger(&self.when)?;
        let due = if matches!(t, Trigger::Clock(_)) {
            next(&t, at)?
        } else {
            at
        };
        let added = db
            .execute(
                "INSERT INTO routine(spec,action,label,due) SELECT ?,?,?,?
             WHERE (SELECT count(*) FROM routine)<32",
                params![self.when, self.action, self.message, due],
            )
            .map_err(|e| {
                if e.sqlite_error().is_some_and(|err| {
                    err.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                }) {
                    anyhow::anyhow!("This routine already exists. Check whether it is paused.")
                } else {
                    e.into()
                }
            })?;
        ensure!(added == 1, "Limit of 32 routines reached");
        Ok(())
    }
}
pub fn init(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS routine(id INTEGER PRIMARY KEY AUTOINCREMENT,spec TEXT NOT NULL,action TEXT NOT NULL,label TEXT NOT NULL,due INTEGER NOT NULL,paused INTEGER DEFAULT 0,latched INTEGER DEFAULT 0,UNIQUE(spec,action,label));
 CREATE TABLE IF NOT EXISTS routine_log(id INTEGER PRIMARY KEY AUTOINCREMENT,job INTEGER,at INTEGER,result TEXT);")?;
    Ok(())
}

struct Sample {
    disk: Option<u64>,
    ram: u64,
}
impl Sample {
    fn collect() -> Self {
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        Self {
            disk: fs2::available_space(engine::data_dir()).ok(),
            ram: sys.available_memory(),
        }
    }
    fn text(&self) -> String {
        format!(
            "Free disk: {} · available RAM: {} MB",
            self.disk
                .map(|d| format!("{:.1} GB", d as f64 / 1e9))
                .unwrap_or_else(|| "unknown".into()),
            self.ram / 1_000_000
        )
    }
}

struct Fired {
    id: i64,
    text: String,
    ai: bool,
}
// Claim and log in one transaction. Coalesce missed runs after sleep; never replay a backlog.
fn due(db: &mut Connection, at: i64, sample: &Sample) -> Result<Vec<Fired>> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let rows = tx
        .prepare("SELECT id,spec,action,label,latched FROM routine WHERE paused=0 AND due<=?")?
        .query_map([at], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut jobs = vec![];
    for (id, spec, action, label, latch) in rows {
        let t = trigger(&spec)?;
        let low = match &t {
            Trigger::Clock(_) => false,
            Trigger::Disk(n) => sample.disk.map_or(latch, |d| d < *n),
            Trigger::Ram(n) => sample.ram < *n,
        };
        tx.execute(
            "UPDATE routine SET due=?,latched=? WHERE id=?",
            params![next(&t, at)?, low, id],
        )?;
        if !matches!(t, Trigger::Clock(_)) && (!low || latch) {
            continue;
        }
        let text = if action == "reminder" {
            label
        } else {
            format!("{label} · {}", sample.text())
        };
        tx.execute(
            "INSERT INTO routine_log(job,at,result) VALUES(?,?,?)",
            params![id, at, text],
        )?;
        jobs.push(Fired {
            id: tx.last_insert_rowid(),
            text,
            ai: action == "report",
        });
    }
    tx.execute(
        "DELETE FROM routine_log WHERE id <= (SELECT max(id) FROM routine_log)-200",
        [],
    )?;
    tx.commit()?;
    Ok(jobs)
}
async fn summarize(at: Endpoint, stats: String) -> Result<String> {
    crate::servers::require_allowed(&at.url)?;
    let v:Value=crate::local::direct_client()?.post(format!("{}/v1/chat/completions",at.url)).timeout(Duration::from_secs(45)).bearer_auth(&at.key).json(&at.request(json!({"messages":[{"role":"user","content":format!("Explain these measurements in one short sentence without guessing totals: {stats}")}],"max_tokens":90,"temperature":0}))).send().await?.error_for_status()?.json().await?;
    Ok(crate::local::prose(
        v["choices"][0]["message"]["content"]
            .as_str()
            .context("No summary")?,
        0,
    )
    .chars()
    .filter(|c| !c.is_control())
    .take(400)
    .collect())
}
/// Runs due routines in the background, at most once a second.
#[derive(Default)]
pub struct Ticker {
    /// The latest thing a routine wants the user to see.
    pub alert: String,
    last: i64,
    summary: Option<tokio::task::JoinHandle<(Vec<i64>, String)>>,
}
impl Ticker {
    /// Run whatever is due. Returns true when something happened that the user should see.
    pub async fn tick(&mut self, db: &mut Connection, endpoint: Option<Endpoint>) -> Result<bool> {
        if crate::lockdown::enabled() {
            if let Some(task) = self.summary.take() {
                task.abort();
            }
            return Ok(false);
        }
        let at = now();
        if self.last == at {
            return Ok(false);
        }
        self.last = at;
        let mut changed = false;
        if self.summary.as_ref().is_some_and(|s| s.is_finished())
            && let Ok((ids, text)) = self.summary.take().unwrap().await
        {
            for id in ids {
                db.execute(
                    "UPDATE routine_log SET result=result||? WHERE id=?",
                    params![format!(" · {text}"), id],
                )?;
            }
            changed = true;
        }
        if db
            .prepare_cached("SELECT 1 FROM routine WHERE paused=0 AND due<=?")?
            .exists([at])?
        {
            let sample = Sample::collect();
            let jobs = due(db, at, &sample)?;
            let mut ids = vec![];
            for job in jobs {
                self.alert = job.text;
                changed = true;
                if job.ai {
                    ids.push(job.id)
                }
            }
            if !ids.is_empty()
                && self.summary.is_none()
                && let Some(ep) = endpoint
            {
                self.summary = Some(tokio::spawn(async move {
                    (
                        ids,
                        crate::lockdown::online(summarize(ep, sample.text()))
                            .await
                            .and_then(|v| v)
                            .unwrap_or_else(|_| "Summary unavailable".into()),
                    )
                }));
            }
        }
        Ok(changed)
    }
}

/// A saved routine, for listing.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Routine {
    pub id: i64,
    pub paused: bool,
    pub spec: String,
    pub action: String,
    pub label: String,
    /// When it next runs, as local time.
    pub next: String,
}

/// Every saved routine, newest first.
pub fn list(db: &Connection) -> Result<Vec<Routine>> {
    Ok(db
        .prepare("SELECT id,paused,spec,action,label,due FROM routine ORDER BY id DESC")?
        .query_map([], |r| {
            Ok(Routine {
                id: r.get(0)?,
                paused: r.get(1)?,
                spec: r.get(2)?,
                action: r.get(3)?,
                label: r.get(4)?,
                next: stamp(r.get(5)?),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

/// What routines did recently, newest first: (when, what happened).
pub fn activity(db: &Connection, limit: u32) -> Result<Vec<(String, String)>> {
    Ok(db
        .prepare("SELECT at,result FROM routine_log ORDER BY id DESC LIMIT ?")?
        .query_map([limit], |r| Ok((stamp(r.get(0)?), r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Pause a routine, or resume it from now.
pub fn toggle(db: &Connection, id: i64) -> Result<()> {
    let paused: bool = db.query_row("SELECT paused FROM routine WHERE id=?", [id], |r| r.get(0))?;
    set_paused(db, id, !paused)
}

/// A stale view must never reverse a pause or move an already active job's due time.
pub fn set_paused(db: &Connection, id: i64, paused: bool) -> Result<()> {
    crate::lockdown::require_online()?;
    let changed = if paused {
        db.execute("UPDATE routine SET paused=1 WHERE id=? AND paused=0", [id])?
    } else {
        let spec: String =
            db.query_row("SELECT spec FROM routine WHERE id=?", [id], |r| r.get(0))?;
        db.execute(
            "UPDATE routine SET paused=0,due=?,latched=0 WHERE id=? AND paused=1",
            params![next(&trigger(&spec)?, now())?, id],
        )?
    };
    ensure!(changed == 1, "Routine changed. Refresh the list.");
    Ok(())
}

pub fn delete(db: &Connection, id: i64) -> Result<()> {
    crate::lockdown::require_online()?;
    ensure!(
        db.execute("DELETE FROM routine WHERE id=?", [id])? == 1,
        "Routine no longer exists"
    );
    Ok(())
}

/// A dropped reply means the outcome is unknown, even if the UI already wrote to SQLite.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Saved,
    Declined,
    ReviewRequired,
    Failed(String),
}
pub type Reply = tokio::sync::oneshot::Sender<Decision>;

/// Give the UI and the tool dispatcher the same result of a single save attempt.
pub fn decide(db: &Connection, p: &Proposal, approve: bool, reply: Reply) -> Result<bool> {
    ensure!(
        !reply.is_closed(),
        "Routine request expired. Nothing saved."
    );
    if !approve {
        let _ = reply.send(Decision::Declined);
        return Ok(false);
    }
    if let Err(e) = p.save(db, now()) {
        let message = format!("Could not save routine: {e}");
        let _ = reply.send(Decision::Failed(message.clone()));
        anyhow::bail!(message);
    }
    let _ = reply.send(Decision::Saved);
    Ok(true)
}

#[test]
fn approvals_report_save_failure_without_replacing_jobs() -> Result<()> {
    use tokio::sync::oneshot::channel;
    let db = Connection::open_in_memory()?;
    init(&db)?;
    let p = Proposal::parse(&json!({"when":"* * * * *","action":"reminder","message":"Test"}))?;
    let (tx, mut rx) = channel();
    assert!(!decide(&db, &p, false, tx)?);
    assert_eq!(rx.try_recv()?, Decision::Declined);
    let (tx, rx) = channel();
    drop(rx);
    assert!(decide(&db, &p, true, tx).is_err());
    assert!(list(&db)?.is_empty());
    let (tx, mut rx) = channel();
    assert!(decide(&db, &p, true, tx)?);
    assert_eq!(rx.try_recv()?, Decision::Saved);
    let id = list(&db)?[0].id;
    set_paused(&db, id, true)?;
    let (tx, mut rx) = channel();
    let err = decide(&db, &p, true, tx).unwrap_err().to_string();
    assert!(err.contains("already exists"));
    assert_eq!(rx.try_recv()?, Decision::Failed(err));
    let rows = list(&db)?;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].paused && rows[0].id == id);
    db.execute_batch("PRAGMA query_only = ON")?;
    let (tx, mut rx) = channel();
    let other = Proposal {
        message: "Another".into(),
        ..p
    };
    let err = decide(&db, &other, true, tx).unwrap_err().to_string();
    assert_eq!(rx.try_recv()?, Decision::Failed(err));
    assert_eq!(list(&db)?.len(), 1);
    Ok(())
}

#[test]
fn management_keeps_due_jobs_and_results() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    init(&db)?;
    let at = now();
    for label in ["first", "second"] {
        Proposal::parse(&json!({"when":"* * * * *","action":"reminder","message":label}))?
            .save(&db, at - 120)?;
    }
    let rows = list(&db)?;
    let sample = Sample { disk: None, ram: 0 };
    set_paused(&db, rows[0].id, true)?;
    assert!(set_paused(&db, rows[1].id, false).is_err());
    assert_eq!(due(&mut db, at, &sample)?.len(), 1);
    assert_eq!(activity(&db, 1)?[0].1, "first");
    set_paused(&db, rows[0].id, false)?;
    delete(&db, rows[1].id)?;
    assert!(delete(&db, rows[1].id).is_err());
    assert!(due(&mut db, at, &sample)?.is_empty());
    assert_eq!(due(&mut db, at + 120, &sample)?.len(), 1);
    assert_eq!(activity(&db, 2)?[0].1, "second");
    Ok(())
}

#[test]
fn the_engine_is_told_what_a_routine_accepts() {
    let specs = crate::tools::specs();
    let schedule = specs
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == "schedule")
        .unwrap();
    let fields = &schedule["function"]["parameters"]["properties"];
    assert_eq!(fields["action"]["enum"], json!(ACTIONS));
}
