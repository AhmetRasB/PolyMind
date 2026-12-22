use pm_calendar::parse_events;

const DAY: i64 = 86_400_000;

fn ms(y: i32, m: u32, d: u32, h: u32, mi: u32) -> i64 {
    chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, mi, 0).unwrap().and_utc().timestamp_millis()
}

const FEED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//EN\r\n\
BEGIN:VTIMEZONE\r\nTZID:Custom Zone\r\nBEGIN:STANDARD\r\nDTSTART:16010101T000000\r\nTZOFFSETFROM:+0300\r\nTZOFFSETTO:+0300\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
BEGIN:VEVENT\r\nUID:weekly@x\r\nDTSTART;TZID=Europe/Berlin:20260105T090000\r\nDTEND;TZID=Europe/Berlin:20260105T093000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO\r\n\
EXDATE;TZID=Europe/Berlin:20260112T090000\r\nSUMMARY:Standup\r\nORGANIZER;CN=Ayse:mailto:ayse@example.com\r\n\
ATTENDEE;CN=Can;PARTSTAT=ACCEPTED:mailto:can@example.com\r\nATTENDEE:mailto:deniz@example.com\r\n\
DESCRIPTION:Join us\\nhttps://meet.google.com/abc-defg-hij?authuser=0\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:weekly@x\r\nRECURRENCE-ID;TZID=Europe/Berlin:20260119T090000\r\nDTSTART;TZID=Europe/Berlin:20260119T140000\r\nDTEND;TZID=Europe/Berlin:20260119T143000\r\nSUMMARY:Standup (moved)\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:holiday@x\r\nDTSTART;VALUE=DATE:20260120\r\nDTEND;VALUE=DATE:20260122\r\nSUMMARY:Company days\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:teams@x\r\nDTSTART:20260121T120000Z\r\nDTEND:20260121T130000Z\r\nSUMMARY:Review\r\nLOCATION:Microsoft Teams Meeting\r\n\
X-MICROSOFT-SKYPETEAMSMEETINGURL:https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:zoom@x\r\nDTSTART;TZID=Custom Zone:20260122T100000\r\nDURATION:PT45M\r\nSUMMARY:Customer call\r\nLOCATION:https://us02web.zoom.us/j/123456789?pwd=abc\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:gone@x\r\nDTSTART:20260121T150000Z\r\nSTATUS:CANCELLED\r\nSUMMARY:Cancelled\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:long@x\r\nDTSTART:20260105T080000Z\r\nDTEND:20260105T090000Z\r\nSUMMARY:Folded sum\r\n mary line\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";

#[test]
fn expands_series_with_exdate_override_and_time_zone() {
    let evs = parse_events(FEED, ms(2026, 1, 1, 0, 0), ms(2026, 1, 31, 0, 0)).unwrap();
    let st: Vec<_> = evs.iter().filter(|e| e.uid == "weekly@x").collect();
    // 5, (12 excluded), 19 moved, 26
    assert_eq!(st.len(), 3, "{:?}", st.iter().map(|e| (&e.title, e.start_ms)).collect::<Vec<_>>());
    assert_eq!(st[0].start_ms, ms(2026, 1, 5, 8, 0)); // 09:00 Berlin in winter = 08:00 UTC
    assert_eq!(st[0].end_ms - st[0].start_ms, 30 * 60_000);
    assert_eq!(st[1].title, "Standup (moved)");
    assert_eq!(st[1].start_ms, ms(2026, 1, 19, 13, 0));
    assert_eq!(st[2].start_ms, ms(2026, 1, 26, 8, 0));
    assert!(st[0].recurring && st[0].id.starts_with("weekly@x@"));
    assert_eq!(st[0].provider.as_deref(), Some("meet"));
    assert_eq!(st[0].join_url.as_deref(), Some("https://meet.google.com/abc-defg-hij?authuser=0"));
    assert_eq!(st[0].organizer.as_ref().unwrap().email.as_deref(), Some("ayse@example.com"));
    assert_eq!(st[0].attendees.len(), 2);
    assert_eq!(st[0].attendees[0].status.as_deref(), Some("ACCEPTED"));
}

#[test]
fn series_follows_daylight_saving() {
    let feed = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:d@x\nDTSTART;TZID=Europe/Berlin:20260320T090000\nRRULE:FREQ=WEEKLY;COUNT=3\nSUMMARY:x\nEND:VEVENT\nEND:VCALENDAR\n";
    let evs = parse_events(feed, ms(2026, 3, 1, 0, 0), ms(2026, 5, 1, 0, 0)).unwrap();
    assert_eq!(evs.len(), 3);
    assert_eq!(evs[0].start_ms, ms(2026, 3, 20, 8, 0)); // CET
    assert_eq!(evs[2].start_ms, ms(2026, 4, 3, 7, 0)); // CEST after 29 March
}

