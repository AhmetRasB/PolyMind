//! `.ics` text -> events inside a time window.

use std::collections::{HashMap, HashSet};

use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};

use crate::links::detect_link;
use crate::rrule::{expand, parse_rule};
use crate::tz::{from_utc_ms, resolve, to_utc_ms, vtimezone_zone, TzPart, Zone};
use crate::{Event, Person};

const MAX_EVENTS: usize = 5000;
const MAX_PER_SERIES: usize = 1500;
const DAY_MS: i64 = 86_400_000;
/// Longest all-day span honoured (about ten years); longer ones are clipped instead of overflowing.
const MAX_ALL_DAY_SPAN: i64 = 3660;

#[derive(Debug, Clone)]
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn param(&self, k: &str) -> Option<&str> {
        self.params.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str())
    }
}

/// Bytes of an `.ics` file -> text. Folded lines are joined before decoding: RFC 5545 folds by octets, so a fold
/// may split a multi-byte UTF-8 character (a Turkish letter, an emoji), which decoding first would turn into two
/// replacement characters.
pub fn decode_ics(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let nl = match (bytes[i], bytes.get(i + 1)) {
            (b'\r', Some(b'\n')) => 2,
            (b'\n', _) => 1,
            _ => 0,
        };
        if nl > 0 && matches!(bytes.get(i + nl), Some(b' ' | b'\t')) {
            i += nl + 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for raw in text.trim_start_matches('\u{feff}').split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if (line.starts_with(' ') || line.starts_with('\t')) && !out.is_empty() {
            out.last_mut().unwrap().push_str(&line[1..]);
        } else {
            out.push(line.to_string());
        }
    }
    out
}

fn parse_line(line: &str) -> Option<Prop> {
    let mut in_q = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_q = !in_q,
            ':' if !in_q => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    // an unbalanced quote in a parameter (`CN=O"Brien`) would otherwise hide every colon: fall back to the first
    let colon = colon.or_else(|| line.find(':'))?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts: Vec<String> = vec![];
    let mut cur = String::new();
    let mut q = false;
    for c in head.chars() {
        match c {
            '"' => {
                q = !q;
                cur.push(c);
            }
            ';' if !q => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    let name = parts.remove(0).trim().to_ascii_uppercase();
    if name.is_empty() {
        return None;
    }
    let params = parts
        .into_iter()
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.trim().to_ascii_uppercase(), v.trim().trim_matches('"').to_string()))
        })
        .collect();
    Some(Prop { name, params, value: value.to_string() })
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[derive(Debug, Clone, Copy)]
enum Dt {
    Date(NaiveDate),
    Time(NaiveDateTime, Zone),
}

struct Cx {
    /// Zones described by the feed's own `VTIMEZONE` blocks, by `TZID`.
    tz_zones: HashMap<String, Zone>,
    default_zone: Zone,
}

fn parse_dt_value(v: &str, p: Option<&Prop>, cx: &Cx) -> Option<Dt> {
    let v = v.trim();
    let date_only = p.and_then(|p| p.param("VALUE")).is_some_and(|x| x.eq_ignore_ascii_case("DATE")) || (v.len() == 8 && !v.contains('T'));
    if date_only {
        return NaiveDate::parse_from_str(v.get(..v.len().min(8))?, "%Y%m%d").ok().map(Dt::Date);
    }
    let utc = v.ends_with('Z') || v.ends_with('z');
    let core = v.trim_end_matches(['Z', 'z']);
    let n = NaiveDateTime::parse_from_str(core, "%Y%m%dT%H%M%S").or_else(|_| NaiveDateTime::parse_from_str(core, "%Y%m%dT%H%M")).ok()?;
    let zone = if utc {
        Zone::Utc
    } else if let Some(t) = p.and_then(|p| p.param("TZID")) {
        resolve(t, cx.tz_zones.get(t.trim()).copied())
    } else {
        cx.default_zone
    };
    Some(Dt::Time(n, zone))
}

fn parse_dt(p: &Prop, cx: &Cx) -> Option<Dt> {
    parse_dt_value(&p.value, Some(p), cx)
}

