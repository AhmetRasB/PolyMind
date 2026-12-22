//! Recurrence rule (RFC 5545 `RRULE`) expansion on wall-clock dates.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Weekday};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    /// Raw UNTIL text (date, local date-time or UTC date-time); resolved by the caller.
    pub until: Option<String>,
    pub by_day: Vec<(i32, Weekday)>,
    pub by_monthday: Vec<i32>,
    pub by_month: Vec<u32>,
    pub by_setpos: Vec<i32>,
    pub wkst: Weekday,
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s.to_ascii_uppercase().as_str() {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

pub fn parse_rule(text: &str) -> Option<Rule> {
    let mut r = Rule { freq: Freq::Daily, interval: 1, count: None, until: None, by_day: vec![], by_monthday: vec![], by_month: vec![], by_setpos: vec![], wkst: Weekday::Mon };
    let mut have_freq = false;
    for part in text.split(';') {
        let Some((k, v)) = part.split_once('=') else { continue };
        let ints = |v: &str| v.split(',').filter_map(|x| x.trim().parse::<i32>().ok()).collect::<Vec<_>>();
        match k.trim().to_ascii_uppercase().as_str() {
            "FREQ" => {
                r.freq = match v.trim().to_ascii_uppercase().as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    _ => return None,
                };
                have_freq = true;
            }
            "INTERVAL" => r.interval = v.trim().parse::<u32>().ok().filter(|n| *n > 0).unwrap_or(1),
            "COUNT" => r.count = v.trim().parse().ok(),
            "UNTIL" => r.until = Some(v.trim().to_string()),
            "BYDAY" => {
                for d in v.split(',') {
                    let d = d.trim();
                    // the weekday is the last two characters; `get`, not `split_at`, so a non-ASCII value cannot panic
                    let Some((ord, wd)) = d.len().checked_sub(2).and_then(|i| Some((d.get(..i)?, d.get(i..)?))) else { continue };
                    let ord = if ord.is_empty() { 0 } else { ord.parse::<i32>().unwrap_or(0) };
                    if let Some(w) = weekday(wd) {
                        r.by_day.push((ord, w));
                    }
                }
            }
            "BYMONTHDAY" => r.by_monthday = ints(v),
            "BYMONTH" => r.by_month = ints(v).into_iter().filter(|m| (1..=12).contains(m)).map(|m| m as u32).collect(),
            "BYSETPOS" => r.by_setpos = ints(v),
            "WKST" => r.wkst = weekday(v.trim()).unwrap_or(Weekday::Mon),
            _ => {}
        }
    }
    have_freq.then_some(r)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    NaiveDate::from_ymd_opt(ny, nm, 1).and_then(|d| d.pred_opt()).map(|d| d.day()).unwrap_or(30)
}

fn add_months(y: i32, m: u32, k: i64) -> Option<(i32, u32)> {
    let total = (i64::from(y) * 12 + i64::from(m) - 1).checked_add(k)?;
    Some((i32::try_from(total.div_euclid(12)).ok()?, (total.rem_euclid(12)) as u32 + 1))
}

/// Dates of one month selected by BYMONTHDAY / BYDAY (or `default_day` when neither is given).
fn month_dates(y: i32, m: u32, r: &Rule, default_day: u32) -> Vec<NaiveDate> {
    let dim = days_in_month(y, m) as i32;
    let mut out: Vec<NaiveDate> = vec![];
    let by_day_dates = |r: &Rule| -> Vec<NaiveDate> {
        let mut v = vec![];
        for (ord, wd) in &r.by_day {
            let all: Vec<NaiveDate> = (1..=dim as u32).filter_map(|d| NaiveDate::from_ymd_opt(y, m, d)).filter(|d| d.weekday() == *wd).collect();
            if *ord == 0 {
                v.extend(all);
            } else if *ord > 0 {
                v.extend(all.get(*ord as usize - 1).copied());
            } else {
                let i = all.len() as i32 + *ord;
                if i >= 0 {
                    v.extend(all.get(i as usize).copied());
                }
            }
        }
        v
    };
    let by_md_dates = |r: &Rule| -> Vec<NaiveDate> {
        r.by_monthday
            .iter()
            .filter_map(|d| {
                let d = if *d < 0 { dim + 1 + *d } else { *d };
                (1..=dim).contains(&d).then(|| NaiveDate::from_ymd_opt(y, m, d as u32)).flatten()
            })
            .collect()
    };
    match (r.by_monthday.is_empty(), r.by_day.is_empty()) {
        (true, true) => out.extend(NaiveDate::from_ymd_opt(y, m, default_day)),
        (false, true) => out = by_md_dates(r),
        (true, false) => out = by_day_dates(r),
        (false, false) => {
            let md = by_md_dates(r);
            out = by_day_dates(r).into_iter().filter(|d| md.contains(d)).collect();
        }
    }
    out.sort();
    out.dedup();
    out
}

