//! Meeting detection: which call app is running and is someone using the microphone, plus (macOS, opt-in) the titles
//! of browser tabs for Google Meet. Processes need no permission; browser tabs use AppleScript and make macOS ask
//! once for "Automation" access to each browser, which is why that part is off until the user enables it.

use std::collections::HashSet;
#[cfg(target_os = "macos")]
use std::time::Duration;

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Detected {
    /// Stable key: "zoom", "teams", "webex", "slack", "meet:<browser>", ...
    pub id: String,
    /// Shown to the user: "Zoom", "Microsoft Teams", "Google Meet (Google Chrome)".
    pub app: String,
    /// "process" | "browser"
    pub kind: String,
    pub detected_at: i64,
    /// Why Polymind thinks a meeting is running.
    pub reason: String,
}

struct App {
    id: &'static str,
    name: &'static str,
    /// Lower-case process names (without ".exe") that mean the app is running.
    procs: &'static [&'static str],
    /// A process that only exists during a meeting.
    in_call: &'static [&'static str],
}

const APPS: &[App] = &[
    App { id: "zoom", name: "Zoom", procs: &["zoom.us", "zoom", "cpthost"], in_call: &["cpthost"] },
    App { id: "teams", name: "Microsoft Teams", procs: &["microsoft teams", "microsoft teams (work or school)", "msteams", "ms-teams", "teams", "teams2"], in_call: &[] },
    App { id: "webex", name: "Webex", procs: &["webex", "cisco webex meetings", "webexmta", "ciscocollabhost", "webexhost"], in_call: &[] },
    App { id: "slack", name: "Slack huddle", procs: &["slack"], in_call: &[] },
];

fn clean(name: &str) -> String {
    let n = name.trim().to_lowercase();
    n.strip_suffix(".exe").map(str::to_string).unwrap_or(n)
}

/// Pure matching, so it can be tested with a fake process list. `mic_busy`: another app has the microphone open.
pub(super) fn match_processes(names: &[String], mic_busy: Option<bool>, now: i64) -> Vec<Detected> {
    let set: HashSet<String> = names.iter().map(|n| clean(n)).collect();
    let mut out: Vec<Detected> = vec![];
    for app in APPS {
        let running = app.procs.iter().any(|p| set.contains(*p));
        if !running {
            continue;
        }
        let in_call = app.in_call.iter().any(|p| set.contains(*p));
        let reason = if in_call {
            format!("{} has a meeting open", app.name.trim_end_matches(" huddle"))
        } else if mic_busy == Some(true) {
            format!("{} is running and the microphone is in use", app.name.trim_end_matches(" huddle"))
        } else {
            continue;
        };
        out.push(Detected { id: app.id.into(), app: app.name.into(), kind: "process".into(), detected_at: now, reason });
    }
    // Slack is always running for many people: only report a huddle when nothing more specific explains the open microphone.
    if out.len() > 1 {
        out.retain(|d| d.id != "slack");
    }
    out
}

/// A Google Meet call tab: "Meet - abc-defg-hij" (also with an en or em dash).
pub(super) fn is_meet_title(title: &str) -> bool {
    let t = title.trim();
    for sep in ["Meet - ", "Meet \u{2013} ", "Meet \u{2014} "] {
        if let Some(rest) = t.strip_prefix(sep) {
            return !rest.trim().is_empty();
        }
    }
    false
}

pub(super) fn is_teams_web_title(title: &str) -> bool {
    let t = title.to_lowercase();
    t.contains("| microsoft teams") && (t.contains("meeting") || t.contains("call") || t.contains("toplant"))
}

#[cfg(target_os = "macos")]
const BROWSERS: &[(&str, bool)] = &[("Google Chrome", true), ("Arc", true), ("Microsoft Edge", true), ("Brave Browser", true), ("Chromium", true), ("Vivaldi", true), ("Safari", false)];

pub(super) fn process_names() -> Vec<String> {
    use sysinfo::{ProcessesToUpdate, System};
    let Ok(mut sys) = System::new() else { return vec![] };
    sys.refresh_processes(ProcessesToUpdate::All, true);
    sys.processes().values().map(|p| p.name().to_string_lossy().to_string()).collect()
}

