//! Polymind "calendar" for the Meetings feature: RPC adapter. The user's real meetings (Google Meet, Microsoft Teams,
//! Zoom) come from, in order of robustness:
//!
//! 1. an iCalendar subscription link (Google "secret address in iCal format", Outlook.com / Microsoft 365 "published
//!    calendar" ICS link, Apple, anything). The link is a SECRET: it lives in the secret store (OS keychain), is never
//!    logged and never sent back to the UI (only host + last four characters). It is fetched on a schedule (default
//!    10 minutes, only while Polymind runs and a window is open), parsed by `pm-calendar` and cached in the store.
//! 2. a one-off `.ics` file import.
//! 3. the user's own MCP servers from the marketplace, read through their calendar tool: Google Workspace
//!    (`google-workspace`) and Microsoft 365 (`microsoft-365`). Only a fixed list of read-only tool names is ever
//!    called, and only after the user switched that connector on.
//!
//! Methods: `polymind.calendar.sources.{list,add,update,remove,test,refresh}`, `.import`, `.events`,
//! `.settings.{get,set}`, `.createMeeting`. Pushed event: `polymind.calendar.updated`.
//!
//! Network safety (SSRF): http(s) only; a numeric private address or `localhost` is accepted only because the user
//! typed it, link-local / metadata / unspecified addresses never; a host NAME must resolve to public addresses; the
//! connection is pinned to the checked addresses; redirects are followed by hand (max 5) and every hop is checked
//! again; 30 s timeout; 5 MB limit.
//!
//! Demo servers (`ui_dev --demo`) never touch the network: a fixed calendar relative to "now" is served instead.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{Local, TimeZone as _};
use pm_calendar::{events_from_tool_output, parse_events, Event};
use pm_types::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::ctx::UiCtx;
use crate::wire::{now, p_bool, p_str, p_u64, RpcError, RpcResult};

/// Methods this module answers (advertised in the hello frame).
pub const METHODS: &[&str] = &[
    "polymind.calendar.sources.list",
    "polymind.calendar.sources.add",
    "polymind.calendar.sources.update",
    "polymind.calendar.sources.remove",
    "polymind.calendar.sources.test",
    "polymind.calendar.sources.refresh",
    "polymind.calendar.import",
    "polymind.calendar.events",
    "polymind.calendar.settings.get",
    "polymind.calendar.settings.set",
    "polymind.calendar.createMeeting",
];

const KV_SOURCES: &str = "calendar/sources/";
const KV_EVENTS: &str = "calendar/events/";
const KV_SETTINGS: &str = "calendar/settings";
const KV_LINKS: &str = "calendar/links/";
const MEETING_KV: &str = "meetings/m/";
const SECRET_PROVIDER: &str = "calendar";
const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const DAY_MS: i64 = 86_400_000;
const ID_GOOGLE: &str = "mcp-google";
const ID_MICROSOFT: &str = "mcp-microsoft";

// ------------------------------------------------------------------ data

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Source {
    id: String,
    /// "ics-url" | "ics-file" | "mcp-google" | "mcp-microsoft"
    kind: String,
    name: String,
    enabled: bool,
    /// Host of the link: what the UI shows instead of the secret.
    url_hint: Option<String>,
    created_at: i64,
    last_sync_at: Option<i64>,
    last_attempt_at: Option<i64>,
    last_ok: Option<bool>,
    last_error: Option<String>,
    event_count: u32,
    /// For an imported file: a hash of its text, so the same file is not imported twice.
    content_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    interval_minutes: u32,
    notify: bool,
    lead_minutes: u32,
    use_google_mcp: bool,
    use_microsoft_mcp: bool,
    google_email: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self { interval_minutes: 10, notify: true, lead_minutes: 5, use_google_mcp: false, use_microsoft_mcp: false, google_email: String::new() }
    }
}

fn demo() -> bool {
    std::env::var_os(super::feat_channels::SIMULATE_ENV).is_some_and(|v| !v.is_empty() && v != "0")
}

fn clip(s: &str, max: usize) -> String {
    let t: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        format!("{t}…")
    } else {
        t
    }
}

/// Longest calendar name kept (characters).
const MAX_NAME: usize = 80;

/// The name of a calendar in one line, by the shared name rule: hidden characters are dropped and a long name is cut.
/// `None` when nothing that can be seen is left.
fn clean_calendar_name(raw: &str) -> Option<String> {
    use pm_remote_proto::names::clean_name;
    let one_line = raw.replace(['\n', '\r', '\t', '\u{2028}', '\u{2029}'], " ");
    let name = clean_name(&one_line, usize::MAX)?;
    if name.chars().count() <= MAX_NAME {
        return Some(name);
    }
    // cut by the rule too, so that no half of a joined emoji stays behind
    clean_name(&name, MAX_NAME).map(|n| format!("{n}…"))
}

/// The typed `name`, cleaned. One with nothing to see is refused: dropped without a word it would look like a rename
/// that did nothing.
fn typed_calendar_name(ctx: &UiCtx, p: &Value) -> Result<Option<String>, RpcError> {
    let Some(raw) = p_str(p, "name") else { return Ok(None) };
    clean_calendar_name(raw).map(Some).ok_or_else(|| {
        let msg = if crate::translate::prefers_turkish(ctx) { "Adda görünen bir karakter yok." } else { "The name has no visible characters." };
        RpcError::invalid(msg).with_detail_code("name_invisible")
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn new_id() -> String {
    format!("cal-{}", &hex(&Sha256::digest(format!("{}{}", uuid::Uuid::new_v4(), now()).as_bytes()))[..12])
}

fn local_midnight_ms(offset_days: i64) -> i64 {
    let d = Local::now().date_naive() + chrono::Duration::days(offset_days);
    Local.from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap()).earliest().map(|t| t.timestamp_millis()).unwrap_or_else(|| now() - now() % DAY_MS)
}

// ------------------------------------------------------------------ storage

async fn settings(ctx: &UiCtx) -> Settings {
    ctx.deps.store.kv_get(KV_SETTINGS).await.ok().flatten().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
}

async fn load_source(ctx: &UiCtx, id: &str) -> Option<Source> {
    ctx.deps.store.kv_get(&format!("{KV_SOURCES}{id}")).await.ok().flatten().and_then(|v| serde_json::from_value(v).ok())
}

async fn save_source(ctx: &UiCtx, s: &Source) -> Result<(), RpcError> {
    ctx.deps.store.kv_set(&format!("{KV_SOURCES}{}", s.id), &serde_json::to_value(s).unwrap_or(Value::Null)).await?;
    Ok(())
}

async fn all_sources(ctx: &UiCtx) -> Vec<Source> {
    let mut v: Vec<Source> = ctx.deps.store.kv_list(KV_SOURCES).await.unwrap_or_default().into_iter().filter_map(|(_, v)| serde_json::from_value(v).ok()).collect();
    v.sort_by_key(|s| (s.created_at, s.id.clone()));
    v
}

async fn load_cache(ctx: &UiCtx, id: &str) -> Vec<Event> {
    ctx.deps
        .store
        .kv_get(&format!("{KV_EVENTS}{id}"))
        .await
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v.get("events").cloned().unwrap_or(Value::Null)).ok())
        .unwrap_or_default()
}

async fn save_cache(ctx: &UiCtx, id: &str, events: &[Event]) {
    let v = json!({ "events": events, "at": now() });
    let _ = ctx.deps.store.kv_set(&format!("{KV_EVENTS}{id}"), &v).await;
}

fn secrets(ctx: &UiCtx) -> Arc<dyn SecretStore> {
    ctx.deps.router.secret_store()
}

