//! Turns the answer of a calendar MCP tool (Google Workspace `get_events`, Microsoft 365 `get-calendar-view`, ...)
//! into events. The answers are not standardised: JSON (Microsoft Graph shape, Google API shape) is read when it
//! is JSON, the "- "Title" (Starts: ..., Ends: ...) ID: ..." text of the Google Workspace server otherwise.
//! Anything that cannot be read is reported, never guessed.

use std::sync::OnceLock;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime};
use regex::Regex;
use serde_json::Value;

use crate::links::detect_link;
use crate::parse::clean_description;
use crate::tz::{resolve, to_utc_ms, Zone};
use crate::{Event, Person};

/// `2026-01-05T09:00:00.0000000` (+ optional zone name) or an RFC 3339 time -> ms.
pub fn wall_time_ms(text: &str, tzid: Option<&str>) -> Option<i64> {
    let t = text.trim();
    // "2026-01-05 09:00:00" -> "2026-01-05T09:00:00"
    let spaced;
    let t = match (t.get(..10), t.get(10..11), t.get(11..)) {
        (Some(d), Some(" "), Some(rest)) if !rest.is_empty() => {
            spaced = format!("{d}T{}", rest.trim_start());
            spaced.as_str()
        }
        _ => t,
    };
    if let Ok(d) = DateTime::parse_from_rfc3339(t) {
        return Some(d.timestamp_millis());
    }
    // offsets without a colon ("+0100"), or without seconds
    for f in ["%Y-%m-%dT%H:%M:%S%.f%z", "%Y-%m-%dT%H:%M%z"] {
        if let Ok(d) = DateTime::parse_from_str(t, f) {
            return Some(d.timestamp_millis());
        }
    }
    let core = t.trim_end_matches(['Z', 'z']);
    let core = core.split('.').next().unwrap_or(core);
    let n = NaiveDateTime::parse_from_str(core, "%Y-%m-%dT%H:%M:%S").or_else(|_| NaiveDateTime::parse_from_str(core, "%Y-%m-%dT%H:%M")).ok()?;
    let zone = if t.ends_with('Z') || t.ends_with('z') {
        Zone::Utc
    } else {
        tzid.map(|z| resolve(z, None)).unwrap_or(Zone::Floating)
    };
    Some(to_utc_ms(n, zone))
}

fn date_ms(d: NaiveDate) -> i64 {
    to_utc_ms(d.and_time(NaiveTime::MIN), Zone::Floating)
}

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|x| !x.is_empty()).map(str::to_string)
}

fn person_json(v: &Value) -> Person {
    let ea = v.get("emailAddress").unwrap_or(v);
    Person {
        name: ea.get("name").or_else(|| ea.get("displayName")).or_else(|| v.get("displayName")).and_then(s),
        email: ea.get("address").or_else(|| ea.get("email")).and_then(s),
        status: v.pointer("/status/response").or_else(|| v.get("responseStatus")).and_then(s).map(|x| match x.as_str() {
            // Graph reports the organizer's own answer as "organizer"
            "accepted" | "organizer" => "ACCEPTED".to_string(),
            "declined" => "DECLINED".to_string(),
            "tentativelyAccepted" | "tentative" => "TENTATIVE".to_string(),
            _ => "NEEDS-ACTION".to_string(),
        }),
    }
}

/// (ms, all_day, date)
fn when_json(v: &Value, all_day_hint: bool) -> Option<(i64, bool, Option<NaiveDate>)> {
    if let Some(txt) = v.as_str() {
        if txt.len() == 10 {
            let d = NaiveDate::parse_from_str(txt, "%Y-%m-%d").ok()?;
            return Some((date_ms(d), true, Some(d)));
        }
        return wall_time_ms(txt, None).map(|m| (m, false, None));
    }
    if let Some(d) = v.get("date").and_then(Value::as_str) {
        let d = NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()?;
        return Some((date_ms(d), true, Some(d)));
    }
    let dt = v.get("dateTime").and_then(Value::as_str)?;
    let tz = v.get("timeZone").and_then(Value::as_str);
    let ms = wall_time_ms(dt, tz)?;
    if all_day_hint {
        let d = NaiveDate::parse_from_str(dt.get(..10)?, "%Y-%m-%d").ok()?;
        return Some((date_ms(d), true, Some(d)));
    }
    Some((ms, false, None))
}

