//! Reads iCalendar data (`.ics`, calendar subscription feeds) into a flat list of event occurrences.
//!
//! * recurrence rules (`RRULE`, `EXDATE`, `RDATE`, changed single occurrences via `RECURRENCE-ID`) are expanded
//!   inside a time window, in the time zone of the event (so a 09:00 meeting stays at 09:00 across daylight saving);
//! * `TZID` is resolved from IANA names, Windows names (Outlook), or the feed's own `VTIMEZONE` (its yearly
//!   daylight-saving rules, or its fixed offset);
//! * all-day events are reported by date;
//! * the meeting link (Google Meet, Microsoft Teams, Zoom) is looked for in the vendor properties, `URL`,
//!   `LOCATION` and `DESCRIPTION`.
//!
//! No I/O here: the caller fetches the text.

mod links;
mod mcp;
mod parse;
mod rrule;
mod tz;

pub use links::{detect_link, JoinLink};
pub use mcp::{events_from_tool_output, wall_time_ms};
pub use parse::{decode_ics, parse_events};
pub use tz::is_known_zone;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Person {
    pub name: Option<String>,
    pub email: Option<String>,
    /// ACCEPTED / DECLINED / TENTATIVE / NEEDS-ACTION when the feed says.
    pub status: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Event {
    /// Stable per occurrence: `<uid>` for a single event, `<uid>@<start ms>` for a recurring one.
    pub id: String,
    pub uid: String,
    pub title: String,
    /// ms since the epoch (UTC). All-day events: local midnight of the first day.
    pub start_ms: i64,
    pub end_ms: i64,
    pub all_day: bool,
    /// `YYYY-MM-DD`, set for all-day events (end is the last day, inclusive).
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub organizer: Option<Person>,
    pub attendees: Vec<Person>,
    pub location: Option<String>,
    pub description: Option<String>,
    pub join_url: Option<String>,
    /// "meet" | "teams" | "zoom" | None
    pub provider: Option<String>,
    pub recurring: bool,
}