fn changed(ctx: &UiCtx, source: Option<&str>) {
    ctx.emit_event("polymind.calendar.updated", json!({ "ts": now(), "sourceId": source }));
}

fn source_view(s: &Source) -> Value {
    json!({
        "id": s.id, "kind": s.kind, "name": s.name, "enabled": s.enabled, "urlHint": s.url_hint,
        "createdAt": s.created_at, "lastSyncAt": s.last_sync_at, "lastAttemptAt": s.last_attempt_at,
        "lastOk": s.last_ok, "lastError": s.last_error, "lastErrorCode": s.last_error.as_deref().map(error_code), "eventCount": s.event_count,
    })
}

/// Stable code for an error text of this module, so the page can say it in the user's language (the English text
/// stays in `error` / `lastError`, and is the only place the details of a tool's own message live).
fn error_code(msg: &str) -> &'static str {
    const CODES: &[(&str, &str)] = &[
        ("paste the calendar link first", "LINK_EMPTY"),
        ("the link is too long", "LINK_TOO_LONG"),
        ("this is not a valid web address", "LINK_INVALID"),
        ("only http and https links are supported", "LINK_SCHEME"),
        ("the link has no host name", "LINK_NO_HOST"),
        ("this address is not allowed", "ADDRESS_BLOCKED"),
        ("this host name points to an address that is not allowed", "ADDRESS_BLOCKED"),
        ("the link redirects to a private network address", "ADDRESS_PRIVATE"),
        ("this host name points to a private network address", "ADDRESS_PRIVATE"),
        ("the host name could not be found", "HOST_NOT_FOUND"),
        ("the server did not answer in time", "TIMEOUT"),
        ("could not connect to the server", "CONNECT_FAILED"),
        ("the download failed", "DOWNLOAD_FAILED"),
        ("could not start the download", "DOWNLOAD_FAILED"),
        ("the server redirected", "REDIRECT_INVALID"),
        ("the link redirects to an unsupported address", "REDIRECT_INVALID"),
        ("too many redirects", "REDIRECT_INVALID"),
        ("the server refused the link", "LINK_REFUSED"),
        ("the server answered", "HTTP_ERROR"),
        ("the calendar is larger than 5 MB", "TOO_LARGE"),
        ("the file is larger than 5 MB", "TOO_LARGE"),
        ("the link did not return a calendar", "NOT_A_CALENDAR"),
        ("this file is not a calendar", "NOT_A_CALENDAR"),
        ("the link is missing from the keychain", "LINK_MISSING"),
        ("the keychain refused to store the link", "KEYCHAIN_FAILED"),
        ("this calendar is already added", "ALREADY_ADDED"),
        ("this file is already imported", "ALREADY_ADDED"),
        ("this calendar has no events", "NO_EVENTS"),
        ("the server is not installed", "CONNECTOR_NOT_INSTALLED"),
        ("the server is not running", "CONNECTOR_NOT_RUNNING"),
        ("the server has no calendar tool", "CONNECTOR_NO_TOOL"),
        ("enter your Google account e-mail", "EMAIL_NEEDED"),
        ("enter a valid e-mail address", "EMAIL_INVALID"),
        ("the calendar tool needs a value", "TOOL_INPUT_UNKNOWN"),
        ("the calendar tool did not answer in time", "TOOL_TIMEOUT"),
        ("sign-in needed", "SIGN_IN_NEEDED"),
        ("already refreshing", "BUSY"),
        ("unknown calendar source", "SOURCE_NOT_FOUND"),
        ("calendar not found", "SOURCE_NOT_FOUND"),
        ("this event is no longer in the calendar", "EVENT_NOT_FOUND"),
    ];
    CODES.iter().find(|(prefix, _)| msg.starts_with(prefix)).map(|(_, c)| *c).unwrap_or("FAILED")
}

/// An `INVALID_REQUEST` error carrying the code of its text.
fn invalid(msg: impl Into<String>) -> RpcError {
    let msg = msg.into();
    let code = error_code(&msg);
    RpcError::invalid(msg).with_detail_code(code)
}

// ------------------------------------------------------------------ safe fetch

#[derive(Debug, PartialEq)]
enum Net {
    Public,
    /// Loopback, LAN, unique-local, shared address space: allowed only when the user typed that address.
    Private,
    /// Link-local (cloud metadata), unspecified, multicast, broadcast: never.
    Blocked,
}

fn classify(ip: IpAddr) -> Net {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            if a.is_unspecified() || a.is_link_local() || a.is_broadcast() || a.is_multicast() || o[0] == 0 {
                Net::Blocked
            } else if a.is_loopback() || a.is_private() || (o[0] == 100 && (o[1] & 0xC0) == 64) {
                Net::Private
            } else {
                Net::Public
            }
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return classify(IpAddr::V4(v4));
            }
            let s0 = a.segments()[0];
            if a.is_unspecified() || a.is_multicast() || (s0 & 0xffc0) == 0xfe80 {
                Net::Blocked
            } else if a.is_loopback() || (s0 & 0xfe00) == 0xfc00 {
                Net::Private
            } else {
                Net::Public
            }
        }
    }
}

fn normalize_url(input: &str) -> Result<reqwest::Url, String> {
    let t = input.trim();
    if t.is_empty() {
        return Err("paste the calendar link first".into());
    }
    if t.len() > 4096 {
        return Err("the link is too long".into());
    }
    let lower = t.to_ascii_lowercase();
    let t = if lower.starts_with("webcal://") {
        format!("https://{}", &t[9..])
    } else if lower.starts_with("webcals://") {
        format!("https://{}", &t[10..])
    } else {
        t.to_string()
    };
    let u = reqwest::Url::parse(&t).map_err(|_| "this is not a valid web address".to_string())?;
    if u.scheme() != "http" && u.scheme() != "https" {
        return Err("only http and https links are supported".into());
    }
    if u.host_str().is_none_or(str::is_empty) {
        return Err("the link has no host name".into());
    }
    Ok(u)
}

fn host_ip(host: &str) -> Option<IpAddr> {
    host.trim_start_matches('[').trim_end_matches(']').parse().ok()
}

/// Checks the host of one hop and returns the addresses to connect to.
async fn vet_host(url: &reqwest::Url, first_hop: bool, origin: &(String, u16)) -> Result<Vec<SocketAddr>, String> {
    let host = url.host_str().unwrap_or_default().to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    let same_origin = origin.0.eq_ignore_ascii_case(&host) && origin.1 == port;
    let typed_ok = first_hop || same_origin;
    if let Some(ip) = host_ip(&host) {
        return match classify(ip) {
            Net::Blocked => Err("this address is not allowed (link-local, unspecified or multicast)".into()),
            Net::Private if !typed_ok => Err("the link redirects to a private network address, which is refused".into()),
            _ => Ok(vec![SocketAddr::new(ip, port)]),
        };
    }
    let lower = host.to_ascii_lowercase();
    let is_localhost = lower == "localhost" || lower.ends_with(".localhost");
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port)).await.map_err(|_| "the host name could not be found".to_string())?.collect();
    if addrs.is_empty() {
        return Err("the host name could not be found".into());
    }
    for a in &addrs {
        match classify(a.ip()) {
            Net::Blocked => return Err("this host name points to an address that is not allowed".into()),
            Net::Private if is_localhost && typed_ok => {}
            Net::Private => return Err("this host name points to a private network address; type the numeric address if it is your own server".into()),
            Net::Public => {}
        }
    }
    Ok(addrs)
}

