//! Time zone resolution for `TZID` values.

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Weekday};
use chrono_tz::Tz;

use crate::rrule::{parse_rule, Freq};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zone {
    Iana(Tz),
    Fixed(i32),
    /// A feed's own `VTIMEZONE` with yearly daylight-saving rules (custom Outlook zones and other names that
    /// are not IANA or Windows names).
    Rules(Rules),
    Utc,
    /// No zone given: the computer's own zone.
    Floating,
}

/// Which day of the month a yearly zone change falls on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DaySel {
    /// `BYDAY=-1SU`: n-th (from the end when negative) weekday of the month.
    Nth(i32, Weekday),
    /// `BYMONTHDAY=8,9,..,14;BYDAY=SU`: first such weekday on or after the day.
    OnOrAfter(u32, Weekday),
    /// A fixed day of the month.
    Day(u32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    pub month: u32,
    pub day: DaySel,
    /// Wall-clock seconds after midnight, in the offset in force before the change.
    pub secs: u32,
}

impl Transition {
    fn date(&self, y: i32) -> Option<NaiveDate> {
        let first = NaiveDate::from_ymd_opt(y, self.month, 1)?;
        let dim = first.checked_add_months(chrono::Months::new(1))?.pred_opt()?.day();
        let fwd = |from: u32, wd: Weekday| -> Option<NaiveDate> {
            let d = NaiveDate::from_ymd_opt(y, self.month, from)?;
            let ahead = (wd.num_days_from_monday() + 7 - d.weekday().num_days_from_monday()) % 7;
            NaiveDate::from_ymd_opt(y, self.month, from + ahead)
        };
        match self.day {
            DaySel::Nth(n, wd) if n > 0 => {
                // a 5th weekday that the month lacks means its last one
                let mut day = fwd(1, wd)?.day() + 7 * (n.unsigned_abs() - 1).min(4);
                while day > dim {
                    day -= 7;
                }
                NaiveDate::from_ymd_opt(y, self.month, day)
            }
            DaySel::Nth(n, wd) => {
                let last = NaiveDate::from_ymd_opt(y, self.month, dim)?;
                let back = (last.weekday().num_days_from_monday() + 7 - wd.num_days_from_monday()) % 7;
                let mut day = i64::from(dim - back) - 7 * i64::from(n.unsigned_abs().saturating_sub(1).min(4));
                while day < 1 {
                    day += 7;
                }
                NaiveDate::from_ymd_opt(y, self.month, u32::try_from(day).ok()?)
            }
            DaySel::OnOrAfter(d, wd) => fwd(d.clamp(1, dim), wd),
            DaySel::Day(d) => NaiveDate::from_ymd_opt(y, self.month, d.clamp(1, dim)),
        }
    }

    fn wall(&self, y: i32) -> Option<NaiveDateTime> {
        self.date(y)?.and_time(NaiveTime::MIN).checked_add_signed(chrono::Duration::seconds(i64::from(self.secs)))
    }
}

/// Standard and daylight offsets (seconds east of UTC) and the yearly changes between them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rules {
    pub std: i32,
    pub dst: i32,
    pub to_dst: Transition,
    pub to_std: Transition,
}

impl Rules {
    fn in_window(&self, x: NaiveDateTime, begin: NaiveDateTime, end: NaiveDateTime) -> bool {
        if begin < end {
            begin <= x && x < end
        } else {
            // southern hemisphere: daylight time spans the new year
            x >= begin || x < end
        }
    }

    /// Offset of a wall-clock time: inside the spring gap it counts as standard time (so it moves forward),
    /// in the autumn overlap it takes daylight time (the first occurrence), like [`to_utc_ms`] for IANA zones.
    fn offset_local(&self, n: NaiveDateTime) -> i32 {
        let y = n.year();
        let gap = chrono::Duration::seconds(i64::from((self.dst - self.std).max(0)));
        match (self.to_dst.wall(y).and_then(|b| b.checked_add_signed(gap)), self.to_std.wall(y)) {
            (Some(b), Some(e)) if self.in_window(n, b, e) => self.dst,
            _ => self.std,
        }
    }

