//! iCalendar (`.ics`) generator for chat-action meeting invites.

use chrono::{DateTime, Duration, FixedOffset, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone, Utc};

use crate::spec::CalendarEventSpec;
use crate::{ArtifactError, Rendered, Result};

pub fn render_ics(spec: &CalendarEventSpec) -> Result<Rendered> {
    if spec.title.trim().is_empty() {
        return Err(ArtifactError::Invalid("event title is empty".into()));
    }
    let now = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let uid = format!("{}@polymind", uuid::Uuid::new_v4());

    let (dtstart, dtend) = times(spec)?;
    let mut desc = spec.description.clone().unwrap_or_default();
    if let Some(u) = spec.url.as_deref().filter(|u| !u.trim().is_empty()) {
        if !desc.is_empty() {
            desc.push_str("\n\n");
        }
        desc.push_str(u);
    }

    let has_attendees = !spec.attendees.is_empty();
    let mut l: Vec<String> = vec![
        "BEGIN:VCALENDAR".into(),
        "VERSION:2.0".into(),
        "PRODID:-//Polymind//Artifact Studio//EN".into(),
        "CALSCALE:GREGORIAN".into(),
        format!("METHOD:{}", if has_attendees { "REQUEST" } else { "PUBLISH" }),
    ];
    if let Some(tz) = spec.timezone.as_deref().filter(|t| valid_tz(t)) {
        l.push(format!("X-WR-TIMEZONE:{tz}"));
    }
    l.push("BEGIN:VEVENT".into());
    l.push(format!("UID:{uid}"));
    l.push(format!("DTSTAMP:{now}"));
    l.push(dtstart);
    l.push(dtend);
    l.push(format!("SUMMARY:{}", esc(&spec.title)));
    if let Some(loc) = spec.location.as_deref().filter(|s| !s.is_empty()) {
        l.push(format!("LOCATION:{}", esc(loc)));
    }
    if !desc.is_empty() {
        l.push(format!("DESCRIPTION:{}", esc(&desc)));
    }
    if let Some(u) = spec.url.as_deref().filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
        if !u.contains(['\r', '\n', ' ']) {
            l.push(format!("URL:{u}"));
        }
    }
    if let Some(email) = spec.organizer_email.as_deref() {
        check_email(email)?;
        let cn = spec.organizer_name.as_deref().map(|n| format!(";CN={}", param(n))).unwrap_or_default();
        l.push(format!("ORGANIZER{cn}:mailto:{email}"));
    }
    for a in &spec.attendees {
        check_email(&a.email)?;
        let cn = a.name.as_deref().map(|n| format!(";CN={}", param(n))).unwrap_or_default();
        l.push(format!(
            "ATTENDEE{cn};ROLE={};PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{}",
            if a.optional { "OPT-PARTICIPANT" } else { "REQ-PARTICIPANT" },
            a.email
        ));
    }
    if let Some(r) = spec.rrule.as_deref().map(|r| r.trim().trim_start_matches("RRULE:")).filter(|r| !r.is_empty()) {
        if !r.chars().all(|c| c.is_ascii_alphanumeric() || "=;,:+-/".contains(c)) {
            return Err(ArtifactError::Invalid("invalid rrule".into()));
        }
        l.push(format!("RRULE:{r}"));
    }
    l.push("STATUS:CONFIRMED".into());
    l.push("SEQUENCE:0".into());
    if let Some(m) = spec.reminder_minutes {
        l.push("BEGIN:VALARM".into());
        l.push(format!("TRIGGER:-PT{}M", m.min(40_320)));
        l.push("ACTION:DISPLAY".into());
        l.push(format!("DESCRIPTION:{}", esc(&spec.title)));
        l.push("END:VALARM".into());
    }
    l.push("END:VEVENT".into());
    l.push("END:VCALENDAR".into());

    let mut out = String::new();
    for line in l {
        out.push_str(&fold(&line));
    }
    Ok(Rendered {
        bytes: out.into_bytes(),
        ext: "ics",
        summary: format!("Calendar event \"{}\" ({})", spec.title, spec.start),
    })
}

enum When {
    /// An instant with its original UTC offset (kept so an offset-less `end` can borrow it).
    Fixed(DateTime<FixedOffset>),
    Local(NaiveDateTime),
    Date(NaiveDate),
}

fn parse_when(s: &str, all_day: bool) -> Result<When> {
    let s = s.trim();
    if all_day {
        // `get` instead of slicing: a multi-byte character around byte 10 must not panic.
        let d = NaiveDate::parse_from_str(s.get(..10).unwrap_or(s), "%Y-%m-%d")
            .map_err(|_| ArtifactError::Invalid(format!("all-day date must be YYYY-MM-DD, got `{s}`")))?;
        return Ok(When::Date(d));
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(When::Fixed(dt));
    }
    // Near-RFC 3339 forms models often write: no seconds (`14:00+03:00`), a space instead of
    // `T`, a lowercase `z`, an offset without colon (`+0300`) or without minutes (`+03`).
    let mut norm = s.replacen(' ', "T", 1);
    if norm.ends_with(['Z', 'z']) {
        norm.pop();
        norm.push_str("+00:00");
    }
    for f in ["%Y-%m-%dT%H:%M:%S%.f%#z", "%Y-%m-%dT%H:%M%#z"] {
        if let Ok(dt) = DateTime::parse_from_str(&norm, f) {
            return Ok(When::Fixed(dt));
        }
    }
    for f in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"] {
        if let Ok(n) = NaiveDateTime::parse_from_str(&norm, f) {
            return Ok(When::Local(n));
        }
    }
    Err(ArtifactError::Invalid(format!("cannot parse date/time `{s}` (use RFC 3339 or YYYY-MM-DDTHH:MM)")))
}