fn net_err(e: reqwest::Error) -> String {
    let e = e.without_url();
    if e.is_timeout() {
        "the server did not answer in time".into()
    } else if e.is_connect() {
        "could not connect to the server".into()
    } else {
        "the download failed".into()
    }
}

/// Downloads the calendar text. Errors never contain the link.
async fn fetch_text(link: &str) -> Result<String, String> {
    let mut url = normalize_url(link)?;
    let origin = (url.host_str().unwrap_or_default().to_string(), url.port_or_known_default().unwrap_or(443));
    for hop in 0..=MAX_REDIRECTS {
        let addrs = vet_host(&url, hop == 0, &origin).await?;
        let host = url.host_str().unwrap_or_default().to_string();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent("Polymind-Calendar")
            .resolve_to_addrs(&host, &addrs)
            .build()
            .map_err(|_| "could not start the download".to_string())?;
        let mut resp = client.get(url.clone()).header("Accept", "text/calendar, text/plain;q=0.8, */*;q=0.1").send().await.map_err(net_err)?;
        let status = resp.status();
        if status.is_redirection() {
            let loc = resp.headers().get("location").and_then(|v| v.to_str().ok()).ok_or_else(|| "the server redirected without a target".to_string())?;
            url = url.join(loc).map_err(|_| "the server redirected to an invalid address".to_string())?;
            if url.scheme() != "http" && url.scheme() != "https" {
                return Err("the link redirects to an unsupported address".into());
            }
            continue;
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
            return Err(format!("the server refused the link ({}); it may have been reset or revoked", status.as_u16()));
        }
        if !status.is_success() {
            return Err(format!("the server answered {}", status.as_u16()));
        }
        if resp.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
            return Err("the calendar is larger than 5 MB".into());
        }
        let mut buf: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(net_err)? {
            if buf.len() + chunk.len() > MAX_BYTES {
                return Err("the calendar is larger than 5 MB".into());
            }
            buf.extend_from_slice(&chunk);
        }
        return Ok(String::from_utf8_lossy(&buf).into_owned());
    }
    Err("too many redirects".into())
}

/// `X-WR-CALNAME`, also with parameters (`X-WR-CALNAME;VALUE=TEXT:Work`) and iCalendar text escapes.
fn calendar_name(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let l = l.trim_end_matches('\r');
        // `get`: a line that starts with a multi-byte letter must not be sliced inside it.
        let head = l.get(..12)?;
        if !head.eq_ignore_ascii_case("X-WR-CALNAME") || !matches!(l.as_bytes().get(12), Some(b':' | b';')) {
            return None;
        }
        let (_, value) = l.split_once(':')?;
        let mut out = String::new();
        let mut chars = value.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n' | 'N') => out.push(' '),
                Some(x) => out.push(x),
                None => {}
            }
        }
        clean_calendar_name(&out)
    })
}

/// A fixed calendar for demo servers, relative to now.
fn demo_ics() -> String {
    let base = now();
    let f = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).unwrap().format("%Y%m%dT%H%M%SZ").to_string();
    let fd = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).unwrap().format("%Y%m%d").to_string();
    let min = 60_000i64;
    let mut s = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Polymind//Demo//EN\r\nX-WR-CALNAME:Demo calendar\r\n");
    let mut ev = |uid: &str, start: i64, len: i64, title: &str, extra: &str| {
        s.push_str(&format!("BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:{title}\r\n{extra}END:VEVENT\r\n", f(start), f(start + len * min)));
    };
    ev("demo-meet", base + 8 * min, 30, "Product sync", "ORGANIZER;CN=Ayse Demir:mailto:ayse@example.com\r\nATTENDEE;CN=Can Yilmaz:mailto:can@example.com\r\nATTENDEE;CN=Deniz Kaya:mailto:deniz@example.com\r\nLOCATION:https://meet.google.com/abc-defg-hij\r\n");
    ev("demo-teams", base + DAY_MS + 2 * 3_600_000, 45, "Quarterly review", "ORGANIZER;CN=Mert Aydin:mailto:mert@example.com\r\nATTENDEE:mailto:ayse@example.com\r\nLOCATION:Microsoft Teams Meeting\r\nX-MICROSOFT-SKYPETEAMSMEETINGURL:https://teams.microsoft.com/l/meetup-join/19%3ameeting_demo%40thread.v2/0\r\n");
    ev("demo-zoom", base + 2 * DAY_MS + 3 * 3_600_000, 60, "Customer call", "ORGANIZER;CN=Elif Sahin:mailto:elif@example.com\r\nDESCRIPTION:Join Zoom: https://us02web.zoom.us/j/123456789?pwd=demo\r\n");
    ev("demo-weekly", base + 3 * DAY_MS + 3_600_000, 25, "Weekly standup", "RRULE:FREQ=DAILY;COUNT=3\r\nLOCATION:https://meet.google.com/xyz-wxyz-abc\r\n");
    s.push_str(&format!("BEGIN:VEVENT\r\nUID:demo-allday\r\nDTSTART;VALUE=DATE:{}\r\nDTEND;VALUE=DATE:{}\r\nSUMMARY:Offsite day\r\nEND:VEVENT\r\n", fd(base + 4 * DAY_MS), fd(base + 5 * DAY_MS)));
    s.push_str("END:VCALENDAR\r\n");
    s
}

async fn fetch_events(link: &str, from: i64, to: i64) -> Result<(Vec<Event>, Option<String>), String> {
    let text = if demo() {
        normalize_url(link)?;
        demo_ics()
    } else {
        fetch_text(link).await?
    };
    let events = parse_events(&text, from, to).map_err(|_| "the link did not return a calendar (.ics); for Google use \"Secret address in iCal format\"".to_string())?;
    Ok((events, calendar_name(&text)))
}

/// Whether a stored link is the same calendar as `url`: `webcal://`, `webcals://` and `https://` name the same
/// calendar, and so do differences in host case, a default port or surrounding spaces.
fn same_link(stored: &str, url: &reqwest::Url) -> bool {
    normalize_url(stored).is_ok_and(|u| u == *url)
}

fn url_hint(link: &str) -> String {
    // Only the host: the rest of the link is the secret.
    let host = normalize_url(link).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| "calendar".into());
    format!("{host}/…")
}

// ------------------------------------------------------------------ MCP connectors

struct Connector {
    key: &'static str,
    id: &'static str,
    catalog_id: &'static str,
    /// Tool names (normalised: lower case, `-` as `_`) that only READ events. Nothing else is ever called.
    tools: &'static [&'static str],
}

const CONNECTORS: [Connector; 2] = [
    Connector { key: "google", id: ID_GOOGLE, catalog_id: "google-workspace", tools: &["get_events", "list_events"] },
    Connector { key: "microsoft", id: ID_MICROSOFT, catalog_id: "microsoft-365", tools: &["get_calendar_view", "list_calendar_events", "get_calendar_events"] },
];

fn norm_tool(name: &str) -> String {
    name.rsplit("__").next().unwrap_or(name).to_ascii_lowercase().replace('-', "_")
}

struct Found {
    server: String,
    state: McpServerState,
    error: Option<String>,
    tool: Option<Arc<dyn Tool>>,
}

async fn find_connector(ctx: &UiCtx, c: &Connector) -> Option<Found> {
    let list = ctx.deps.mcp.list().await;
    let st = list.into_iter().find(|s| s.config.catalog_id.as_deref() == Some(c.catalog_id) || s.config.name == c.catalog_id)?;
    let tool = if st.state == McpServerState::Running {
        ctx.deps.mcp.tools_for(std::slice::from_ref(&st.config.name)).into_iter().find(|t| c.tools.contains(&norm_tool(&t.spec().name).as_str()))
    } else {
        None
    };
    Some(Found { server: st.config.name.clone(), state: st.state, error: st.error.clone(), tool })
}