/// A date-time with its own zone (`TZID` or "Z"). One without is in the zone of the series' DTSTART
/// (RFC 5545 3.8.5, 3.8.4.4).
fn has_zone(p: &Prop, v: &str) -> bool {
    p.param("TZID").is_some() || v.trim().ends_with(['Z', 'z'])
}

fn midnight(d: NaiveDate) -> NaiveDateTime {
    d.and_time(NaiveTime::MIN)
}

fn dt_ms(d: Dt) -> i64 {
    match d {
        Dt::Date(d) => to_utc_ms(midnight(d), Zone::Floating),
        Dt::Time(n, z) => to_utc_ms(n, z),
    }
}

fn parse_duration(v: &str) -> Option<i64> {
    let s = v.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let s = s.strip_prefix('P')?;
    let mut total = 0i64;
    let mut num = String::new();
    let mut in_time = false;
    for c in s.chars() {
        match c {
            'T' => in_time = true,
            '0'..='9' => num.push(c),
            _ => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                let unit: i64 = match (c, in_time) {
                    ('W', _) => 7 * 86_400,
                    ('D', _) => 86_400,
                    ('H', true) => 3600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
                total = total.checked_add(n.checked_mul(unit)?)?;
            }
        }
    }
    let ms = total.checked_mul(1000)?;
    Some(if neg { -ms } else { ms })
}

fn person(p: &Prop) -> Person {
    let v = p.value.trim();
    let email = v
        .get(..7)
        .filter(|h| h.eq_ignore_ascii_case("mailto:"))
        .map(|_| v[7..].trim().to_string())
        .or_else(|| v.contains('@').then(|| v.to_string()))
        .filter(|e| !e.is_empty())
        // Exchange and others: `ATTENDEE;EMAIL=a@b.com:urn:uuid:...`
        .or_else(|| p.param("EMAIL").map(|e| e.trim().to_string()).filter(|e| e.contains('@')));
    Person { name: p.param("CN").map(unescape).filter(|n| !n.trim().is_empty()), email, status: p.param("PARTSTAT").map(|s| s.to_ascii_uppercase()) }
}

fn strip_html(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in s.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                // line breaks and block ends become new lines, so "a<br>b" does not read "ab"
                let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
                if matches!(name.as_str(), "br" | "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3") {
                    out.push('\n');
                }
            }
            _ if in_tag => {
                if tag.len() < 16 {
                    tag.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"")
}

pub(crate) fn clean_description(raw: &str) -> Option<String> {
    let t = if raw.contains("</") || raw.contains("<br") { strip_html(raw) } else { raw.to_string() };
    let lines: Vec<&str> = t.lines().map(str::trim).collect();
    let mut out = String::new();
    let mut blank = 0;
    for l in lines {
        if l.is_empty() {
            blank += 1;
            continue;
        }
        if blank > 0 && !out.is_empty() {
            out.push('\n');
        }
        blank = 0;
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(l);
    }
    let out: String = out.chars().take(600).collect();
    (!out.is_empty()).then_some(out)
}

#[derive(Default)]
struct Raw {
    props: Vec<Prop>,
}

impl Raw {
    fn get(&self, n: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == n)
    }
    fn all<'a>(&'a self, n: &'a str) -> impl Iterator<Item = &'a Prop> + 'a {
        self.props.iter().filter(move |p| p.name == n)
    }
    fn text(&self, n: &str) -> Option<String> {
        self.get(n).map(|p| unescape(&p.value)).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
}