fn times(spec: &CalendarEventSpec) -> Result<(String, String)> {
    let start = parse_when(&spec.start, spec.all_day)?;
    let dur = Duration::minutes(spec.duration_minutes.unwrap_or(60).clamp(1, 60 * 24 * 30) as i64);
    if spec.all_day {
        let When::Date(s) = start else { unreachable!() };
        let end = match &spec.end {
            Some(e) => match parse_when(e, true)? {
                When::Date(d) => next_day(d)?, // `end` is the last day, DTEND is exclusive
                _ => unreachable!(),
            },
            None => next_day(s)?,
        };
        if end <= s {
            return Err(ArtifactError::Invalid("event end is before start".into()));
        }
        return Ok((
            format!("DTSTART;VALUE=DATE:{}", s.format("%Y%m%d")),
            format!("DTEND;VALUE=DATE:{}", end.format("%Y%m%d")),
        ));
    }
    match start {
        When::Fixed(s) => {
            let e = match &spec.end {
                Some(e) => match parse_when(e, false)? {
                    When::Fixed(e) => e,
                    // An offset-less end is on the same clock as the start, not UTC.
                    When::Local(n) => s
                        .offset()
                        .from_local_datetime(&n)
                        .single()
                        .ok_or_else(|| ArtifactError::Invalid(format!("invalid end time `{e}`")))?,
                    When::Date(_) => unreachable!(),
                },
                None => s.checked_add_signed(dur).ok_or_else(out_of_range)?,
            };
            if e <= s {
                return Err(ArtifactError::Invalid("event end is before start".into()));
            }
            let f = |d: DateTime<Utc>| d.to_rfc3339_opts(SecondsFormat::Secs, true).replace(['-', ':'], "");
            Ok((format!("DTSTART:{}", f(s.with_timezone(&Utc))), format!("DTEND:{}", f(e.with_timezone(&Utc)))))
        }
        When::Local(s) => {
            let e = match &spec.end {
                Some(e) => match parse_when(e, false)? {
                    When::Local(n) => n,
                    // A floating start has no offset to compare an absolute end with; guessing
                    // (e.g. treating the start as UTC) silently shifts the meeting.
                    When::Fixed(_) => {
                        return Err(ArtifactError::Invalid(
                            "`end` has a UTC offset but `start` does not: give both with an offset or both without".into(),
                        ))
                    }
                    When::Date(_) => unreachable!(),
                },
                None => s.checked_add_signed(dur).ok_or_else(out_of_range)?,
            };
            if e <= s {
                return Err(ArtifactError::Invalid("event end is before start".into()));
            }
            let f = |d: NaiveDateTime| d.format("%Y%m%dT%H%M%S").to_string();
            Ok((format!("DTSTART:{}", f(s)), format!("DTEND:{}", f(e))))
        }
        When::Date(_) => unreachable!(),
    }
}

fn out_of_range() -> ArtifactError {
    ArtifactError::Invalid("date is out of range".into())
}

fn next_day(d: NaiveDate) -> Result<NaiveDate> {
    d.succ_opt().ok_or_else(out_of_range)
}

fn valid_tz(t: &str) -> bool {
    !t.is_empty() && t.len() < 64 && t.chars().all(|c| c.is_ascii_alphanumeric() || "/_+-".contains(c))
}

fn check_email(e: &str) -> Result<()> {
    let ok = e.contains('@')
        && !e.starts_with('@')
        && !e.ends_with('@')
        && !e.chars().any(|c| c.is_whitespace() || c.is_control() || "<>;,\"".contains(c));
    if ok {
        Ok(())
    } else {
        Err(ArtifactError::Invalid(format!("invalid email address `{e}`")))
    }
}

/// Escape iCalendar TEXT.
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            ';' => o.push_str("\\;"),
            ',' => o.push_str("\\,"),
            '\r' => {}
            '\n' => o.push_str("\\n"),
            c if c.is_control() => {}
            c => o.push(c),
        }
    }
    o
}

/// Parameter value (quoted, no quotes / control chars inside).
fn param(s: &str) -> String {
    let clean: String = s.chars().filter(|c| *c != '"' && !c.is_control()).collect();
    format!("\"{clean}\"")
}

/// Fold to 75 octets per line (RFC 5545), never splitting a UTF-8 character; CRLF terminated.
fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut cur = 0usize;
    for ch in line.chars() {
        let n = ch.len_utf8();
        if cur + n > 75 {
            out.push_str("\r\n ");
            cur = 1;
        }
        out.push(ch);
        cur += n;
    }
    out.push_str("\r\n");
    out
}