/// A start/end-of-range field name (normalised): `startDateTime`, `start_time`, `rangeEnd`, `end`. Not any name
/// that merely contains the word ("attendees", "sendUpdates", "extendedProperties" contain "end").
fn is_range_field(n: &str, word: &str) -> bool {
    const TAILS: &[&str] = &["", "time", "date", "datetime", "at", "ms"];
    let starts = n.strip_prefix(word).is_some_and(|rest| TAILS.contains(&rest));
    let ends = ["range", "window", "period", "time", "date", "dt"].iter().any(|head| n.strip_prefix(head).is_some_and(|rest| rest == word));
    starts || ends
}

/// Fills a tool input from its schema: time range, calendar, e-mail, page size. Unknown required fields are an error.
fn build_input(schema: &Value, from: i64, to: i64, email: &str) -> Result<Value, String> {
    let rfc = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let props = schema.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    let required: Vec<&str> = schema.get("required").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let mut out = serde_json::Map::new();
    for (name, def) in &props {
        let n = name.to_ascii_lowercase().replace(['-', '_', '$'], "");
        let ty = def.get("type").and_then(Value::as_str).unwrap_or("string");
        let v = if n.contains("email") || n == "user" || n == "useremail" {
            (!email.is_empty()).then(|| json!(email))
        } else if n.contains("calendarid") {
            Some(json!("primary"))
        } else if is_range_field(&n, "start") || matches!(n.as_str(), "timemin" | "from" | "fromdate" | "datefrom" | "mindate" | "after" | "since") {
            Some(json!(rfc(from)))
        } else if is_range_field(&n, "end") || matches!(n.as_str(), "timemax" | "to" | "todate" | "dateto" | "maxdate" | "before" | "until") {
            Some(json!(rfc(to)))
        } else if n == "maxresults" || n == "top" || n == "limit" || n == "pagesize" || n == "count" {
            Some(if ty == "string" { json!("250") } else { json!(250) })
        } else if n == "detailed" || n == "singleevents" {
            Some(json!(true))
        } else if n == "orderby" {
            Some(json!("startTime"))
        } else {
            None
        };
        if let Some(v) = v {
            out.insert(name.clone(), v);
        }
    }
    for r in required {
        if !out.contains_key(r) {
            return Err(if r.to_ascii_lowercase().contains("email") { "enter your Google account e-mail in the calendar settings".to_string() } else { format!("the calendar tool needs a value for \"{r}\" that Polymind does not know") });
        }
    }
    Ok(Value::Object(out))
}

async fn mcp_events(ctx: &UiCtx, c: &Connector, from: i64, to: i64) -> Result<Vec<Event>, String> {
    let st = settings(ctx).await;
    let found = find_connector(ctx, c).await.ok_or_else(|| "the server is not installed".to_string())?;
    if found.state != McpServerState::Running {
        return Err(found.error.map(|e| format!("the server is not running: {}", clip(&e, 160))).unwrap_or_else(|| "the server is not running".into()));
    }
    let tool = found.tool.ok_or_else(|| "the server has no calendar tool to read events".to_string())?;
    let spec = tool.spec();
    let input = build_input(&spec.input_schema, from, to, st.google_email.trim())?;
    let tctx = ToolContext {
        session_id: "calendar".into(),
        run_id: "calendar".into(),
        call_id: new_id(),
        cwd: std::env::temp_dir(),
        cancel: CancellationToken::new(),
        events: ctx.deps.hub.event_sink(),
        permission: ctx.deps.gate.clone() as Arc<dyn PermissionGate>,
        read_only: true,
    };
    let out = tokio::time::timeout(Duration::from_secs(90), tool.call(input, &tctx)).await.map_err(|_| "the calendar tool did not answer in time".to_string())?;
    if out.is_error {
        let msg = clip(out.content.trim(), 200);
        let low = msg.to_ascii_lowercase();
        return Err(if low.contains("auth") || low.contains("login") || low.contains("sign in") || low.contains("credential") || low.contains("token") { format!("sign-in needed: {msg}") } else { msg });
    }
    events_from_tool_output(&out.content)
}

// ------------------------------------------------------------------ syncing

fn in_flight() -> &'static Mutex<HashSet<String>> {
    static S: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

struct Guard(String);
impl Drop for Guard {
    fn drop(&mut self) {
        if let Ok(mut s) = in_flight().lock() {
            s.remove(&self.0);
        }
    }
}

async fn finish(ctx: &UiCtx, src: Source, res: Result<(Vec<Event>, Option<String>), String>) -> Result<u32, String> {
    // The fetch can take half a minute: the source is read again, so a rename or switch-off saved meanwhile is kept,
    // and a calendar removed meanwhile is not brought back (with a link that is no longer in the keychain).
    let mut src = match load_source(ctx, &src.id).await {
        Some(cur) => cur,
        None if src.kind.starts_with("ics-") => {
            let _ = ctx.deps.store.kv_delete(&format!("{KV_EVENTS}{}", src.id)).await;
            return res.map(|(events, _)| events.len() as u32);
        }
        None => src,
    };
    let t = now();
    src.last_attempt_at = Some(t);
    let out = match res {
        Ok((events, _)) => {
            src.last_sync_at = Some(t);
            src.last_ok = Some(true);
            src.last_error = None;
            src.event_count = events.len() as u32;
            save_cache(ctx, &src.id, &events).await;
            Ok(events.len() as u32)
        }
        Err(e) => {
            src.last_ok = Some(false);
            src.last_error = Some(clip(&e, 300));
            Err(e)
        }
    };
    let _ = save_source(ctx, &src).await;
    changed(ctx, Some(&src.id));
    out
}

/// Fetches one source now and stores the result (or the error) on it.
async fn sync_source(ctx: &Arc<UiCtx>, id: &str) -> Result<u32, String> {
    {
        let mut g = in_flight().lock().map_err(|_| "busy".to_string())?;
        if !g.insert(id.to_string()) {
            return Err("already refreshing".into());
        }
    }
    let _guard = Guard(id.to_string());
    let src = match load_source(ctx, id).await {
        Some(s) => s,
        None => match CONNECTORS.iter().find(|c| c.id == id) {
            // A connector's row is made by its first sync.
            Some(c) => Source { id: c.id.into(), kind: c.id.into(), name: if c.key == "google" { "Google Calendar".into() } else { "Microsoft 365 / Outlook".into() }, enabled: true, created_at: now(), ..Default::default() },
            None => return Err("unknown calendar source".into()),
        },
    };
    let from = local_midnight_ms(0);
    let to = from + 30 * DAY_MS;
    let res = match src.kind.as_str() {
        "ics-url" => match secrets(ctx).get(SECRET_PROVIDER, id).await {
            Some(link) => fetch_events(&link, from, to).await,
            None => Err("the link is missing from the keychain; add the calendar again".into()),
        },
        "mcp-google" | "mcp-microsoft" => {
            let c = CONNECTORS.iter().find(|c| c.id == src.kind).unwrap();
            mcp_events(ctx, c, from, to).await.map(|e| (e, None))
        }
        _ => return Ok(src.event_count),
    };
    finish(ctx, src, res).await
}

