//! Own test binary: it sets the process time zone, which floating (all-day) times depend on.

use pm_calendar::parse_events;

#[test]
fn all_day_span_over_daylight_saving_keeps_its_days() {
    std::env::set_var("TZ", "Europe/Berlin");
    // 28-29 March 2026: Berlin moves to summer time in between, so the span is 47 hours
    let feed = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:t@x\nDTSTART;VALUE=DATE:20260328\nDTEND;VALUE=DATE:20260330\nSUMMARY:Trip\nEND:VEVENT\nEND:VCALENDAR\n";
    let evs = parse_events(feed, 1_772_323_200_000, 1_777_593_600_000).unwrap();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].start_date.as_deref(), Some("2026-03-28"));
    assert_eq!(evs[0].end_date.as_deref(), Some("2026-03-29"));
}