#[test]
fn all_day_teams_zoom_cancelled_and_folded_lines() {
    let evs = parse_events(FEED, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    let hol = evs.iter().find(|e| e.uid == "holiday@x").unwrap();
    assert!(hol.all_day);
    assert_eq!(hol.start_date.as_deref(), Some("2026-01-20"));
    assert_eq!(hol.end_date.as_deref(), Some("2026-01-21"));
    let teams = evs.iter().find(|e| e.uid == "teams@x").unwrap();
    assert_eq!(teams.provider.as_deref(), Some("teams"));
    assert!(teams.join_url.as_deref().unwrap().starts_with("https://teams.microsoft.com/l/meetup-join/"));
    let zoom = evs.iter().find(|e| e.uid == "zoom@x").unwrap();
    assert_eq!(zoom.provider.as_deref(), Some("zoom"));
    assert_eq!(zoom.start_ms, ms(2026, 1, 22, 7, 0)); // +03:00 from the feed's VTIMEZONE
    assert_eq!(zoom.end_ms - zoom.start_ms, 45 * 60_000);
    assert!(evs.iter().all(|e| e.uid != "gone@x"), "cancelled events are dropped");
    assert!(evs.iter().any(|e| e.title == "Folded summary line"));
}

#[test]
fn window_limits_results_and_garbage_is_refused() {
    let evs = parse_events(FEED, ms(2026, 1, 21, 0, 0), ms(2026, 1, 21, 0, 0) + DAY).unwrap();
    assert!(evs.iter().any(|e| e.uid == "teams@x"));
    assert!(evs.iter().all(|e| e.start_ms < ms(2026, 1, 22, 0, 0)));
    assert!(parse_events("<html>Sign in</html>", 0, DAY).is_err());
}

fn cal(body: &str) -> String {
    format!("BEGIN:VCALENDAR\nVERSION:2.0\n{body}END:VCALENDAR\n")
}

#[test]
fn long_running_daily_series_still_reaches_the_window() {
    // started in 2019: more occurrences before the window than the per-series cap
    let feed = cal("BEGIN:VEVENT\nUID:daily@x\nDTSTART:20190101T090000Z\nDTEND:20190101T091500Z\nRRULE:FREQ=DAILY\nSUMMARY:Standup\nEND:VEVENT\n");
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 1, 8, 0, 0)).unwrap();
    assert_eq!(evs.len(), 7);
    assert_eq!(evs[0].start_ms, ms(2026, 1, 1, 9, 0));
    // COUNT still counts from DTSTART
    let feed = cal("BEGIN:VEVENT\nUID:c@x\nDTSTART:20251229T090000Z\nRRULE:FREQ=DAILY;COUNT=5\nSUMMARY:c\nEND:VEVENT\n");
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    assert_eq!(evs.iter().map(|e| e.start_ms).collect::<Vec<_>>(), vec![ms(2026, 1, 1, 9, 0), ms(2026, 1, 2, 9, 0)]);
}

#[test]
fn exdate_without_zone_or_as_date_and_rdate_in_another_zone() {
    let feed = cal(
        "BEGIN:VEVENT\nUID:w@x\nDTSTART;TZID=Europe/Berlin:20260105T090000\nDTEND;TZID=Europe/Berlin:20260105T100000\nRRULE:FREQ=WEEKLY;COUNT=4\n\
EXDATE:20260112T090000\nEXDATE;VALUE=DATE:20260119\nRDATE:20260107T120000Z\nRDATE;VALUE=PERIOD:20260108T120000Z/PT1H\nSUMMARY:w\nEND:VEVENT\n",
    );
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    let starts: Vec<i64> = evs.iter().map(|e| e.start_ms).collect();
    // 5th and 26th from the rule (12th and 19th excluded), plus the two RDATEs at 12:00 UTC
    assert_eq!(starts, vec![ms(2026, 1, 5, 8, 0), ms(2026, 1, 7, 12, 0), ms(2026, 1, 8, 12, 0), ms(2026, 1, 26, 8, 0)]);
}

#[test]
fn all_day_series_exdate() {
    let feed = cal("BEGIN:VEVENT\nUID:a@x\nDTSTART;VALUE=DATE:20260105\nRRULE:FREQ=DAILY;COUNT=3\nEXDATE;VALUE=DATE:20260106\nSUMMARY:a\nEND:VEVENT\n");
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    assert_eq!(evs.iter().map(|e| e.start_date.clone().unwrap()).collect::<Vec<_>>(), vec!["2026-01-05", "2026-01-07"]);
}

#[test]
fn hostile_values_do_not_panic() {
    let feed = cal(
        "BEGIN:VTIMEZONE\nTZID:Odd\nBEGIN:STANDARD\nTZOFFSETTO:+\u{e7}\u{e7}00\nEND:STANDARD\nEND:VTIMEZONE\n\
BEGIN:VEVENT\nUID:1@x\nDTSTART;VALUE=DATE:2026\u{e7}\u{e7}\u{e7}\u{e7}\nSUMMARY:a\nEND:VEVENT\n\
BEGIN:VEVENT\nUID:2@x\nDTSTART:20260105T090000Z\nDURATION:P99999999999999999W\nSUMMARY:b\nEND:VEVENT\n\
BEGIN:VEVENT\nUID:3@x\nDTSTART:20260105T090000Z\nDURATION:PT9223372036854775S\nSUMMARY:c\nEND:VEVENT\n\
BEGIN:VEVENT\nUID:4@x\nDTSTART;VALUE=DATE:20260105\nDURATION:P99999999999D\nSUMMARY:d\nEND:VEVENT\n\
BEGIN:VEVENT\nUID:5@x\nDTSTART;TZID=Odd:20260105T090000\nRRULE:FREQ=WEEKLY;INTERVAL=4294967295\nSUMMARY:e\nEND:VEVENT\n",
    );
    let evs = parse_events(&feed, ms(2026, 1, 1, 0, 0), ms(2026, 2, 1, 0, 0)).unwrap();
    assert!(evs.iter().any(|e| e.uid == "4@x" && e.all_day));
    assert!(evs.iter().any(|e| e.uid == "5@x"));
}