fn ensure_background(ctx: &Arc<UiCtx>) {
    static STARTED: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();
    let key = Arc::as_ptr(ctx) as usize;
    if !STARTED.get_or_init(Default::default).lock().map(|mut s| s.insert(key)).unwrap_or(false) {
        return;
    }
    let weak = Arc::downgrade(ctx);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        loop {
            let Some(ctx) = weak.upgrade() else {
                if let Some(Ok(mut s)) = STARTED.get().map(|s| s.lock()) {
                    s.remove(&key);
                }
                return;
            };
            // Only while a window is open: nothing is fetched for a closed app.
            if ctx.deps.hub.client_count() > 0 {
                let st = settings(&ctx).await;
                let t = now();
                let due_after = i64::from(st.interval_minutes) * 60_000;
                let mut ids: Vec<(String, Option<i64>)> = all_sources(&ctx).await.into_iter().filter(|s| s.enabled && matches!(s.kind.as_str(), "ics-url" | "mcp-google" | "mcp-microsoft")).map(|s| (s.id, s.last_attempt_at)).collect();
                for (c, on) in [(&CONNECTORS[0], st.use_google_mcp), (&CONNECTORS[1], st.use_microsoft_mcp)] {
                    if on && !ids.iter().any(|(i, _)| i == c.id) {
                        ids.push((c.id.to_string(), None));
                    }
                }
                for (id, last) in ids {
                    let connector_on = CONNECTORS.iter().find(|c| c.id == id).map(|c| if c.key == "google" { st.use_google_mcp } else { st.use_microsoft_mcp });
                    if connector_on == Some(false) {
                        continue;
                    }
                    if last.is_none_or(|l| t - l >= due_after) {
                        let _ = sync_source(&ctx, &id).await;
                    }
                }
            }
            drop(ctx);
            tokio::time::sleep(Duration::from_secs(20)).await;
        }
    });
}

// ------------------------------------------------------------------ methods

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    ensure_background(ctx);
    Some(match method {
        "polymind.calendar.sources.list" => sources_list(ctx).await,
        "polymind.calendar.sources.add" => sources_add(ctx, p).await,
        "polymind.calendar.sources.update" => sources_update(ctx, p).await,
        "polymind.calendar.sources.remove" => sources_remove(ctx, p).await,
        "polymind.calendar.sources.test" => sources_test(p).await,
        "polymind.calendar.sources.refresh" => sources_refresh(ctx, p).await,
        "polymind.calendar.import" => import(ctx, p).await,
        "polymind.calendar.events" => events(ctx, p).await,
        "polymind.calendar.settings.get" => Ok(settings_view(&settings(ctx).await)),
        "polymind.calendar.settings.set" => settings_set(ctx, p).await,
        "polymind.calendar.createMeeting" => create_meeting(ctx, p).await,
        _ => return None,
    })
}

fn settings_view(s: &Settings) -> Value {
    json!({
        "intervalMinutes": s.interval_minutes, "notify": s.notify, "leadMinutes": s.lead_minutes,
        "useGoogleMcp": s.use_google_mcp, "useMicrosoftMcp": s.use_microsoft_mcp, "googleEmail": s.google_email,
        "demo": demo(),
    })
}

async fn connector_rows(ctx: &UiCtx, st: &Settings) -> Vec<Value> {
    let mut rows = vec![];
    for c in &CONNECTORS {
        let found = find_connector(ctx, c).await;
        let on = if c.key == "google" { st.use_google_mcp } else { st.use_microsoft_mcp };
        let meta = load_source(ctx, c.id).await;
        let needs_email = c.key == "google" && st.google_email.trim().is_empty();
        let state = match &found {
            None => "notInstalled",
            Some(f) => match f.state {
                McpServerState::Running if f.tool.is_none() => "noTool",
                McpServerState::Running if needs_email => "needsEmail",
                McpServerState::Running if !on => "off",
                McpServerState::Running => "ready",
                McpServerState::Starting => "starting",
                McpServerState::Error => "error",
                _ => "stopped",
            },
        };
        rows.push(json!({
            "id": c.id, "key": c.key, "catalogId": c.catalog_id,
            "installed": found.is_some(),
            "serverName": found.as_ref().map(|f| f.server.clone()),
            "serverState": found.as_ref().map(|f| serde_json::to_value(f.state).unwrap_or(Value::Null)),
            "serverError": found.as_ref().and_then(|f| f.error.as_deref().map(|e| clip(e, 200))),
            "tool": found.as_ref().and_then(|f| f.tool.as_ref().map(|t| norm_tool(&t.spec().name))),
            "enabled": on,
            "state": state,
            "lastSyncAt": meta.as_ref().and_then(|m| m.last_sync_at),
            "lastAttemptAt": meta.as_ref().and_then(|m| m.last_attempt_at),
            "lastOk": meta.as_ref().and_then(|m| m.last_ok),
            "lastError": meta.as_ref().and_then(|m| m.last_error.clone()),
            "lastErrorCode": meta.as_ref().and_then(|m| m.last_error.as_deref().map(error_code)),
            "eventCount": meta.as_ref().map(|m| m.event_count).unwrap_or(0),
        }));
    }
    rows
}

async fn sources_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let st = settings(ctx).await;
    let sources: Vec<Value> = all_sources(ctx).await.iter().filter(|s| s.kind == "ics-url" || s.kind == "ics-file").map(source_view).collect();
    Ok(json!({ "sources": sources, "connectors": connector_rows(ctx, &st).await, "settings": settings_view(&st) }))
}

fn test_view(events: &[Event], name: Option<String>) -> Value {
    json!({
        "ok": true,
        "name": name,
        "count": events.len(),
        "next": events.iter().take(5).map(|e| json!({ "title": e.title, "startMs": e.start_ms, "endMs": e.end_ms, "allDay": e.all_day, "provider": e.provider })).collect::<Vec<_>>(),
    })
}

async fn sources_test(p: &Value) -> RpcResult {
    let url = p_str(p, "url").ok_or_else(|| invalid("paste the calendar link first"))?;
    let from = local_midnight_ms(0);
    // A failed test is an answer, not a protocol error.
    Ok(match fetch_events(url, from, from + 30 * DAY_MS).await {
        Ok((events, name)) => test_view(&events, name),
        Err(e) => json!({ "ok": false, "error": e, "errorCode": error_code(&e) }),
    })
}

async fn sources_add(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    // Trimmed before it is stored, so the duplicate check below matches a link pasted with a trailing space.
    let link = p_str(p, "url").ok_or_else(|| invalid("paste the calendar link first"))?.trim().to_string();
    let url = normalize_url(&link).map_err(invalid)?;
    let typed = typed_calendar_name(ctx, p)?;
    let store = secrets(ctx);
    for s in all_sources(ctx).await.into_iter().filter(|s| s.kind == "ics-url") {
        if store.get(SECRET_PROVIDER, &s.id).await.is_some_and(|x| same_link(&x, &url)) {
            return Err(invalid(format!("this calendar is already added as \"{}\"", s.name)));
        }
    }
    let from = local_midnight_ms(0);
    let (events, cal_name) = fetch_events(&link, from, from + 30 * DAY_MS).await.map_err(invalid)?;
    let id = new_id();
    store.set(SECRET_PROVIDER, &id, &link).await.map_err(|_| RpcError::unavailable("the keychain refused to store the link").with_detail_code("KEYCHAIN_FAILED"))?;
    let name = typed.or(cal_name).unwrap_or_else(|| url.host_str().unwrap_or("Calendar").to_string());
    let t = now();
    let src = Source { id: id.clone(), kind: "ics-url".into(), name, enabled: true, url_hint: Some(url_hint(&link)), created_at: t, last_sync_at: Some(t), last_attempt_at: Some(t), last_ok: Some(true), event_count: events.len() as u32, ..Default::default() };
    if let Err(e) = save_source(ctx, &src).await {
        // No source row: the secret link must not stay behind in the keychain.
        let _ = store.delete(SECRET_PROVIDER, &id).await;
        return Err(e);
    }
    save_cache(ctx, &id, &events).await;
    changed(ctx, Some(&id));
    Ok(json!({ "source": source_view(&src), "test": test_view(&events, None) }))
}

