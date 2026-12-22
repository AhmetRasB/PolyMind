//! Second-pass cases: feed-defined zones, overrides without a zone, duplicate ids, folded UTF-8, attendees.

use pm_calendar::{decode_ics, events_from_tool_output, parse_events};

fn ms(y: i32, m: u32, d: u32, h: u32, mi: u32) -> i64 {
    chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, mi, 0).unwrap().and_utc().timestamp_millis()
}

fn cal(body: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n")
}

const CUSTOM_CET: &str = "BEGIN:VTIMEZONE\r\nTZID:Customized Time Zone\r\n\
BEGIN:STANDARD\r\nDTSTART:16010101T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=10\r\nEND:STANDARD\r\n\
BEGIN:DAYLIGHT\r\nDTSTART:16010101T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3\r\nEND:DAYLIGHT\r\n\
END:VTIMEZONE\r\n";

#[test]
fn custom_outlook_zone_keeps_summer_time() {
    let feed = cal(&format!(
        "{CUSTOM_CET}BEGIN:VEVENT\r\nUID:c@x\r\nDTSTART;TZID=\"Customized Time Zone\":20260105T090000\r\nDTEND;TZID=\"Customized Time Zone\":20260105T100000\r\n\
RRULE:FREQ=MONTHLY;COUNT=8\r\nSUMMARY:Monthly\r\nEND:VEVENT\r\n"
    ));
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 12, 31, 0, 0)).unwrap();
    assert_eq!(evs.len(), 8);
    assert_eq!(evs[0].start_ms, ms(2026, 1, 5, 8, 0)); // +01:00
    assert_eq!(evs[6].start_ms, ms(2026, 7, 5, 7, 0)); // +02:00 in summer, not 08:00
    assert_eq!(evs[6].end_ms - evs[6].start_ms, 3_600_000);
}

#[test]
fn override_without_zone_replaces_its_instance() {
    // RECURRENCE-ID written without TZID: it is in the series' zone, so the 19 January instance is replaced
    let feed = cal(
        "BEGIN:VEVENT\r\nUID:s@x\r\nDTSTART;TZID=Europe/Istanbul:20260105T090000\r\nDTEND;TZID=Europe/Istanbul:20260105T093000\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nSUMMARY:Sync\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:s@x\r\nRECURRENCE-ID:20260119T090000\r\nDTSTART;TZID=Europe/Istanbul:20260119T150000\r\nDTEND;TZID=Europe/Istanbul:20260119T153000\r\nSUMMARY:Sync (moved)\r\nEND:VEVENT\r\n",
    );
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    let starts: Vec<i64> = evs.iter().map(|e| e.start_ms).collect();
    assert_eq!(starts, vec![ms(2026, 1, 5, 6, 0), ms(2026, 1, 12, 6, 0), ms(2026, 1, 19, 12, 0), ms(2026, 1, 26, 6, 0)]);
    assert_eq!(evs[2].title, "Sync (moved)");
    // the moved occurrence keeps the id of the instance it replaces
    assert_eq!(evs[2].id, format!("s@x@{}", ms(2026, 1, 19, 6, 0)));
}

#[test]
fn local_until_is_in_the_series_zone() {
    // calendar default zone is UTC-10, the series is in Istanbul (+03): UNTIL 09:00 local keeps the 12th
    let feed = cal(
        "X-WR-TIMEZONE:Pacific/Honolulu\r\nBEGIN:VEVENT\r\nUID:u@x\r\nDTSTART;TZID=Europe/Istanbul:20260105T090000\r\nRRULE:FREQ=WEEKLY;UNTIL=20260112T090000\r\nSUMMARY:u\r\nEND:VEVENT\r\n",
    );
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    assert_eq!(evs.len(), 2);
}