    fn offset_utc(&self, u: NaiveDateTime) -> i32 {
        let y = u.checked_add_signed(chrono::Duration::seconds(i64::from(self.std))).map(|l| l.year()).unwrap_or(u.year());
        let to_utc = |w: NaiveDateTime, off: i32| w.checked_sub_signed(chrono::Duration::seconds(i64::from(off)));
        match (self.to_dst.wall(y).and_then(|b| to_utc(b, self.std)), self.to_std.wall(y).and_then(|e| to_utc(e, self.dst))) {
            (Some(b), Some(e)) if self.in_window(u, b, e) => self.dst,
            _ => self.std,
        }
    }
}

/// One `STANDARD` or `DAYLIGHT` block of a `VTIMEZONE`.
#[derive(Debug, Clone, Default)]
pub struct TzPart {
    pub daylight: bool,
    /// Local `DTSTART` (in the offset before the change).
    pub start: Option<NaiveDateTime>,
    pub offset_to: Option<i32>,
    pub rrule: Option<String>,
}

fn transition(p: &TzPart) -> Option<Transition> {
    let start = p.start?;
    let r = parse_rule(p.rrule.as_deref()?)?;
    // an ended rule (UNTIL) no longer applies
    if r.freq != Freq::Yearly || r.until.is_some() || r.count.is_some() {
        return None;
    }
    let month = r.by_month.first().copied().unwrap_or(start.month());
    let day = match (r.by_day.first(), r.by_monthday.iter().copied().filter(|d| *d > 0).min()) {
        (Some((0, wd)), Some(md)) => DaySel::OnOrAfter(md as u32, *wd),
        (Some((0, _)), None) => return None,
        (Some((n, wd)), _) => DaySel::Nth(*n, *wd),
        (None, Some(md)) => DaySel::Day(md as u32),
        (None, None) => DaySel::Day(start.day()),
    };
    Some(Transition { month, day, secs: start.num_seconds_from_midnight() })
}

/// The zone a feed's `VTIMEZONE` describes: its current yearly rules when it has both a standard and a daylight
/// part that repeat every year, otherwise the fixed offset of its latest part.
pub fn vtimezone_zone(parts: &[TzPart]) -> Option<Zone> {
    let latest = |dl: bool| parts.iter().filter(|p| p.daylight == dl && p.offset_to.is_some()).max_by_key(|p| p.start);
    let (std, dst) = (latest(false), latest(true));
    if let (Some(s), Some(d)) = (std, dst) {
        // daylight saving abolished: a later standard part without a rule
        let ended = s.rrule.is_none() && s.start > d.start;
        if let (false, Some(to_dst), Some(to_std)) = (ended, transition(d), transition(s)) {
            return Some(Zone::Rules(Rules { std: s.offset_to?, dst: d.offset_to?, to_dst, to_std }));
        }
    }
    let last = match (std, dst) {
        (Some(s), Some(d)) if d.start > s.start && d.rrule.is_none() => d,
        (Some(s), _) => s,
        (None, d) => d?,
    };
    last.offset_to.map(Zone::Fixed)
}