fn week_start(d: NaiveDate, wkst: Weekday) -> NaiveDate {
    let back = (d.weekday().num_days_from_monday() + 7 - wkst.num_days_from_monday()) % 7;
    d - Duration::days(i64::from(back))
}

fn setpos(mut v: Vec<NaiveDate>, pos: &[i32]) -> Vec<NaiveDate> {
    if pos.is_empty() {
        return v;
    }
    v.sort();
    let n = v.len() as i32;
    let mut out: Vec<NaiveDate> = pos
        .iter()
        .filter_map(|p| {
            let i = if *p > 0 { *p - 1 } else { n + *p };
            (0..n).contains(&i).then(|| v[i as usize])
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Dates of the `k`-th period of the rule (sorted), before filtering by DTSTART / COUNT / UNTIL.
fn period_dates(r: &Rule, start: NaiveDate, k: i64) -> Option<(NaiveDate, Vec<NaiveDate>)> {
    let step = i64::from(r.interval).checked_mul(k)?;
    let month_ok = |d: &NaiveDate| r.by_month.is_empty() || r.by_month.contains(&d.month());
    match r.freq {
        Freq::Daily => {
            let d = start.checked_add_signed(Duration::try_days(step)?)?;
            let md_ok = r.by_monthday.is_empty() || {
                let dim = days_in_month(d.year(), d.month()) as i32;
                r.by_monthday.iter().any(|x| if *x < 0 { dim + 1 + *x == d.day() as i32 } else { *x == d.day() as i32 })
            };
            let wd_ok = r.by_day.is_empty() || r.by_day.iter().any(|(_, w)| *w == d.weekday());
            Some((d, if month_ok(&d) && md_ok && wd_ok { vec![d] } else { vec![] }))
        }
        Freq::Weekly => {
            let ws = week_start(start, r.wkst).checked_add_signed(Duration::try_weeks(step)?)?;
            let wds: Vec<Weekday> = if r.by_day.is_empty() { vec![start.weekday()] } else { r.by_day.iter().map(|(_, w)| *w).collect() };
            let mut v: Vec<NaiveDate> = wds
                .iter()
                .filter_map(|w| ws.checked_add_signed(Duration::days(i64::from((w.num_days_from_monday() + 7 - r.wkst.num_days_from_monday()) % 7))))
                .filter(|d| month_ok(d))
                .collect();
            v.sort();
            v.dedup();
            Some((ws, setpos(v, &r.by_setpos)))
        }
        Freq::Monthly => {
            let (y, m) = add_months(start.year(), start.month(), step)?;
            let first = NaiveDate::from_ymd_opt(y, m, 1)?;
            let v = if r.by_month.is_empty() || r.by_month.contains(&m) { month_dates(y, m, r, start.day()) } else { vec![] };
            Some((first, setpos(v, &r.by_setpos)))
        }
        Freq::Yearly => {
            let y = start.year().checked_add(i32::try_from(step).ok()?)?;
            let months: Vec<u32> = if r.by_month.is_empty() { vec![start.month()] } else { r.by_month.clone() };
            let mut v = vec![];
            for m in months {
                v.extend(month_dates(y, m, r, start.day()));
            }
            v.sort();
            v.dedup();
            Some((NaiveDate::from_ymd_opt(y, 1, 1)?, setpos(v, &r.by_setpos)))
        }
    }
}

/// Index of the first period that may hold an occurrence which is not `too_early`. Every date of period `k` is
/// before the start of period `k + 1`, so when that start is already too early the whole period is. Without COUNT
/// those periods need not be walked one by one: a daily series begun decades ago (thousands of feeds' worth of
/// work per refresh) jumps straight to the window. With COUNT every occurrence must be counted, so it starts at 0.
fn first_useful_period(r: &Rule, start: NaiveDate, too_early: &dyn Fn(NaiveDateTime) -> bool) -> i64 {
    if r.count.is_some() {
        return 0;
    }
    let all_early = |k: i64| -> bool {
        match k.checked_add(1).and_then(|k1| period_dates(r, start, k1)) {
            Some((next_start, _)) => too_early(next_start.and_time(NaiveTime::MIN)),
            None => false,
        }
    };
    // largest k with all_early(k): all_early is true for a prefix of k (period starts only grow)
    if !all_early(0) {
        return 0;
    }
    let (mut lo, mut hi) = (0i64, 1i64);
    while all_early(hi) {
        lo = hi;
        hi = match hi.checked_mul(2) {
            Some(h) if h <= 1 << 40 => h,
            _ => return lo + 1,
        };
    }
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if all_early(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo + 1
}

/// Occurrence start times (wall clock) from `dtstart` on, until `past_end(dt)` says an occurrence is past the
/// end of the window. `after_until(dt)` stops at UNTIL. Occurrences for which `too_early(dt)` holds still count
/// toward COUNT but are not returned (they end before the window), so a long-running series is not cut off by
/// `cap` before it reaches the window. At most `cap` are returned.
pub fn expand(
    r: &Rule,
    dtstart: NaiveDateTime,
    past_end: &dyn Fn(NaiveDateTime) -> bool,
    after_until: &dyn Fn(NaiveDateTime) -> bool,
    too_early: &dyn Fn(NaiveDateTime) -> bool,
    cap: usize,
) -> Vec<NaiveDateTime> {
    let start_date = dtstart.date();
    let time = dtstart.time();
    let mut out = vec![];
    let mut n: u32 = 0;
    let first = first_useful_period(r, start_date, too_early);
    for k in first..first.saturating_add(200_000) {
        let Some((period_start, dates)) = period_dates(r, start_date, k) else { break };
        // every date of a period is on or after its start, so a period that starts past the end is the last one
        if past_end(period_start.and_hms_opt(0, 0, 0).unwrap_or(dtstart)) {
            break;
        }
        for d in dates {
            let dt = d.and_time(time);
            if dt < dtstart {
                continue;
            }
            if after_until(dt) {
                return out;
            }
            n += 1;
            if r.count.is_some_and(|c| n > c) {
                return out;
            }
            if past_end(dt) {
                return out;
            }
            if too_early(dt) {
                continue;
            }
            out.push(dt);
            if out.len() >= cap {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }
    fn run(rule: &str, start: NaiveDateTime, end: NaiveDateTime) -> Vec<NaiveDateTime> {
        let r = parse_rule(rule).unwrap();
        expand(&r, start, &|d| d > end, &|_| false, &|_| false, 1000)
    }

    #[test]
    fn early_occurrences_do_not_use_up_the_cap_but_count_toward_count() {
        // a daily series that started ~5 years before the window: the window must still get its occurrences
        let r = parse_rule("FREQ=DAILY").unwrap();
        let from = dt(2026, 1, 1, 0);
        let v = expand(&r, dt(2021, 1, 1, 9), &|d| d >= dt(2026, 1, 8, 0), &|_| false, &|d| d < from, 100);
        assert_eq!(v.len(), 7);
        assert_eq!(v[0], dt(2026, 1, 1, 9));
        // COUNT is counted from DTSTART, skipped occurrences included
        let r = parse_rule("FREQ=DAILY;COUNT=5").unwrap();
        let v = expand(&r, dt(2025, 12, 29, 9), &|d| d >= dt(2026, 2, 1, 0), &|_| false, &|d| d < from, 100);
        assert_eq!(v, vec![dt(2026, 1, 1, 9), dt(2026, 1, 2, 9)]);
    }

    #[test]
    fn skipping_early_periods_changes_nothing() {
        let from = dt(2026, 3, 10, 0);
        let to = dt(2026, 9, 1, 0);
        for rule in [
            "FREQ=DAILY",
            "FREQ=DAILY;INTERVAL=3;BYDAY=MO,TU",
            "FREQ=WEEKLY;INTERVAL=3;BYDAY=MO,FR;WKST=SU",
            "FREQ=MONTHLY;BYDAY=-1FR",
            "FREQ=MONTHLY;INTERVAL=5;BYMONTHDAY=31",
            "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29",
            "FREQ=DAILY;UNTIL=20260401T000000Z",
        ] {
            let r = parse_rule(rule).unwrap();
            for start in [dt(1990, 1, 31, 9), dt(2025, 12, 30, 23), dt(2026, 3, 9, 8), dt(2026, 6, 1, 9)] {
                let all = expand(&r, start, &|d| d >= to, &|_| false, &|_| false, 100_000);
                let want: Vec<_> = all.into_iter().filter(|d| *d >= from).collect();
                let got = expand(&r, start, &|d| d >= to, &|_| false, &|d| d < from, 100_000);
                assert_eq!(got, want, "{rule} from {start}");
            }
        }
    }

    #[test]
    fn very_old_series_still_reaches_the_window() {
        // more than 200 000 days before the window: walking day by day would give up first
        let r = parse_rule("FREQ=DAILY").unwrap();
        let from = dt(2026, 1, 1, 0);
        let v = expand(&r, dt(1400, 1, 1, 9), &|d| d >= dt(2026, 1, 3, 0), &|_| false, &|d| d < from, 100);
        assert_eq!(v, vec![dt(2026, 1, 1, 9), dt(2026, 1, 2, 9)]);
    }

    #[test]
    fn non_ascii_byday_is_ignored_not_a_panic() {
        let r = parse_rule("FREQ=WEEKLY;BYDAY=\u{c7}a,\u{e7},-1\u{15f}U,MO").unwrap();
        assert_eq!(r.by_day, vec![(0, Weekday::Mon)]);
    }

    #[test]
    fn huge_interval_and_odd_values_do_not_panic() {
        for rule in ["FREQ=WEEKLY;INTERVAL=4294967295", "FREQ=MONTHLY;INTERVAL=4294967295;BYDAY=-2147483648MO", "FREQ=YEARLY;INTERVAL=4294967295;BYSETPOS=-2147483648", "FREQ=DAILY;BYMONTHDAY=-2147483648"] {
            let _ = run(rule, dt(2026, 1, 1, 9), dt(2027, 1, 1, 0));
        }
    }

    #[test]
    fn weekly_by_day_with_interval() {
        // Monday 2026-01-05, every 2 weeks on Mon and Wed
        let v = run("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE", dt(2026, 1, 5, 9), dt(2026, 2, 1, 0));
        let days: Vec<u32> = v.iter().map(|d| d.day()).collect();
        assert_eq!(days, vec![5, 7, 19, 21]);
    }

    #[test]
    fn count_and_monthly_ordinal() {
        let v = run("FREQ=DAILY;COUNT=3", dt(2026, 1, 30, 9), dt(2026, 12, 1, 0));
        assert_eq!(v.len(), 3);
        // second Tuesday of each month
        let v = run("FREQ=MONTHLY;BYDAY=2TU", dt(2026, 1, 13, 10), dt(2026, 4, 30, 0));
        assert_eq!(v.iter().map(|d| (d.month(), d.day())).collect::<Vec<_>>(), vec![(1, 13), (2, 10), (3, 10), (4, 14)]);
        // last day of the month
        let v = run("FREQ=MONTHLY;BYMONTHDAY=-1", dt(2026, 1, 31, 10), dt(2026, 3, 31, 23));
        assert_eq!(v.iter().map(|d| d.day()).collect::<Vec<_>>(), vec![31, 28, 31]);
    }

    #[test]
    fn monthly_skips_missing_days_and_yearly_works() {
        let v = run("FREQ=MONTHLY", dt(2026, 1, 31, 10), dt(2026, 5, 31, 23));
        assert_eq!(v.iter().map(|d| d.month()).collect::<Vec<_>>(), vec![1, 3, 5]);
        let v = run("FREQ=YEARLY;BYMONTH=6;BYMONTHDAY=15", dt(2024, 6, 15, 8), dt(2026, 12, 31, 0));
        assert_eq!(v.len(), 3);
    }
}