#[test]
fn ids_are_unique() {
    let ev = "BEGIN:VEVENT\r\nUID:dup@x\r\nDTSTART:20260105T090000Z\r\nSUMMARY:Twice\r\nEND:VEVENT\r\n";
    let other = "BEGIN:VEVENT\r\nUID:dup@x\r\nDTSTART:20260106T090000Z\r\nSUMMARY:Same uid, other day\r\nEND:VEVENT\r\n";
    let feed = cal(&format!("{ev}{ev}{other}"));
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    assert_eq!(evs.len(), 2, "the exact duplicate is dropped");
    assert_ne!(evs[0].id, evs[1].id);
    assert_eq!(evs[0].id, "dup@x");
}

#[test]
fn attendee_email_param_and_unbalanced_quote() {
    let feed = cal(
        "BEGIN:VEVENT\r\nUID:a@x\r\nDTSTART:20260105T090000Z\r\nSUMMARY:a\r\n\
ATTENDEE;CN=Deniz;EMAIL=deniz@example.com:urn:uuid:1234\r\nATTENDEE;CN=O\"Brien:mailto:ob@example.com\r\nEND:VEVENT\r\n",
    );
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    let a = &evs[0].attendees;
    assert_eq!(a.len(), 2);
    assert_eq!(a[0].email.as_deref(), Some("deniz@example.com"));
    assert_eq!(a[1].email.as_deref(), Some("ob@example.com"));
}

#[test]
fn fold_inside_a_multibyte_letter_is_joined_before_decoding() {
    let mut bytes = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:f@x\r\nDTSTART:20260105T090000Z\r\nSUMMARY:Toplant".to_vec();
    // dotless i (U+0131) is C4 B1: the fold splits it
    bytes.extend_from_slice(&[0xC4, b'\r', b'\n', b' ', 0xB1]);
    bytes.extend_from_slice(b" \xC5\x9F\r\n\tirket\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
    let text = decode_ics(&bytes);
    let evs = parse_events(&text, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    assert_eq!(evs[0].title, "Toplant\u{131} \u{15f}irket");
}

#[test]
fn feed_with_thousands_of_old_daily_series_is_fast() {
    let mut body = String::new();
    for i in 0..3000 {
        body.push_str(&format!("BEGIN:VEVENT\r\nUID:{i}@x\r\nDTSTART;TZID=Europe/Berlin:19900101T090000\r\nDTEND;TZID=Europe/Berlin:19900101T091500\r\nRRULE:FREQ=DAILY\r\nSUMMARY:s{i}\r\nEND:VEVENT\r\n"));
    }
    let feed = cal(&body);
    let t = std::time::Instant::now();
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 1, 2, 0, 0)).unwrap();
    assert_eq!(evs.len(), 3000);
    // 36 years of days per series are skipped, not walked one by one
    assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
}

#[test]
fn tool_output_time_formats_html_and_meeting_ids() {
    let j = r#"{"items":[{"id":"g1","summary":"Plan","start":{"dateTime":"2026-01-05 09:00:00+0100"},"end":{"dateTime":"2026-01-05T10:00+01:00"},"description":"<p>Agenda<br>one &amp; two</p>"}]}"#;
    let e = events_from_tool_output(j).unwrap();
    assert_eq!(e[0].start_ms, ms(2026, 1, 5, 8, 0));
    assert_eq!(e[0].end_ms, ms(2026, 1, 5, 9, 0));
    assert_eq!(e[0].description.as_deref(), Some("Agenda\none & two"));
    let t = "- \"Call\" (Starts: 2026-01-05T09:00:00Z, Ends: 2026-01-05T09:30:00Z) | Link: https://x\n  Description: Zoom https://zoom.us/j/1 Meeting ID: 123 456\n";
    let e = events_from_tool_output(t).unwrap();
    assert_eq!(e[0].uid, ms(2026, 1, 5, 9, 0).to_string(), "a Meeting ID in the description is not the event id");
    assert_eq!(e[0].provider.as_deref(), Some("zoom"));
}