async fn sources_update(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id is required"))?;
    let mut s = load_source(ctx, id).await.ok_or_else(|| invalid("calendar not found"))?;
    if let Some(n) = typed_calendar_name(ctx, p)? {
        s.name = n;
    }
    if let Some(e) = p_bool(p, "enabled") {
        s.enabled = e;
    }
    save_source(ctx, &s).await?;
    changed(ctx, Some(id));
    Ok(json!({ "source": source_view(&s) }))
}

async fn sources_remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id is required"))?;
    if load_source(ctx, id).await.is_none() {
        return Err(invalid("calendar not found"));
    }
    let _ = secrets(ctx).delete(SECRET_PROVIDER, id).await;
    let _ = ctx.deps.store.kv_delete(&format!("{KV_SOURCES}{id}")).await;
    let _ = ctx.deps.store.kv_delete(&format!("{KV_EVENTS}{id}")).await;
    changed(ctx, Some(id));
    Ok(json!({ "removed": true, "id": id }))
}

async fn sources_refresh(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let st = settings(ctx).await;
    let mut ids: Vec<String> = match p_str(p, "id") {
        Some(id) => vec![id.to_string()],
        None => all_sources(ctx).await.into_iter().filter(|s| s.enabled && s.kind == "ics-url").map(|s| s.id).collect(),
    };
    if p_str(p, "id").is_none() {
        if st.use_google_mcp {
            ids.push(ID_GOOGLE.into());
        }
        if st.use_microsoft_mcp {
            ids.push(ID_MICROSOFT.into());
        }
    }
    let mut results = vec![];
    for id in ids {
        let r = sync_source(ctx, &id).await;
        results.push(match r {
            Ok(n) => json!({ "id": id, "ok": true, "count": n }),
            Err(e) => json!({ "id": id, "ok": false, "error": clip(&e, 300), "errorCode": error_code(&e) }),
        });
    }
    Ok(json!({ "results": results }))
}

async fn import(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let text = p.get("text").and_then(Value::as_str).ok_or_else(|| RpcError::invalid("text is required"))?;
    if text.len() > MAX_BYTES {
        return Err(invalid("the file is larger than 5 MB"));
    }
    let from = now() - 30 * DAY_MS;
    let events = parse_events(text, from, from + 210 * DAY_MS).map_err(|_| invalid("this file is not a calendar (.ics)"))?;
    if events.is_empty() {
        return Err(invalid("this calendar has no events from the last 30 days or the next 6 months"));
    }
    // The same file twice would list every event twice.
    let hash = content_hash(text);
    if let Some(s) = all_sources(ctx).await.into_iter().find(|s| s.kind == "ics-file" && s.content_hash.as_deref() == Some(hash.as_str())) {
        return Err(invalid(format!("this file is already imported as \"{}\"", s.name)));
    }
    let id = new_id();
    // The calendar's own name first: the page sends the file name ("work.ics") only as a fallback.
    let given = p_str(p, "name").and_then(|n| clean_calendar_name(&file_stem(n)));
    let tr = p_str(p, "language").map(|l| l.to_ascii_lowercase().starts_with("tr")).unwrap_or_else(|| crate::translate::prefers_turkish(ctx));
    let name = calendar_name(text)
        .or(given)
        .unwrap_or_else(|| if tr { "İçe aktarılan takvim".into() } else { "Imported calendar".into() });
    let t = now();
    let src = Source { id: id.clone(), kind: "ics-file".into(), name, enabled: true, created_at: t, last_sync_at: Some(t), last_attempt_at: Some(t), last_ok: Some(true), event_count: events.len() as u32, content_hash: Some(hash), ..Default::default() };
    save_source(ctx, &src).await?;
    save_cache(ctx, &id, &events).await;
    changed(ctx, Some(&id));
    Ok(json!({ "source": source_view(&src), "count": events.len() }))
}

/// A hash of a calendar file's text that ignores line-ending and outer whitespace differences.
fn content_hash(text: &str) -> String {
    let norm = text.trim().replace("\r\n", "\n");
    hex(&Sha256::digest(norm.as_bytes()))[..32].to_string()
}

/// "Work.ics" -> "Work"; anything else stays as it is (trimmed).
fn file_stem(name: &str) -> String {
    let n = name.trim();
    match n.len().checked_sub(4).and_then(|i| n.get(i..)) {
        Some(ext) if ext.eq_ignore_ascii_case(".ics") => n[..n.len() - 4].trim().to_string(),
        _ => n.to_string(),
    }
}

async fn settings_set(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let mut s = settings(ctx).await;
    let before = (s.use_google_mcp, s.use_microsoft_mcp, s.google_email.clone());
    if let Some(n) = p_u64(p, "intervalMinutes") {
        s.interval_minutes = n.clamp(5, 1440) as u32;
    }
    if let Some(b) = p_bool(p, "notify") {
        s.notify = b;
    }
    if let Some(n) = p_u64(p, "leadMinutes") {
        s.lead_minutes = n.clamp(1, 60) as u32;
    }
    if let Some(b) = p_bool(p, "useGoogleMcp") {
        s.use_google_mcp = b;
    }
    if let Some(b) = p_bool(p, "useMicrosoftMcp") {
        s.use_microsoft_mcp = b;
    }
    if let Some(e) = p.get("googleEmail").and_then(Value::as_str) {
        let e = e.trim();
        if !e.is_empty() && (!e.contains('@') || e.len() > 200 || e.contains(char::is_whitespace)) {
            return Err(invalid("enter a valid e-mail address"));
        }
        s.google_email = e.to_string();
    }
    ctx.deps.store.kv_set(KV_SETTINGS, &serde_json::to_value(&s).unwrap_or(Value::Null)).await?;
    // A connector that was just switched on (or whose e-mail changed) is read right away.
    let mut ids = vec![];
    if (s.use_google_mcp && !before.0) || (s.use_google_mcp && before.2 != s.google_email) {
        ids.push(ID_GOOGLE);
    }
    if s.use_microsoft_mcp && !before.1 {
        ids.push(ID_MICROSOFT);
    }
    for id in ids {
        let _ = sync_source(ctx, id).await;
    }
    changed(ctx, None);
    Ok(settings_view(&s))
}