fn events_from_json(root: &Value) -> Option<Vec<Event>> {
    let arr = match root {
        Value::Array(a) => a,
        Value::Object(o) => ["value", "events", "items", "results"].iter().find_map(|k| o.get(*k).and_then(Value::as_array))?,
        _ => return None,
    };
    let mut out = vec![];
    for it in arr {
        if it.get("isCancelled").and_then(Value::as_bool) == Some(true) || it.get("status").and_then(Value::as_str).is_some_and(|x| x.eq_ignore_ascii_case("cancelled")) {
            continue;
        }
        let all_day = it.get("isAllDay").and_then(Value::as_bool).unwrap_or(false);
        let Some((start_ms, ad, sd)) = it.get("start").and_then(|v| when_json(v, all_day)) else { continue };
        let (end_ms, end_date) = match it.get("end").and_then(|v| when_json(v, all_day)) {
            Some((e, _, d)) => (e.max(start_ms), d),
            None => (start_ms, None),
        };
        let id = it.get("id").and_then(s).unwrap_or_else(|| format!("{start_ms}"));
        let title = it.get("subject").or_else(|| it.get("summary")).or_else(|| it.get("title")).and_then(s).unwrap_or_default();
        let location = it.get("location").and_then(|l| s(l).or_else(|| l.get("displayName").and_then(s)));
        let body = it.get("bodyPreview").or_else(|| it.get("description")).and_then(s);
        let mut srcs: Vec<String> = vec![];
        for p in ["/onlineMeeting/joinUrl", "/onlineMeetingUrl", "/hangoutLink", "/location/displayName", "/location"] {
            if let Some(x) = it.pointer(p).and_then(s) {
                srcs.push(x);
            }
        }
        if let Some(eps) = it.pointer("/conferenceData/entryPoints").and_then(Value::as_array) {
            srcs.extend(eps.iter().filter_map(|e| e.get("uri").and_then(s)));
        }
        srcs.extend(body.clone());
        srcs.extend(it.get("body").and_then(|b| b.get("content")).and_then(s));
        let refs: Vec<&str> = srcs.iter().map(String::as_str).collect();
        let link = detect_link(&refs);
        let attendees: Vec<Person> = it.get("attendees").and_then(Value::as_array).map(|a| a.iter().map(person_json).collect()).unwrap_or_default();
        let organizer = it.get("organizer").map(person_json).filter(|p| p.name.is_some() || p.email.is_some());
        out.push(Event {
            id: format!("mcp:{id}@{start_ms}"),
            uid: id,
            title,
            start_ms,
            end_ms,
            all_day: ad,
            start_date: sd.map(|d| d.to_string()),
            end_date: end_date.map(|d| if ad { (d - chrono::Duration::days(1)).max(sd.unwrap_or(d)).to_string() } else { d.to_string() }),
            organizer,
            attendees,
            location,
            // Google's description may be HTML
            description: body.as_deref().and_then(clean_description),
            join_url: link.as_ref().map(|l| l.url.clone()),
            provider: link.map(|l| l.provider.to_string()),
            recurring: false,
        });
    }
    Some(out)
}

fn head_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"^\s*-\s+"(.*)"\s+\(Starts:\s*([^,)]+?),\s*Ends:\s*([^)]+?)\)(.*)$"#).unwrap())
}