/// Parse `text` and return the event occurrences that overlap `[from_ms, to_ms)`, sorted by start.
/// `Err` when the text is not an iCalendar document (for example an HTML sign-in page).
pub fn parse_events(text: &str, from_ms: i64, to_ms: i64) -> Result<Vec<Event>, String> {
    let lines = unfold(text);
    if !lines.iter().any(|l| l.trim().eq_ignore_ascii_case("BEGIN:VCALENDAR")) {
        return Err("this is not an iCalendar (.ics) document".into());
    }
    let mut stack: Vec<String> = vec![];
    let mut events: Vec<Raw> = vec![];
    let mut cal_props: Vec<Prop> = vec![];
    let mut tz_zones: HashMap<String, Zone> = HashMap::new();
    let mut cur_tz: Option<String> = None;
    let mut tz_parts: Vec<TzPart> = vec![];
    for line in &lines {
        let Some(p) = parse_line(line) else { continue };
        match p.name.as_str() {
            "BEGIN" => {
                let n = p.value.trim().to_ascii_uppercase();
                match n.as_str() {
                    "VEVENT" => events.push(Raw::default()),
                    "VTIMEZONE" => {
                        cur_tz = None;
                        tz_parts.clear();
                    }
                    "STANDARD" | "DAYLIGHT" if stack.last().map(String::as_str) == Some("VTIMEZONE") => {
                        tz_parts.push(TzPart { daylight: n == "DAYLIGHT", ..TzPart::default() });
                    }
                    _ => {}
                }
                stack.push(n);
            }
            "END" => {
                let n = p.value.trim().to_ascii_uppercase();
                if n == "VTIMEZONE" {
                    if let (Some(t), Some(z)) = (cur_tz.take(), vtimezone_zone(&tz_parts)) {
                        tz_zones.insert(t, z);
                    }
                    tz_parts.clear();
                }
                if stack.last() == Some(&n) {
                    stack.pop();
                }
            }
            _ => match stack.last().map(String::as_str) {
                Some("VEVENT") => events.last_mut().unwrap().props.push(p),
                Some("VCALENDAR") => cal_props.push(p),
                Some("VTIMEZONE") if p.name == "TZID" => cur_tz = Some(p.value.trim().trim_matches('"').to_string()),
                Some("STANDARD") | Some("DAYLIGHT") => {
                    if let Some(part) = tz_parts.last_mut() {
                        match p.name.as_str() {
                            "TZOFFSETTO" => part.offset_to = offset_secs(&p.value),
                            "DTSTART" => part.start = NaiveDateTime::parse_from_str(p.value.trim(), "%Y%m%dT%H%M%S").ok(),
                            "RRULE" => part.rrule = Some(p.value.trim().to_string()),
                            _ => {}
                        }
                    }
                }
                _ => {}
            },
        }
    }
    let default_zone = cal_props.iter().find(|p| p.name == "X-WR-TIMEZONE").map(|p| resolve(&p.value, None)).unwrap_or(Zone::Floating);
    let cx = Cx { tz_zones, default_zone };

    // Zone of each series' DTSTART, for RECURRENCE-ID values written without a zone.
    let mut series_zone: HashMap<String, Zone> = HashMap::new();
    for e in events.iter().filter(|e| e.get("RECURRENCE-ID").is_none()) {
        if let (Some(uid), Some(Dt::Time(_, z))) = (e.text("UID"), e.get("DTSTART").and_then(|p| parse_dt(p, &cx))) {
            series_zone.entry(uid).or_insert(z);
        }
    }
    let rid_ms = |e: &Raw| -> Option<i64> {
        let p = e.get("RECURRENCE-ID")?;
        Some(match parse_dt(p, &cx)? {
            Dt::Time(n, z) if !has_zone(p, &p.value) => to_utc_ms(n, e.text("UID").and_then(|u| series_zone.get(&u).copied()).unwrap_or(z)),
            d => dt_ms(d),
        })
    };

    // Changed single occurrences: they replace the instance of their series that starts at RECURRENCE-ID.
    let mut overridden: HashSet<(String, i64)> = HashSet::new();
    for e in &events {
        if let (Some(uid), Some(rid)) = (e.text("UID"), rid_ms(e)) {
            overridden.insert((uid, rid));
        }
    }

    let mut out: Vec<Event> = vec![];
    for e in &events {
        if out.len() >= MAX_EVENTS {
            break;
        }
        if e.text("STATUS").is_some_and(|s| s.eq_ignore_ascii_case("CANCELLED")) {
            continue;
        }
        let Some(start) = e.get("DTSTART").and_then(|p| parse_dt(p, &cx)) else { continue };
        let title = e.text("SUMMARY").unwrap_or_default();
        let uid = e.text("UID").unwrap_or_else(|| format!("{}-{}", title, dt_ms(start)));
        let all_day = matches!(start, Dt::Date(_));
        let start_ms = dt_ms(start);
        // length of the event
        let end_dt = e.get("DTEND").and_then(|p| parse_dt(p, &cx));
        let dur_ms: i64 = match (end_dt, e.get("DURATION").and_then(|p| parse_duration(&p.value))) {
            (Some(end), _) => (dt_ms(end) - start_ms).max(0),
            (None, Some(d)) => d.max(0),
            (None, None) => {
                if all_day {
                    86_400_000
                } else {
                    0
                }
            }
        };
        // Whole days of an all-day event. From the dates when both ends are dates: a span over a daylight-saving
        // change in the computer's zone is 23 or 25 hours long and must not lose a day.
        let day_span = if all_day {
            let days = match (start, end_dt) {
                (Dt::Date(s), Some(Dt::Date(en))) => (en - s).num_days(),
                _ => (dur_ms + DAY_MS / 2) / DAY_MS,
            };
            days.clamp(1, MAX_ALL_DAY_SPAN)
        } else {
            0
        };

        let organizer = e.get("ORGANIZER").map(person);
        let attendees: Vec<Person> = e.all("ATTENDEE").map(person).collect();
        let location = e.text("LOCATION");
        let description = e.get("DESCRIPTION").map(|p| unescape(&p.value));
        let link_srcs: Vec<String> = ["X-GOOGLE-CONFERENCE", "X-MICROSOFT-SKYPETEAMSMEETINGURL", "X-MICROSOFT-ONLINEMEETINGEXTERNALLINK", "URL", "LOCATION", "DESCRIPTION", "X-ALT-DESC"]
            .iter()
            .filter_map(|n| e.get(n).map(|p| unescape(&p.value)))
            .collect();
        let refs: Vec<&str> = link_srcs.iter().map(String::as_str).collect();
        let link = detect_link(&refs);
        let desc_clean = description.as_deref().and_then(clean_description);

        let make = |key_ms: i64, s_ms: i64, recurring: bool, all_day_start: Option<NaiveDate>| -> Event {
            let (e_ms, sd, ed) = if all_day {
                let sd = all_day_start.unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap());
                // checked: a series expanded towards the end of the calendar must not overflow the date
                let last = sd.checked_add_signed(Duration::days(day_span - 1)).unwrap_or(sd);
                let after = last.succ_opt().unwrap_or(last);
                (to_utc_ms(midnight(after), Zone::Floating), Some(sd.to_string()), Some(last.to_string()))
            } else {
                (s_ms.saturating_add(dur_ms), None, None)
            };
            Event {
                id: if recurring { format!("{uid}@{key_ms}") } else { uid.clone() },
                uid: uid.clone(),
                title: title.clone(),
                start_ms: s_ms,
                end_ms: e_ms,
                all_day,
                start_date: sd,
                end_date: ed,
                organizer: organizer.clone(),
                attendees: attendees.clone(),
                location: location.clone(),
                description: desc_clean.clone(),
                join_url: link.as_ref().map(|l| l.url.clone()),
                provider: link.as_ref().map(|l| l.provider.to_string()),
                recurring,
            }
        };
        let overlaps = |s: i64, e: i64| s < to_ms && (e > from_ms || (e == s && s >= from_ms));

        // RECURRENCE-ID: one changed occurrence of a series.
        if let Some(rid) = rid_ms(e) {
            let ev = make(rid, start_ms, true, if let Dt::Date(d) = start { Some(d) } else { None });
            if overlaps(ev.start_ms, ev.end_ms) {
                out.push(ev);
            }
            continue;
        }

        let rule = e.get("RRULE").and_then(|p| parse_rule(&p.value));
        let Some(rule) = rule else {
            let ev = make(start_ms, start_ms, false, if let Dt::Date(d) = start { Some(d) } else { None });
            if overlaps(ev.start_ms, ev.end_ms) {
                out.push(ev);
            }
            continue;
        };

        // series
        let (naive0, zone) = match start {
            Dt::Date(d) => (midnight(d), Zone::Floating),
            Dt::Time(n, z) => (n, z),
        };
        let ms_of = |n: NaiveDateTime| to_utc_ms(n, zone);
        let until_ms: Option<i64> = rule.until.as_deref().and_then(|u| {
            let dt = parse_dt_value(u, None, &cx)?;
            Some(match dt {
                Dt::Date(d) => ms_of(midnight(d) + Duration::days(1)) - 1,
                // a local UNTIL is in the zone of DTSTART, whatever the calendar's default zone is
                Dt::Time(n, _) => to_utc_ms(n, if u.ends_with('Z') || u.ends_with('z') { Zone::Utc } else { zone }),
            })
        });
        // Excluded instants, and excluded days (a date-only EXDATE, or any EXDATE of an all-day series).
        let mut ex: HashSet<i64> = HashSet::new();
        let mut ex_days: HashSet<NaiveDate> = HashSet::new();
        for p in e.all("EXDATE") {
            for v in p.value.split(',') {
                match parse_dt_value(v, Some(p), &cx) {
                    Some(Dt::Date(d)) => {
                        ex_days.insert(d);
                    }
                    Some(Dt::Time(n, _)) if all_day => {
                        ex_days.insert(n.date());
                    }
                    Some(Dt::Time(n, z)) => {
                        ex.insert(to_utc_ms(n, if has_zone(p, v) { z } else { zone }));
                    }
                    None => {}
                }
            }
        }
        let horizon = to_ms;
        let past_end = |n: NaiveDateTime| ms_of(n) >= horizon;
        let after_until = |n: NaiveDateTime| until_ms.is_some_and(|u| ms_of(n) > u);
        // Occurrences that end well before the window are skipped (they still count toward COUNT); the margin
        // covers daylight-saving shifts, the exact test is `overlaps` below.
        let span_ms = if all_day { day_span * DAY_MS } else { dur_ms };
        let too_early = |n: NaiveDateTime| ms_of(n).saturating_add(span_ms) < from_ms.saturating_sub(2 * DAY_MS);
        let mut starts: Vec<NaiveDateTime> = expand(&rule, naive0, &past_end, &after_until, &too_early, MAX_PER_SERIES);
        for p in e.all("RDATE") {
            for v in p.value.split(',') {
                // a PERIOD value ("start/end" or "start/duration") contributes its start
                let v = v.split('/').next().unwrap_or(v);
                match parse_dt_value(v, Some(p), &cx) {
                    Some(Dt::Date(d)) => starts.push(d.and_time(naive0.time())),
                    Some(Dt::Time(n, z)) if has_zone(p, v) && z != zone => {
                        if let Some(local) = from_utc_ms(to_utc_ms(n, z), zone) {
                            starts.push(local);
                        }
                    }
                    Some(Dt::Time(n, _)) => starts.push(n),
                    None => {}
                }
            }
        }
        starts.sort();
        starts.dedup();
        for n in starts {
            let key = ms_of(n);
            if ex.contains(&key) || ex_days.contains(&n.date()) || overridden.contains(&(uid.clone(), key)) {
                continue;
            }
            let ev = make(key, key, true, all_day.then(|| n.date()));
            if overlaps(ev.start_ms, ev.end_ms) {
                out.push(ev);
            }
        }
    }
    out.sort_by(|a, b| a.start_ms.cmp(&b.start_ms).then_with(|| a.title.cmp(&b.title)));
    // Ids must be unique (the UI keys rows by them): an event listed twice is dropped, and different events that
    // share a UID (some exporters write each instance of a series as its own VEVENT) get their start added.
    let mut seen: HashSet<(String, i64)> = HashSet::new();
    let mut ids: HashSet<String> = HashSet::new();
    let mut out: Vec<Event> = out
        .into_iter()
        .filter(|ev| seen.insert((ev.id.clone(), ev.start_ms)))
        .filter_map(|mut ev| {
            if !ids.insert(ev.id.clone()) {
                ev.id = format!("{}@{}", ev.id, ev.start_ms);
                if !ids.insert(ev.id.clone()) {
                    return None;
                }
            }
            Some(ev)
        })
        .collect();
    out.truncate(MAX_EVENTS);
    Ok(out)
}

fn offset_secs(v: &str) -> Option<i32> {
    let v = v.trim();
    let (sign, rest) = match v.chars().next()? {
        '-' => (-1, &v[1..]),
        '+' => (1, &v[1..]),
        _ => (1, v),
    };
    let h: i32 = rest.get(..2)?.parse().ok()?;
    let m: i32 = rest.get(2..4)?.parse().ok()?;
    let s: i32 = rest.get(4..6).and_then(|x| x.parse().ok()).unwrap_or(0);
    Some(sign * (h * 3600 + m * 60 + s))
}