async fn events(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let from = p.get("fromMs").and_then(Value::as_i64).unwrap_or_else(|| local_midnight_ms(0));
    let to = p.get("toMs").and_then(Value::as_i64).unwrap_or(from.saturating_add(30 * DAY_MS));
    let limit = p_u64(p, "limit").unwrap_or(300).clamp(1, 2000) as usize;
    let st = settings(ctx).await;
    let mut out: Vec<(Event, String, String)> = vec![];
    let mut seen: HashSet<String> = HashSet::new();
    let sources = all_sources(ctx).await;
    let mut order: Vec<(String, String)> = sources.iter().filter(|s| s.enabled && (s.kind == "ics-url" || s.kind == "ics-file")).map(|s| (s.id.clone(), s.name.clone())).collect();
    if st.use_google_mcp {
        order.push((ID_GOOGLE.into(), "Google Calendar".into()));
    }
    if st.use_microsoft_mcp {
        order.push((ID_MICROSOFT.into(), "Microsoft 365".into()));
    }
    for (id, name) in order {
        for e in load_cache(ctx, &id).await {
            if !(e.start_ms < to && (e.end_ms > from || (e.end_ms == e.start_ms && e.start_ms >= from))) {
                continue;
            }
            // the same meeting often arrives through two sources (a link and a connector)
            let key = format!("{}|{}", e.start_ms, e.title.trim().to_lowercase());
            if seen.insert(key) {
                out.push((e, id.clone(), name.clone()));
            }
        }
    }
    out.sort_by(|a, b| a.0.start_ms.cmp(&b.0.start_ms).then_with(|| a.0.title.cmp(&b.0.title)));
    // More events than the limit: the answer says so (and how many there are), so the page can say later ones are
    // not shown instead of letting them vanish.
    let total = out.len();
    let truncated = total > limit;
    out.truncate(limit);
    let mut rows = vec![];
    for (e, sid, sname) in out {
        let mut v = serde_json::to_value(&e).unwrap_or(Value::Null);
        let meeting = linked_meeting(ctx, &e.id).await;
        if let Some(o) = v.as_object_mut() {
            o.insert("sourceId".into(), json!(sid));
            o.insert("sourceName".into(), json!(sname));
            o.insert("meetingId".into(), json!(meeting));
        }
        rows.push(v);
    }
    Ok(json!({ "events": rows, "now": now(), "settings": settings_view(&st), "total": total, "limit": limit, "truncated": truncated }))
}

// ------------------------------------------------------------------ meeting records

fn link_key(event_id: &str) -> String {
    format!("{KV_LINKS}{}", &hex(&Sha256::digest(event_id.as_bytes()))[..24])
}

/// The meeting record made from this event, when it still exists.
async fn linked_meeting(ctx: &UiCtx, event_id: &str) -> Option<String> {
    let v = ctx.deps.store.kv_get(&link_key(event_id)).await.ok().flatten()?;
    let id = v.get("meetingId").and_then(Value::as_str)?.to_string();
    ctx.deps.store.kv_get(&format!("{MEETING_KV}{id}")).await.ok().flatten().map(|_| id)
}

async fn find_event(ctx: &UiCtx, event_id: &str) -> Option<Event> {
    for s in all_sources(ctx).await.iter().map(|s| s.id.clone()).chain([ID_GOOGLE.to_string(), ID_MICROSOFT.to_string()]) {
        if let Some(e) = load_cache(ctx, &s).await.into_iter().find(|e| e.id == event_id) {
            return Some(e);
        }
    }
    None
}

type EventLocks = std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>;

fn event_locks() -> &'static Mutex<EventLocks> {
    static L: OnceLock<Mutex<EventLocks>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// The lock of one calendar event (made on first use).
fn event_lock(event_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut map = event_locks().lock().unwrap_or_else(|e| e.into_inner());
    map.entry(event_id.to_string()).or_default().clone()
}

/// Drops an event's lock entry when nobody else holds or waits for it, so the map does not grow without bound.
struct EventLockCleanup(String);
impl Drop for EventLockCleanup {
    fn drop(&mut self) {
        let mut map = event_locks().lock().unwrap_or_else(|e| e.into_inner());
        // 2 = the map's own copy plus the guard's owner still in scope
        if map.get(&self.0).is_some_and(|l| Arc::strong_count(l) <= 2) {
            map.remove(&self.0);
        }
    }
}

