//! Cron expressions: parsing, the next run times, and a plain English reading.
//! Everything is in local wall-clock time, which is what cron itself uses.

/// A minute of local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

impl Moment {
    /// From `YYYY-MM-DD HH:MM` (a `T` between date and time works too).
    pub fn parse(s: &str) -> Option<Moment> {
        let v: Vec<i64> = s
            .trim()
            .split(['-', ' ', 'T', ':'])
            .map(|p| p.parse().ok())
            .collect::<Option<_>>()?;
        let [year, month, day, hour, minute] = v[..] else {
            return None;
        };
        Some(Moment {
            year,
            month: month as u32,
            day: day as u32,
            hour: hour as u32,
            minute: minute as u32,
        })
    }
}

impl std::fmt::Display for Moment {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "{} {:04}-{:02}-{:02} {:02}:{:02}",
            &DAYS[weekday(self.year, self.month, self.day) as usize][..3],
            self.year,
            self.month,
            self.day,
            self.hour,
            self.minute
        )
    }
}

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn month_days(y: i64, m: u32) -> u32 {
    match m {
        2 => 28 + u32::from(leap(y)),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 0 is Sunday (Sakamoto's method).
pub fn weekday(y: i64, m: u32, d: u32) -> u32 {
    const T: [i64; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    (y + y / 4 - y / 100 + y / 400 + T[m as usize - 1] + i64::from(d)).rem_euclid(7) as u32
}

/// One field as a set of allowed values.
#[derive(Clone, Debug, PartialEq)]
struct Field {
    values: Vec<u32>,
    /// Written with a leading `*`; matters for the two day fields.
    star: bool,
    /// Every value is allowed.
    full: bool,
}

struct Kind {
    name: &'static str,
    low: u32,
    high: u32,
    names: &'static [&'static str],
}

const KINDS: [Kind; 5] = [
    Kind {
        name: "minute",
        low: 0,
        high: 59,
        names: &[],
    },
    Kind {
        name: "hour",
        low: 0,
        high: 23,
        names: &[],
    },
    Kind {
        name: "day of month",
        low: 1,
        high: 31,
        names: &[],
    },
    Kind {
        name: "month",
        low: 1,
        high: 12,
        names: &MONTHS,
    },
    // 7 is Sunday too.
    Kind {
        name: "day of week",
        low: 0,
        high: 7,
        names: &DAYS,
    },
];

fn value(s: &str, k: &Kind) -> Result<u32, String> {
    if s.len() == 3 {
        if let Some(i) = k.names.iter().position(|n| n[..3].eq_ignore_ascii_case(s)) {
            return Ok(i as u32 + k.low);
        }
    }
    match s.parse::<u32>() {
        Ok(n) if s.bytes().all(|b| b.is_ascii_digit()) && (k.low..=k.high).contains(&n) => Ok(n),
        _ => Err(format!(
            "'{s}' is not a {} ({} to {})",
            k.name, k.low, k.high
        )),
    }
}

fn field(s: &str, k: &Kind) -> Result<Field, String> {
    let mut set = std::collections::BTreeSet::new();
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, n)) => {
                let n: u32 =
                    n.parse().ok().filter(|n| *n > 0).ok_or_else(|| {
                        format!("'{part}' has a bad step in the {} field", k.name)
                    })?;
                (r, Some(n))
            }
            None => (part, None),
        };
        let (lo, hi) = if range == "*" {
            (k.low, if k.high == 7 { 6 } else { k.high })
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a, k)?, value(b, k)?)
        } else {
            let v = value(range, k)?;
            if step.is_some() {
                return Err(format!("'{part}': a step needs a range or *, as in */5"));
            }
            (v, v)
        };
        if lo > hi {
            return Err(format!("'{range}' runs backwards in the {} field", k.name));
        }
        set.extend((lo..=hi).step_by(step.unwrap_or(1) as usize));
    }
    if k.high == 7 && set.remove(&7) {
        set.insert(0);
    }
    let all = if k.high == 7 { 7 } else { k.high - k.low + 1 };
    Ok(Field {
        full: set.len() as u32 == all,
        values: set.into_iter().collect(),
        star: s.starts_with('*'),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Reboot,
    Times(Box<Times>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Times {
    minute: Field,
    hour: Field,
    day: Field,
    month: Field,
    week: Field,
}

/// `@daily` and friends, written out.
fn nickname(s: &str) -> Option<&'static str> {
    Some(match s {
        "@yearly" | "@annually" => "0 0 1 1 *",
        "@monthly" => "0 0 1 * *",
        "@weekly" => "0 0 * * 0",
        "@daily" | "@midnight" => "0 0 * * *",
        "@hourly" => "0 * * * *",
        _ => return None,
    })
}

impl Expr {
    pub fn parse(s: &str) -> Result<Expr, String> {
        let s = s.trim();
        if s == "@reboot" {
            return Ok(Expr::Reboot);
        }
        let full = if s.starts_with('@') {
            nickname(s).ok_or_else(|| format!("unknown schedule '{s}'"))?
        } else {
            s
        };
        let f: Vec<&str> = full.split_whitespace().collect();
        if f.len() != 5 {
            return Err(format!(
                "a schedule has five fields (minute hour day month weekday), got {}",
                f.len()
            ));
        }
        let mut v = f
            .iter()
            .zip(&KINDS)
            .map(|(s, k)| field(s, k))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter();
        let mut next = || v.next().expect("five fields");
        Ok(Expr::Times(Box::new(Times {
            minute: next(),
            hour: next(),
            day: next(),
            month: next(),
            week: next(),
        })))
    }

    /// The first `n` runs after `from`. Empty when it never runs.
    pub fn next(&self, from: Moment, n: usize) -> Vec<Moment> {
        let mut out = vec![];
        let Expr::Times(t) = self else { return out };
        let (mut y, mut m, mut d) = (from.year, from.month, from.day);
        // 29 February can be eight years away (around 2100).
        for _ in 0..366 * 9 {
            if t.on_day(y, m, d) {
                for &hour in &t.hour.values {
                    for &minute in &t.minute.values {
                        let at = Moment {
                            year: y,
                            month: m,
                            day: d,
                            hour,
                            minute,
                        };
                        if at > from {
                            out.push(at);
                            if out.len() == n {
                                return out;
                            }
                        }
                    }
                }
            }
            d += 1;
            if d > month_days(y, m) {
                d = 1;
                m += 1;
                if m > 12 {
                    m = 1;
                    y += 1;
                }
            }
        }
        out
    }

    /// Both day fields are restricted, so cron runs when either matches.
    pub fn either_day(&self) -> bool {
        matches!(self, Expr::Times(t) if !t.day.star && !t.week.star)
    }

    pub fn english(&self) -> String {
        match self {
            Expr::Reboot => "when the machine starts".into(),
            Expr::Times(t) => t.english(),
        }
    }

    /// The same schedule as a systemd `OnCalendar=` value.
    pub fn on_calendar(&self) -> Result<String, String> {
        let Expr::Times(t) = self else {
            return Err("@reboot has no calendar time; use cron for it".into());
        };
        if self.either_day() {
            return Err(
                "a timer cannot say 'day of month or weekday'; give only one of the two".into(),
            );
        }
        let list = |f: &Field| {
            if f.full {
                "*".to_string()
            } else {
                f.values
                    .iter()
                    .map(|v| format!("{v:02}"))
                    .collect::<Vec<_>>()
                    .join(",")
            }
        };
        let week = if t.week.full {
            String::new()
        } else {
            let names: Vec<&str> = t
                .week
                .values
                .iter()
                .map(|v| &DAYS[*v as usize][..3])
                .collect();
            names.join(",") + " "
        };
        Ok(format!(
            "{week}*-{}-{} {}:{}:00",
            list(&t.month),
            list(&t.day),
            list(&t.hour),
            list(&t.minute)
        ))
    }
}

/// `a, b and c`
fn join(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// Values as names, a run of three or more as `first to last`.
fn spoken(values: &[u32], name: impl Fn(u32) -> String) -> String {
    let run = values.len() > 2 && values.windows(2).all(|w| w[1] == w[0] + 1);
    if run {
        format!("{} to {}", name(values[0]), name(values[values.len() - 1]))
    } else {
        join(&values.iter().map(|v| name(*v)).collect::<Vec<_>>())
    }
}

/// The step of values that cover the whole field evenly, such as 0,15,30,45.
fn every(f: &Field, size: u32) -> Option<u32> {
    let step = f.values.get(1)? - f.values[0];
    (f.values[0] == 0
        && size % step == 0
        && f.values.len() as u32 == size / step
        && f.values.windows(2).all(|w| w[1] - w[0] == step))
    .then_some(step)
}

impl Times {
    fn on_day(&self, y: i64, m: u32, d: u32) -> bool {
        if !self.month.values.contains(&m) {
            return false;
        }
        let day = self.day.values.contains(&d);
        let week = self.week.values.contains(&weekday(y, m, d));
        // cron's rule: with both fields restricted, either one is enough.
        if self.day.star || self.week.star {
            day && week
        } else {
            day || week
        }
    }

    fn english(&self) -> String {
        let (min, hr) = (&self.minute, &self.hour);
        let plural = |n: u32, unit: &str| {
            if n == 1 {
                format!("every {unit}")
            } else {
                format!("every {n} {unit}s")
            }
        };
        let past = || {
            if min.values == [0] {
                "on the hour".to_string()
            } else {
                format!(
                    "at {} minutes past the hour",
                    spoken(&min.values, |v| v.to_string())
                )
            }
        };
        let hours = || {
            format!(
                "in the hours {}",
                spoken(&hr.values, |v| format!("{v:02}:00"))
            )
        };
        let mut s = match (every(min, 60), hr.full) {
            (Some(n), true) => plural(n, "minute"),
            (Some(n), false) => format!("{} {}", plural(n, "minute"), hours()),
            (None, true) if min.values == [0] => "every hour".into(),
            (None, true) => format!("every hour {}", past()),
            (None, false) if min.values.len() * hr.values.len() <= 6 => {
                let times: Vec<String> = hr
                    .values
                    .iter()
                    .flat_map(|h| min.values.iter().map(move |m| format!("{h:02}:{m:02}")))
                    .collect();
                format!("at {}", join(&times))
            }
            (None, false) => match every(hr, 24) {
                Some(n) => format!("{} {}", plural(n, "hour"), past()),
                None => format!("{} {}", past(), hours()),
            },
        };
        let day = (!self.day.full).then(|| {
            format!(
                "on day {} of the month",
                spoken(&self.day.values, |v| v.to_string())
            )
        });
        let week = (!self.week.full).then(|| {
            format!(
                "on {}",
                spoken(&self.week.values, |v| DAYS[v as usize].to_string())
            )
        });
        match (day, week) {
            (Some(d), Some(w)) if !self.day.star && !self.week.star => {
                s.push_str(&format!(", {d} or {w}"))
            }
            (Some(d), Some(w)) => s.push_str(&format!(", {d} if it is also {}", &w[3..])),
            (Some(x), None) | (None, Some(x)) => s.push_str(&format!(", {x}")),
            (None, None) => {
                if s.starts_with("at ") {
                    s.push_str(" every day");
                }
            }
        }
        if !self.month.full {
            s.push_str(&format!(
                ", in {}",
                spoken(&self.month.values, |v| MONTHS[v as usize - 1].to_string())
            ));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(e: &str, from: &str, n: usize) -> Vec<String> {
        Expr::parse(e)
            .unwrap()
            .next(Moment::parse(from).unwrap(), n)
            .iter()
            .map(|m| m.to_string())
            .collect()
    }

    fn english(e: &str) -> String {
        Expr::parse(e).unwrap().english()
    }

    #[test]
    fn next_runs() {
        assert_eq!(
            next("30 2 * * *", "2026-12-25 10:00", 2),
            ["Sat 2026-12-26 02:30", "Sun 2026-12-27 02:30"]
        );
        // Strictly after the starting minute.
        assert_eq!(
            next("*/15 * * * *", "2026-12-31 23:45", 1),
            ["Fri 2027-01-01 00:00"]
        );
        assert_eq!(
            next("0 9 * * mon-fri", "2026-12-25 10:00", 1),
            ["Mon 2026-12-28 09:00"]
        );
        assert_eq!(
            next("0 0 29 2 *", "2097-01-01 00:00", 1),
            ["Fri 2104-02-29 00:00"]
        );
        assert!(next("0 0 31 2 *", "2026-01-01 00:00", 1).is_empty());
        assert_eq!(next("0 0 * * 7", "2026-12-25 10:00", 1).len(), 1);
    }

    #[test]
    fn either_day_field_is_enough_when_both_are_given() {
        assert_eq!(
            next("0 0 1 * 1", "2026-12-25 10:00", 2),
            ["Mon 2026-12-28 00:00", "Fri 2027-01-01 00:00"]
        );
        // A leading * keeps the ordinary "both" rule.
        assert_eq!(
            next("0 0 */2 * 1", "2026-12-25 10:00", 1),
            ["Mon 2027-01-11 00:00"]
        );
    }

    #[test]
    fn errors() {
        for bad in [
            "* * * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "*/0 * * * *",
            "5/10 * * * *",
            "9-5 * * * *",
            "* * * foo *",
            "@often",
            "+5 * * * *",
            "",
        ] {
            assert!(Expr::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn plain_english() {
        assert_eq!(english("30 2 * * *"), "at 02:30 every day");
        assert_eq!(english("@hourly"), "every hour");
        assert_eq!(english("*/5 * * * *"), "every 5 minutes");
        assert_eq!(english("* * * * *"), "every minute");
        assert_eq!(
            english("0 9,17 * * 1-5"),
            "at 09:00 and 17:00, on Monday to Friday"
        );
        assert_eq!(
            english("0 0 1 1,7 *"),
            "at 00:00, on day 1 of the month, in January and July"
        );
        assert_eq!(
            english("0 0 1 * 1"),
            "at 00:00, on day 1 of the month or on Monday"
        );
        assert_eq!(english("0 */2 * * *"), "every 2 hours on the hour");
        assert_eq!(
            english("*/10 9-17 * * *"),
            "every 10 minutes in the hours 09:00 to 17:00"
        );
        assert_eq!(english("@reboot"), "when the machine starts");
    }

    #[test]
    fn calendar() {
        let c = |e: &str| Expr::parse(e).unwrap().on_calendar();
        assert_eq!(c("30 2 * * 1-3").unwrap(), "Mon,Tue,Wed *-*-* 02:30:00");
        assert_eq!(c("*/30 * 1 6 *").unwrap(), "*-06-01 *:00,30:00");
        assert!(c("0 0 1 * 1").is_err());
        assert!(c("@reboot").is_err());
    }
}