/// Windows zone names (Outlook / Exchange) -> IANA.
const WINDOWS: &[(&str, &str)] = &[
    ("Dateline Standard Time", "Etc/GMT+12"),
    ("UTC-11", "Etc/GMT+11"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"),
    ("Alaskan Standard Time", "America/Anchorage"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("Pacific Standard Time (Mexico)", "America/Tijuana"),
    ("Mountain Standard Time", "America/Denver"),
    ("US Mountain Standard Time", "America/Phoenix"),
    ("Central Standard Time", "America/Chicago"),
    ("Central America Standard Time", "America/Guatemala"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"),
    ("Canada Central Standard Time", "America/Regina"),
    ("Eastern Standard Time", "America/New_York"),
    ("US Eastern Standard Time", "America/Indianapolis"),
    ("SA Pacific Standard Time", "America/Bogota"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("Venezuela Standard Time", "America/Caracas"),
    ("SA Western Standard Time", "America/La_Paz"),
    ("Newfoundland Standard Time", "America/St_Johns"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
    ("Argentina Standard Time", "America/Argentina/Buenos_Aires"),
    ("SA Eastern Standard Time", "America/Cayenne"),
    ("Greenland Standard Time", "America/Godthab"),
    ("Azores Standard Time", "Atlantic/Azores"),
    ("Cape Verde Standard Time", "Atlantic/Cape_Verde"),
    ("UTC", "UTC"),
    ("GMT Standard Time", "Europe/London"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("Romance Standard Time", "Europe/Paris"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("W. Central Africa Standard Time", "Africa/Lagos"),
    ("Namibia Standard Time", "Africa/Windhoek"),
    ("E. Europe Standard Time", "Europe/Chisinau"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("FLE Standard Time", "Europe/Kiev"),
    ("Middle East Standard Time", "Asia/Beirut"),
    ("Egypt Standard Time", "Africa/Cairo"),
    ("South Africa Standard Time", "Africa/Johannesburg"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("Jordan Standard Time", "Asia/Amman"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("Arab Standard Time", "Asia/Riyadh"),
    ("Arabic Standard Time", "Asia/Baghdad"),
    ("Kaliningrad Standard Time", "Europe/Kaliningrad"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("E. Africa Standard Time", "Africa/Nairobi"),
    ("Iran Standard Time", "Asia/Tehran"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("Azerbaijan Standard Time", "Asia/Baku"),
    ("Georgian Standard Time", "Asia/Tbilisi"),
    ("Afghanistan Standard Time", "Asia/Kabul"),
    ("West Asia Standard Time", "Asia/Tashkent"),
    ("Pakistan Standard Time", "Asia/Karachi"),
    ("India Standard Time", "Asia/Calcutta"),
    ("Sri Lanka Standard Time", "Asia/Colombo"),
    ("Nepal Standard Time", "Asia/Katmandu"),
    ("Central Asia Standard Time", "Asia/Almaty"),
    ("Bangladesh Standard Time", "Asia/Dhaka"),
    ("Myanmar Standard Time", "Asia/Rangoon"),
    ("SE Asia Standard Time", "Asia/Bangkok"),
    ("China Standard Time", "Asia/Shanghai"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("Taipei Standard Time", "Asia/Taipei"),
    ("W. Australia Standard Time", "Australia/Perth"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("Cen. Australia Standard Time", "Australia/Adelaide"),
    ("AUS Central Standard Time", "Australia/Darwin"),
    ("E. Australia Standard Time", "Australia/Brisbane"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("Tasmania Standard Time", "Australia/Hobart"),
    ("West Pacific Standard Time", "Pacific/Port_Moresby"),
    ("New Zealand Standard Time", "Pacific/Auckland"),
    ("Fiji Standard Time", "Pacific/Fiji"),
    ("Tonga Standard Time", "Pacific/Tongatapu"),
    ("Samoa Standard Time", "Pacific/Apia"),
    ("UTC-02", "Etc/GMT+2"),
    ("UTC-08", "Etc/GMT+8"),
    ("UTC-09", "Etc/GMT+9"),
    ("UTC+12", "Etc/GMT-12"),
    ("UTC+13", "Etc/GMT-13"),
    ("Aleutian Standard Time", "America/Adak"),
    ("Marquesas Standard Time", "Pacific/Marquesas"),
    ("Mountain Standard Time (Mexico)", "America/Mazatlan"),
    ("Easter Island Standard Time", "Pacific/Easter"),
    ("Eastern Standard Time (Mexico)", "America/Cancun"),
    ("Haiti Standard Time", "America/Port-au-Prince"),
    ("Cuba Standard Time", "America/Havana"),
    ("Turks And Caicos Standard Time", "America/Grand_Turk"),
    ("Paraguay Standard Time", "America/Asuncion"),
    ("Central Brazilian Standard Time", "America/Cuiaba"),
    ("Pacific SA Standard Time", "America/Santiago"),
    ("Tocantins Standard Time", "America/Araguaina"),
    ("Montevideo Standard Time", "America/Montevideo"),
    ("Magallanes Standard Time", "America/Punta_Arenas"),
    ("Saint Pierre Standard Time", "America/Miquelon"),
    ("Bahia Standard Time", "America/Bahia"),
    ("Mid-Atlantic Standard Time", "Etc/GMT+2"),
    ("Morocco Standard Time", "Africa/Casablanca"),
    ("Sao Tome Standard Time", "Africa/Sao_Tome"),
    ("Libya Standard Time", "Africa/Tripoli"),
    ("Syria Standard Time", "Asia/Damascus"),
    ("West Bank Standard Time", "Asia/Hebron"),
    ("South Sudan Standard Time", "Africa/Juba"),
    ("Sudan Standard Time", "Africa/Khartoum"),
    ("Belarus Standard Time", "Europe/Minsk"),
    ("Volgograd Standard Time", "Europe/Volgograd"),
    ("Astrakhan Standard Time", "Europe/Astrakhan"),
    ("Russia Time Zone 3", "Europe/Samara"),
    ("Saratov Standard Time", "Europe/Saratov"),
    ("Mauritius Standard Time", "Indian/Mauritius"),
    ("Caucasus Standard Time", "Asia/Yerevan"),
    ("Ekaterinburg Standard Time", "Asia/Yekaterinburg"),
    ("Qyzylorda Standard Time", "Asia/Qyzylorda"),
    ("Omsk Standard Time", "Asia/Omsk"),
    ("Altai Standard Time", "Asia/Barnaul"),
    ("N. Central Asia Standard Time", "Asia/Novosibirsk"),
    ("Tomsk Standard Time", "Asia/Tomsk"),
    ("North Asia Standard Time", "Asia/Krasnoyarsk"),
    ("W. Mongolia Standard Time", "Asia/Hovd"),
    ("North Asia East Standard Time", "Asia/Irkutsk"),
    ("Ulaanbaatar Standard Time", "Asia/Ulaanbaatar"),
    ("Aus Central W. Standard Time", "Australia/Eucla"),
    ("Transbaikal Standard Time", "Asia/Chita"),
    ("North Korea Standard Time", "Asia/Pyongyang"),
    ("Yakutsk Standard Time", "Asia/Yakutsk"),
    ("Vladivostok Standard Time", "Asia/Vladivostok"),
    ("Lord Howe Standard Time", "Australia/Lord_Howe"),
    ("Bougainville Standard Time", "Pacific/Bougainville"),
    ("Russia Time Zone 10", "Asia/Srednekolymsk"),
    ("Magadan Standard Time", "Asia/Magadan"),
    ("Norfolk Standard Time", "Pacific/Norfolk"),
    ("Sakhalin Standard Time", "Asia/Sakhalin"),
    ("Central Pacific Standard Time", "Pacific/Guadalcanal"),
    ("Russia Time Zone 11", "Asia/Kamchatka"),
    ("Chatham Islands Standard Time", "Pacific/Chatham"),
    ("Line Islands Standard Time", "Pacific/Kiritimati"),
];

/// Whether `name` is a time zone this crate knows: an IANA name ("Europe/Istanbul"), a Windows name ("Turkey Standard
/// Time") or UTC. Times in any other zone are read in the computer's own.
pub fn is_known_zone(name: &str) -> bool {
    resolve(name, None) != Zone::Floating
}

/// `fallback` is the zone of the feed's own `VTIMEZONE` for this name, used when the name is not a known one.
pub fn resolve(tzid: &str, fallback: Option<Zone>) -> Zone {
    let t = tzid.trim().trim_matches('"');
    if t.eq_ignore_ascii_case("utc") || t.eq_ignore_ascii_case("z") || t.eq_ignore_ascii_case("gmt") {
        return Zone::Utc;
    }
    if let Ok(z) = t.parse::<Tz>() {
        return Zone::Iana(z);
    }
    // "/mozilla.org/20050126_1/Europe/Berlin" and similar prefixes
    let parts: Vec<&str> = t.split('/').collect();
    for n in [2usize, 3] {
        if parts.len() > n {
            if let Ok(z) = parts[parts.len() - n..].join("/").parse::<Tz>() {
                return Zone::Iana(z);
            }
        }
    }
    if let Some((_, iana)) = WINDOWS.iter().find(|(w, _)| w.eq_ignore_ascii_case(t)) {
        if let Ok(z) = iana.parse::<Tz>() {
            return Zone::Iana(z);
        }
    }
    fallback.unwrap_or(Zone::Floating)
}

/// Local wall-clock time in `zone` -> UTC ms. A time inside a daylight-saving gap moves forward one hour;
/// an ambiguous time takes the first occurrence.
pub fn to_utc_ms(n: NaiveDateTime, zone: Zone) -> i64 {
    fn pick<T: TimeZone>(tz: &T, n: NaiveDateTime) -> i64 {
        match tz.from_local_datetime(&n) {
            chrono::LocalResult::Single(d) => d.timestamp_millis(),
            chrono::LocalResult::Ambiguous(a, _) => a.timestamp_millis(),
            chrono::LocalResult::None => match n.checked_add_signed(chrono::Duration::hours(1)).map(|n1| tz.from_local_datetime(&n1)) {
                Some(chrono::LocalResult::Single(d)) => d.timestamp_millis(),
                Some(chrono::LocalResult::Ambiguous(a, _)) => a.timestamp_millis(),
                _ => n.and_utc().timestamp_millis(),
            },
        }
    }
    match zone {
        Zone::Iana(z) => pick(&z, n),
        Zone::Utc => n.and_utc().timestamp_millis(),
        Zone::Fixed(o) => n.and_utc().timestamp_millis() - i64::from(o) * 1000,
        Zone::Rules(r) => n.and_utc().timestamp_millis() - i64::from(r.offset_local(n)) * 1000,
        Zone::Floating => pick(&Local, n),
    }
}

/// UTC ms -> local wall-clock time in `zone` (the inverse of [`to_utc_ms`] outside daylight-saving gaps).
pub fn from_utc_ms(ms: i64, zone: Zone) -> Option<NaiveDateTime> {
    let utc = chrono::DateTime::from_timestamp_millis(ms)?;
    Some(match zone {
        Zone::Iana(z) => utc.with_timezone(&z).naive_local(),
        Zone::Utc => utc.naive_utc(),
        Zone::Fixed(o) => utc.naive_utc().checked_add_signed(chrono::Duration::seconds(i64::from(o)))?,
        Zone::Rules(r) => utc.naive_utc().checked_add_signed(chrono::Duration::seconds(i64::from(r.offset_utc(utc.naive_utc()))))?,
        Zone::Floating => utc.with_timezone(&Local).naive_local(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn names_resolve() {
        assert_eq!(resolve("Europe/Istanbul", None), Zone::Iana(chrono_tz::Europe::Istanbul));
        assert_eq!(resolve("W. Europe Standard Time", None), Zone::Iana(chrono_tz::Europe::Berlin));
        assert_eq!(resolve("/mozilla.org/20050126_1/Europe/Berlin", None), Zone::Iana(chrono_tz::Europe::Berlin));
        assert_eq!(resolve("Custom Zone", Some(Zone::Fixed(3600))), Zone::Fixed(3600));
        assert_eq!(resolve("Custom Zone", None), Zone::Floating);
        for known in ["Europe/Istanbul", "Turkey Standard Time", "UTC", "Etc/GMT+12"] {
            assert!(is_known_zone(known), "{known}");
        }
        for unknown in ["Mars/Olympus", "Europe/Istanbull", ""] {
            assert!(!is_known_zone(unknown), "{unknown}");
        }
    }

    #[test]
    fn local_time_to_utc_follows_dst() {
        let z = Zone::Iana(chrono_tz::Europe::Berlin);
        let winter = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap().and_hms_opt(9, 0, 0).unwrap();
        let summer = NaiveDate::from_ymd_opt(2026, 7, 15).unwrap().and_hms_opt(9, 0, 0).unwrap();
        assert_eq!(to_utc_ms(winter, z), winter.and_utc().timestamp_millis() - 3_600_000);
        assert_eq!(to_utc_ms(summer, z), summer.and_utc().timestamp_millis() - 7_200_000);
        assert_eq!(from_utc_ms(to_utc_ms(summer, z), z), Some(summer));
        assert_eq!(from_utc_ms(to_utc_ms(winter, Zone::Fixed(10_800)), Zone::Fixed(10_800)), Some(winter));
    }

    #[test]
    fn every_windows_name_maps_to_a_known_zone() {
        for (w, iana) in WINDOWS {
            assert!(iana.parse::<Tz>().is_ok(), "{w} -> {iana}");
            assert!(matches!(resolve(w, None), Zone::Iana(_) | Zone::Utc), "{w}");
        }
    }

    fn part(daylight: bool, start: &str, to: i32, rrule: Option<&str>) -> TzPart {
        TzPart { daylight, start: NaiveDateTime::parse_from_str(start, "%Y%m%dT%H%M%S").ok(), offset_to: Some(to), rrule: rrule.map(str::to_string) }
    }

    /// The rule zone must agree with the real IANA zone for every hour of a year, wall clock and UTC alike.
    fn agrees_with(z: Zone, tz: Tz, year: i32) {
        let iana = Zone::Iana(tz);
        let mut t = NaiveDate::from_ymd_opt(year, 1, 1).unwrap().and_hms_opt(0, 30, 0).unwrap();
        let end = NaiveDate::from_ymd_opt(year + 1, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
        while t < end {
            assert_eq!(to_utc_ms(t, z), to_utc_ms(t, iana), "wall {t} in {tz}");
            let ms = t.and_utc().timestamp_millis();
            assert_eq!(from_utc_ms(ms, z), from_utc_ms(ms, iana), "utc {t} in {tz}");
            t += chrono::Duration::minutes(30);
        }
    }

    #[test]
    fn vtimezone_rules_follow_daylight_saving() {
        // what Outlook writes for a customised Central European zone
        let cet = vtimezone_zone(&[
            part(false, "16010101T030000", 3600, Some("FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10")),
            part(true, "16010101T020000", 7200, Some("FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3")),
        ])
        .unwrap();
        assert!(matches!(cet, Zone::Rules(_)));
        agrees_with(cet, chrono_tz::Europe::Berlin, 2026);
        agrees_with(cet, chrono_tz::Europe::Berlin, 2027);
        // United States: second Sunday of March, first Sunday of November
        let us = vtimezone_zone(&[
            part(true, "20070311T020000", -4 * 3600, Some("FREQ=YEARLY;BYMONTH=3;BYDAY=2SU")),
            part(false, "20071104T020000", -5 * 3600, Some("FREQ=YEARLY;BYMONTH=11;BYDAY=1SU")),
            // an older rule set that ended: ignored, the later one wins
            part(true, "19870405T020000", -4 * 3600, Some("FREQ=YEARLY;BYMONTH=4;BYDAY=1SU;UNTIL=20060402T070000Z")),
        ])
        .unwrap();
        agrees_with(us, chrono_tz::America::New_York, 2026);
        // southern hemisphere: daylight time over the new year
        let syd = vtimezone_zone(&[
            part(false, "20080406T030000", 10 * 3600, Some("FREQ=YEARLY;BYMONTH=4;BYDAY=1SU")),
            part(true, "20081005T020000", 11 * 3600, Some("FREQ=YEARLY;BYMONTH=10;BYDAY=1SU")),
        ])
        .unwrap();
        agrees_with(syd, chrono_tz::Australia::Sydney, 2026);
        // old style: BYMONTHDAY=8..14 with BYDAY=SU is the second Sunday
        let old_us = vtimezone_zone(&[
            part(true, "20070311T020000", -4 * 3600, Some("FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=8,9,10,11,12,13,14;BYDAY=SU")),
            part(false, "20071104T020000", -5 * 3600, Some("FREQ=YEARLY;BYMONTH=11;BYMONTHDAY=1,2,3,4,5,6,7;BYDAY=SU")),
        ])
        .unwrap();
        agrees_with(old_us, chrono_tz::America::New_York, 2026);
    }

    #[test]
    fn vtimezone_without_rules_is_a_fixed_offset() {
        // daylight saving abolished (Istanbul 2016): the later standard part without a rule wins
        let ist = vtimezone_zone(&[
            part(false, "20151025T040000", 7200, Some("FREQ=YEARLY;BYMONTH=10;BYDAY=-1SU")),
            part(true, "20150329T030000", 10_800, Some("FREQ=YEARLY;BYMONTH=3;BYDAY=-1SU")),
            part(false, "20160907T000000", 10_800, None),
        ]);
        assert_eq!(ist, Some(Zone::Fixed(10_800)));
        assert_eq!(vtimezone_zone(&[part(false, "16010101T000000", 19_800, None)]), Some(Zone::Fixed(19_800)));
        assert_eq!(vtimezone_zone(&[]), None);
        // a rule this reader cannot use (no weekday ordinal) falls back to the standard offset, never panics
        let odd = vtimezone_zone(&[part(false, "16010101T030000", 3600, Some("FREQ=YEARLY;BYDAY=SU")), part(true, "16010101T020000", 7200, Some("FREQ=YEARLY;BYDAY=SU;BYMONTH=3"))]);
        assert_eq!(odd, Some(Zone::Fixed(3600)));
        let wild = Zone::Rules(Rules {
            std: 0,
            dst: 3600,
            to_dst: Transition { month: 2, day: DaySel::Nth(-9, Weekday::Sun), secs: 0 },
            to_std: Transition { month: 2, day: DaySel::OnOrAfter(31, Weekday::Sun), secs: 0 },
        });
        let n = NaiveDate::from_ymd_opt(2026, 2, 20).unwrap().and_hms_opt(1, 0, 0).unwrap();
        let _ = (to_utc_ms(n, wild), from_utc_ms(0, wild), to_utc_ms(NaiveDateTime::MAX, Zone::Iana(chrono_tz::America::New_York)));
    }
}