async fn create_meeting(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let event_id = p_str(p, "eventId").ok_or_else(|| RpcError::invalid("eventId is required"))?;
    // One at a time per event: a double click (or the banner and the panel at once, or two windows) must not make two
    // meetings for one event. Different events do not wait for each other.
    let lock = event_lock(event_id);
    let _one = lock.lock().await;
    let _cleanup = EventLockCleanup(event_id.to_string());
    if let Some(mid) = linked_meeting(ctx, event_id).await {
        let got = super::feat_meetings::dispatch(ctx, "polymind.meetings.get", &json!({ "id": mid })).await.unwrap_or_else(|| Err(RpcError::unavailable("meetings are not available")))?;
        return Ok(json!({ "meeting": got["meeting"], "existing": true, "eventId": event_id }));
    }
    let e = find_event(ctx, event_id).await.ok_or_else(|| invalid("this event is no longer in the calendar; refresh and try again"))?;
    let mut people: Vec<String> = vec![];
    for pe in e.organizer.iter().chain(e.attendees.iter()) {
        if let Some(n) = pe.name.clone().or_else(|| pe.email.clone()) {
            if !people.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                people.push(n);
            }
        }
    }
    people.truncate(60);
    // Labels in the page language (`language`: "tr" or "en", else the language of the open window), as the user reads
    // and edits these notes.
    let tr = p_str(p, "language").map(|l| l.to_ascii_lowercase().starts_with("tr")).unwrap_or_else(|| crate::translate::prefers_turkish(ctx));
    let (join, place, untitled) = if tr { ("Katıl", "Konum", "Takvim toplantısı") } else { ("Join", "Location", "Calendar meeting") };
    let mut notes = String::new();
    if let Some(u) = &e.join_url {
        notes.push_str(&format!("{join}: {u}\n"));
    }
    if let Some(l) = e.location.as_deref().filter(|l| Some(*l) != e.join_url.as_deref()) {
        notes.push_str(&format!("{place}: {}\n", clip(l, 300)));
    }
    if let Some(d) = &e.description {
        notes.push_str(&format!("\n{}\n", clip(d, 600)));
    }
    let title = if e.title.trim().is_empty() { untitled.to_string() } else { clip(e.title.trim(), 200) };
    let params = json!({ "title": title, "date": e.start_ms, "participants": people, "notes": notes.trim(), "calendarEventId": event_id });
    let created = super::feat_meetings::dispatch(ctx, "polymind.meetings.create", &params).await.unwrap_or_else(|| Err(RpcError::unavailable("meetings are not available")))?;
    let mid = created["meeting"]["id"].as_str().unwrap_or_default().to_string();
    if mid.is_empty() {
        return Err(RpcError::unavailable("the meeting could not be created"));
    }
    let _ = ctx.deps.store.kv_set(&link_key(event_id), &json!({ "meetingId": mid, "eventId": event_id, "at": now() })).await;
    changed(ctx, None);
    Ok(json!({ "meeting": created["meeting"], "existing": false, "eventId": event_id, "joinUrl": e.join_url }))
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_classified() {
        for (ip, want) in [
            ("8.8.8.8", Net::Public),
            ("127.0.0.1", Net::Private),
            ("10.1.2.3", Net::Private),
            ("192.168.0.9", Net::Private),
            ("172.16.0.1", Net::Private),
            ("100.64.0.1", Net::Private),
            ("169.254.169.254", Net::Blocked),
            ("0.0.0.0", Net::Blocked),
            ("224.0.0.1", Net::Blocked),
            ("::1", Net::Private),
            ("fe80::1", Net::Blocked),
            ("fd00::1", Net::Private),
            ("::ffff:169.254.169.254", Net::Blocked),
            ("2606:4700::1111", Net::Public),
        ] {
            assert_eq!(classify(ip.parse().unwrap()), want, "{ip}");
        }
    }

    #[test]
    fn demo_calendar_has_meet_teams_and_zoom_relative_to_now() {
        let t = now();
        let evs = parse_events(&demo_ics(), t - DAY_MS, t + 30 * DAY_MS).unwrap();
        let providers: HashSet<_> = evs.iter().filter_map(|e| e.provider.clone()).collect();
        assert!(["meet", "teams", "zoom"].iter().all(|p| providers.contains(*p)), "{providers:?}");
        assert!(evs.iter().any(|e| e.all_day) && evs.iter().filter(|e| e.uid == "demo-weekly").count() == 3);
        assert!(evs.iter().any(|e| e.start_ms > t && e.start_ms < t + 10 * 60_000), "one meeting starts within minutes");
    }

    #[test]
    fn links_are_normalised_and_masked() {
        assert_eq!(normalize_url("webcal://calendar.example.com/a.ics").unwrap().scheme(), "https");
        assert!(normalize_url("file:///etc/passwd").is_err());
        assert!(normalize_url("ftp://x/y").is_err());
        assert!(normalize_url("  ").is_err());
        let hint = url_hint("https://calendar.google.com/calendar/ical/me%40x.com/private-abcdef123456/basic.ics");
        assert!(hint == "calendar.google.com/…", "{hint}");
    }

    #[test]
    fn tool_input_is_filled_from_the_schema() {
        let g = json!({ "properties": { "user_google_email": {"type":"string"}, "calendar_id": {"type":"string"}, "time_min": {"type":"string"}, "time_max": {"type":"string"}, "max_results": {"type":"integer"}, "detailed": {"type":"boolean"} }, "required": ["user_google_email"] });
        assert!(build_input(&g, 0, 1000, "").is_err());
        let v = build_input(&g, 0, 86_400_000, "a@b.com").unwrap();
        assert_eq!(v["user_google_email"], "a@b.com");
        assert_eq!(v["time_min"], "1970-01-01T00:00:00Z");
        assert_eq!(v["calendar_id"], "primary");
        let m = json!({ "properties": { "startDateTime": {"type":"string"}, "endDateTime": {"type":"string"} }, "required": ["startDateTime", "endDateTime"] });
        assert!(build_input(&m, 0, 1000, "").is_ok());
        assert_eq!(norm_tool("mcp__microsoft-365__get-calendar-view"), "get_calendar_view");
    }

    #[test]
    fn range_fields_are_matched_by_name_not_by_substring() {
        let schema = json!({ "properties": { "attendees": {"type":"string"}, "sendUpdates": {"type":"string"}, "extendedProperties": {"type":"string"}, "startDateTime": {"type":"string"}, "rangeEnd": {"type":"string"}, "dtstart": {"type":"string"}, "startIndex": {"type":"integer"} } });
        let v = build_input(&schema, 0, 86_400_000, "").unwrap();
        assert_eq!(v["startDateTime"], "1970-01-01T00:00:00Z");
        assert_eq!(v["rangeEnd"], "1970-01-02T00:00:00Z");
        assert_eq!(v["dtstart"], "1970-01-01T00:00:00Z");
        for k in ["attendees", "sendUpdates", "extendedProperties", "startIndex"] {
            assert!(v.get(k).is_none(), "{k}: {v}");
        }
    }

    #[test]
    fn calendar_name_reads_parameters_escapes_and_short_names() {
        assert_eq!(calendar_name("X-WR-CALNAME;VALUE=TEXT:Ekip\\; Plan\\nQ1\r\n").as_deref(), Some("Ekip; Plan Q1"));
        assert_eq!(calendar_name("X-WR-CALNAME:A\r\n").as_deref(), Some("A"));
        assert_eq!(calendar_name("X-WR-CALNAMEX:nope\r\n"), None);
        assert_eq!(calendar_name("x-wr-calname:küçük\r\n").as_deref(), Some("küçük"));
    }

    #[test]
    fn calendar_names_follow_the_shared_name_rule() {
        assert_eq!(calendar_name("X-WR-CALNAME:\u{202E}Ki\u{200B}şisel\r\n").as_deref(), Some("Kişisel"));
        assert_eq!(calendar_name("X-WR-CALNAME:\u{200B}\u{3164}\r\n"), None);
        assert_eq!(clean_calendar_name("İş\ntakvimi").as_deref(), Some("İş takvimi"));
        assert_eq!(clean_calendar_name(&"ş".repeat(80)), Some("ş".repeat(80)));
        assert_eq!(clean_calendar_name(&"ş".repeat(81)), Some(format!("{}…", "ş".repeat(80))));
        // the cut falls inside a joined emoji: its joiner goes too
        let long = format!("{}👩\u{200D}💻", "a".repeat(78));
        assert_eq!(clean_calendar_name(&long), Some(format!("{}👩…", "a".repeat(78))));
    }

    #[test]
    fn errors_carry_stable_codes() {
        for (input, code) in [("", "LINK_EMPTY"), ("ftp://x/y", "LINK_SCHEME"), ("not a url", "LINK_INVALID")] {
            let e = normalize_url(input).unwrap_err();
            assert_eq!(error_code(&e), code, "{input}: {e}");
        }
        assert_eq!(error_code("sign-in needed: token expired"), "SIGN_IN_NEEDED");
        assert_eq!(error_code("something a tool said"), "FAILED");
        assert_eq!(invalid("calendar not found").details.unwrap()["code"], "SOURCE_NOT_FOUND");
        let v = source_view(&Source { last_error: Some("the server answered 500".into()), ..Default::default() });
        assert_eq!(v["lastErrorCode"], "HTTP_ERROR");
        assert!(source_view(&Source::default())["lastErrorCode"].is_null());
    }

    #[test]
    fn webcal_and_https_are_the_same_calendar() {
        let u = normalize_url("https://Calendar.Example.com/private-abc/basic.ics").unwrap();
        assert!(same_link("webcal://calendar.example.com/private-abc/basic.ics", &u));
        assert!(same_link("webcals://calendar.example.com:443/private-abc/basic.ics ", &u));
        assert!(!same_link("https://calendar.example.com/private-xyz/basic.ics", &u));
        assert!(!same_link("not a link", &u));
    }

    #[test]
    fn file_names_and_hashes() {
        assert_eq!(file_stem(" Work.ICS "), "Work");
        assert_eq!(file_stem("plan"), "plan");
        assert_eq!(file_stem(".ics"), "");
        assert_eq!(file_stem("ç.ics"), "ç");
        assert_eq!(content_hash("A\r\nB\r\n"), content_hash("A\nB"));
        assert_ne!(content_hash("A"), content_hash("B"));
    }

    #[test]
    fn event_locks_are_per_event_and_cleaned_up() {
        let a = event_lock("lock-test-a");
        let b = event_lock("lock-test-b");
        assert!(!Arc::ptr_eq(&a, &b));
        assert!(Arc::ptr_eq(&a, &event_lock("lock-test-a")));
        // a second caller waits on "b": its entry stays
        let waiter = event_lock("lock-test-b");
        drop(EventLockCleanup("lock-test-b".into()));
        assert!(event_locks().lock().unwrap().contains_key("lock-test-b"), "a waiter still needs it");
        drop(waiter);
        drop(EventLockCleanup("lock-test-b".into()));
        assert!(!event_locks().lock().unwrap().contains_key("lock-test-b"), "the last holder removes it");
        drop((a, b));
    }

    #[test]
    fn calendar_name_survives_non_ascii_lines() {
        assert_eq!(calendar_name("BEGIN:VCALENDAR\r\nÇalışma takvimi ve toplantılar\r\nX-WR-CALNAME:İş\\, ekip\r\n").as_deref(), Some("İş, ekip"));
        assert_eq!(calendar_name("ÄÄÄÄÄÄÄÄÄÄÄÄÄÄÄÄ"), None);
    }
}
