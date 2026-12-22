//! Time zone resolution for `TZID` values.

use chrono::{Local, NaiveDateTime, TimeZone};
use chrono_tz::Tz;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zone {
    Iana(Tz),
    Fixed(i32),
    Utc,
    /// No zone given: the computer's own zone.
    Floating,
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
];

pub fn resolve(tzid: &str, vtimezone_offset: Option<i32>) -> Zone {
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
    match vtimezone_offset {
        Some(o) => Zone::Fixed(o),
        None => Zone::Floating,
    }
}

/// Local wall-clock time in `zone` -> UTC ms. A time inside a daylight-saving gap moves forward one hour;
/// an ambiguous time takes the first occurrence.
pub fn to_utc_ms(n: NaiveDateTime, zone: Zone) -> i64 {
    fn pick<T: TimeZone>(tz: &T, n: NaiveDateTime) -> i64 {
        match tz.from_local_datetime(&n) {
            chrono::LocalResult::Single(d) => d.timestamp_millis(),
            chrono::LocalResult::Ambiguous(a, _) => a.timestamp_millis(),
            chrono::LocalResult::None => match tz.from_local_datetime(&(n + chrono::Duration::hours(1))) {
                chrono::LocalResult::Single(d) => d.timestamp_millis(),
                chrono::LocalResult::Ambiguous(a, _) => a.timestamp_millis(),
                chrono::LocalResult::None => n.and_utc().timestamp_millis(),
            },
        }
    }
    match zone {
        Zone::Iana(z) => pick(&z, n),
        Zone::Utc => n.and_utc().timestamp_millis(),
        Zone::Fixed(o) => n.and_utc().timestamp_millis() - i64::from(o) * 1000,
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
        assert_eq!(resolve("Custom Zone", Some(3600)), Zone::Fixed(3600));
        assert_eq!(resolve("Custom Zone", None), Zone::Floating);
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
}