/// Browser tab titles, one entry per running browser. Only macOS, only when asked for.
#[cfg(target_os = "macos")]
pub(super) async fn browser_titles(running: &[String]) -> (Vec<(String, Vec<String>)>, Option<String>) {
    let have: HashSet<String> = running.iter().map(|n| n.trim().to_string()).collect();
    let mut out = vec![];
    let mut note: Option<String> = None;
    for (name, chromium) in BROWSERS {
        if !have.contains(*name) {
            continue;
        }
        let title_of = if *chromium { "title" } else { "name" };
        let script = format!("set out to \"\"\ntell application \"{name}\"\nrepeat with w in windows\nrepeat with t in tabs of w\nset out to out & ({title_of} of t) & linefeed\nend repeat\nend repeat\nend tell\nreturn out");
        let run = tokio::process::Command::new("osascript").arg("-e").arg(script).kill_on_drop(true).output();
        match tokio::time::timeout(Duration::from_secs(6), run).await {
            Ok(Ok(o)) if o.status.success() => out.push((name.to_string(), String::from_utf8_lossy(&o.stdout).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())),
            Ok(Ok(o)) => {
                let err = String::from_utf8_lossy(&o.stderr).to_string();
                note = Some(if err.contains("-1743") || err.to_lowercase().contains("not authorized") {
                    format!("macOS blocked Polymind from reading the tabs of {name}. Open System Settings > Privacy & Security > Automation, turn on {name} under Polymind, then try again.")
                } else {
                    format!("could not read the tabs of {name}")
                });
            }
            _ => note = Some(format!("{name} did not answer in time")),
        }
    }
    (out, note)
}

#[cfg(not(target_os = "macos"))]
pub(super) async fn browser_titles(_running: &[String]) -> (Vec<(String, Vec<String>)>, Option<String>) {
    (vec![], Some("reading browser tabs is only available on macOS".into()))
}

pub(super) fn browser_matches(tabs: &[(String, Vec<String>)], mic_busy: Option<bool>, now: i64) -> Vec<Detected> {
    let mut out = vec![];
    for (browser, titles) in tabs {
        if titles.iter().any(|t| is_meet_title(t)) {
            out.push(Detected { id: format!("meet:{}", browser.to_lowercase().replace(' ', "-")), app: format!("Google Meet ({browser})"), kind: "browser".into(), detected_at: now, reason: "a Meet call tab is open".into() });
        } else if mic_busy == Some(true) && titles.iter().any(|t| is_teams_web_title(t)) {
            out.push(Detected { id: format!("teams-web:{}", browser.to_lowercase().replace(' ', "-")), app: format!("Microsoft Teams ({browser})"), kind: "browser".into(), detected_at: now, reason: "a Teams meeting tab is open and the microphone is in use".into() });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn zoom_is_a_meeting_only_when_its_call_helper_runs() {
        assert!(match_processes(&names(&["zoom.us", "Finder"]), Some(false), 1).is_empty());
        let d = match_processes(&names(&["zoom.us", "CptHost"]), Some(false), 1);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].id, "zoom");
    }

    #[test]
    fn teams_needs_the_microphone_to_be_in_use() {
        assert!(match_processes(&names(&["MSTeams"]), Some(false), 1).is_empty());
        assert!(match_processes(&names(&["MSTeams"]), None, 1).is_empty());
        let d = match_processes(&names(&["ms-teams.exe"]), Some(true), 1);
        assert_eq!(d[0].app, "Microsoft Teams");
    }

    #[test]
    fn slack_only_counts_when_alone() {
        assert_eq!(match_processes(&names(&["Slack"]), Some(true), 1)[0].id, "slack");
        let d = match_processes(&names(&["Slack", "zoom.us", "CptHost"]), Some(true), 1);
        assert_eq!(d.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["zoom"]);
    }

    #[test]
    fn meet_tabs_are_recognised() {
        assert!(is_meet_title("Meet - abc-defg-hij"));
        assert!(is_meet_title("Meet \u{2013} Team sync"));
        assert!(!is_meet_title("Google Meet"));
        assert!(!is_meet_title("Meet - "));
        let tabs = vec![("Google Chrome".to_string(), vec!["Inbox".to_string(), "Meet - abc-defg-hij".to_string()])];
        let d = browser_matches(&tabs, None, 5);
        assert_eq!(d[0].id, "meet:google-chrome");
        assert!(browser_matches(&[("Safari".into(), vec!["Weather".into()])], Some(true), 5).is_empty());
    }
}