fn events_from_text(text: &str) -> Vec<Event> {
    let mut blocks: Vec<(regex::Captures, String)> = vec![];
    for line in text.lines() {
        if let Some(c) = head_re().captures(line) {
            blocks.push((c, String::new()));
        } else if let Some((_, b)) = blocks.last_mut() {
            b.push_str(line);
            b.push('\n');
        }
    }
    let mut out = vec![];
    for (c, rest) in blocks {
        let title = c[1].trim().to_string();
        let (a, b) = (c[2].trim(), c[3].trim());
        let all = a.len() == 10;
        let (start_ms, sd) = if all {
            let Ok(d) = NaiveDate::parse_from_str(a, "%Y-%m-%d") else { continue };
            (date_ms(d), Some(d))
        } else {
            let Some(m) = wall_time_ms(a, None) else { continue };
            (m, None)
        };
        let (end_ms, ed) = if all {
            match NaiveDate::parse_from_str(b, "%Y-%m-%d") {
                Ok(d) => (date_ms(d), Some(d)),
                Err(_) => (start_ms + 86_400_000, None),
            }
        } else {
            (wall_time_ms(b, None).unwrap_or(start_ms), None)
        };
        let tail = format!("{}\n{}", &c[4], rest);
        // the ID is on the header line (or a line of its own); a "Meeting ID:" inside the description is not it
        let id = c[4]
            .split("ID:")
            .nth(1)
            .or_else(|| rest.lines().find_map(|l| l.trim().strip_prefix("ID:")))
            .map(|x| x.split(['|', '\n']).next().unwrap_or("").trim().to_string())
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| format!("{start_ms}"));
        let field = |name: &str| -> Option<String> {
            tail.lines().find_map(|l| l.trim().strip_prefix(name).map(|v| v.trim().to_string())).filter(|v| !v.is_empty() && v != "No location" && v != "None")
        };
        let location = field("Location:");
        let attendees: Vec<Person> = field("Attendees:").map(|a| a.split(',').map(|e| e.trim()).filter(|e| e.contains('@')).map(|e| Person { name: None, email: Some(e.to_string()), status: None }).collect()).unwrap_or_default();
        let link = detect_link(&[tail.as_str()]);
        out.push(Event {
            id: format!("mcp:{id}@{start_ms}"),
            uid: id,
            title,
            start_ms,
            end_ms: end_ms.max(start_ms),
            all_day: all,
            start_date: sd.map(|d| d.to_string()),
            end_date: ed.map(|d| (d - chrono::Duration::days(1)).max(sd.unwrap_or(d)).to_string()),
            organizer: None,
            attendees,
            location,
            description: field("Description:").as_deref().and_then(clean_description),
            join_url: link.as_ref().map(|l| l.url.clone()),
            provider: link.map(|l| l.provider.to_string()),
            recurring: false,
        });
    }
    out
}

/// Events out of a tool answer. `Err` when the answer has a shape this reader does not know (so the caller can say so).
pub fn events_from_tool_output(text: &str) -> Result<Vec<Event>, String> {
    let t = text.trim();
    if t.starts_with('{') || t.starts_with('[') {
        if let Ok(v) = serde_json::from_str::<Value>(t) {
            return events_from_json(&v).ok_or_else(|| "the calendar tool answered with JSON this version of Polymind does not recognise".to_string());
        }
    }
    let evs = events_from_text(t);
    if !evs.is_empty() {
        return Ok(evs);
    }
    let low = t.to_ascii_lowercase();
    if low.contains("no events") || low.contains("found 0") || low.contains("retrieved 0") || low.contains("no upcoming") {
        return Ok(vec![]);
    }
    Err("the calendar tool answered in a format this version of Polymind does not recognise".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_json() {
        let j = r#"{"value":[{"id":"AAA","subject":"Sync","start":{"dateTime":"2026-01-05T09:00:00.0000000","timeZone":"W. Europe Standard Time"},"end":{"dateTime":"2026-01-05T09:30:00.0000000","timeZone":"W. Europe Standard Time"},"isOnlineMeeting":true,"onlineMeeting":{"joinUrl":"https://teams.microsoft.com/l/meetup-join/abc/0"},"attendees":[{"emailAddress":{"name":"Can","address":"can@x.com"},"status":{"response":"accepted"}}],"organizer":{"emailAddress":{"name":"Ayse","address":"a@x.com"}}}]}"#;
        let e = events_from_tool_output(j).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].provider.as_deref(), Some("teams"));
        assert_eq!(e[0].attendees[0].status.as_deref(), Some("ACCEPTED"));
        assert_eq!(e[0].end_ms - e[0].start_ms, 1_800_000);
    }

    #[test]
    fn google_workspace_text() {
        let t = "Successfully retrieved 2 events from calendar 'primary' for a@b.com:\n- \"Design review\" (Starts: 2026-01-05T09:00:00+01:00, Ends: 2026-01-05T10:00:00+01:00) ID: ev1 | Link: https://www.google.com/calendar/event?eid=x\n  Location: Room 4\n  Description: agenda https://meet.google.com/abc-defg-hij\n- \"Holiday\" (Starts: 2026-01-06, Ends: 2026-01-07) ID: ev2 | Link: https://x";
        let e = events_from_tool_output(t).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].provider.as_deref(), Some("meet"));
        assert_eq!(e[0].location.as_deref(), Some("Room 4"));
        assert!(e[1].all_day);
        assert!(events_from_tool_output("Something odd").is_err());
        assert!(events_from_tool_output("No events found.").unwrap().is_empty());
    }
}
