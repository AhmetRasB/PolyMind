//! `polymind.calendar.*` over the real WebSocket protocol, against a local HTTP server that serves iCalendar feeds:
//! recurrence (RRULE + EXDATE), time zones, all-day events, Meet / Teams / Zoom link detection, the secret link
//! never echoed, SSRF refusals (link-local, redirects into private networks, odd schemes), size limit, .ics import,
//! meeting records made from events, settings and the connectors view.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{MemorySecrets, Router};
use pm_store::SqliteStore;
use pm_types::*;
use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiExtras, UiPermissionGate, UiServer};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMsg;

const SECRET: &str = "SECRET-TOKEN-9f3a1c77d2";
const DAY: i64 = 86_400_000;

/// Minimal HTTP server: path -> (status, extra headers, body).
async fn feed_server(feed: String) -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else { return };
            let feed = feed.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                if path.starts_with("/slow") {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                }
                let (status, headers, body): (&str, String, Vec<u8>) = if path.starts_with("/cal.ics") || path.starts_with("/slow") {
                    ("200 OK", "Content-Type: text/calendar\r\n".into(), feed.into_bytes())
                } else if path.starts_with("/html") {
                    ("200 OK", "Content-Type: text/html\r\n".into(), b"<html>Sign in</html>".to_vec())
                } else if path.starts_with("/redir-private") {
                    ("302 Found", "Location: http://10.255.255.1/cal.ics\r\n".into(), vec![])
                } else if path.starts_with("/redir-meta") {
                    ("302 Found", "Location: http://169.254.169.254/latest/meta-data\r\n".into(), vec![])
                } else if path.starts_with("/redir-ok") {
                    ("302 Found", "Location: /cal.ics\r\n".into(), vec![])
                } else if path.starts_with("/big") {
                    ("200 OK", "Content-Type: text/calendar\r\n".into(), vec![b'A'; 5 * 1024 * 1024 + 10])
                } else {
                    ("404 Not Found", String::new(), b"no".to_vec())
                };
                let head = format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.write_all(&body).await;
                let _ = s.shutdown().await;
            });
        }
    });
    port
}

fn stamp(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).unwrap().format("%Y%m%dT%H%M%SZ").to_string()
}

/// A feed whose dates are relative to now. Returns (ics, d0) where d0 = start of the weekly series.
fn feed() -> (String, i64) {
    let today = chrono::Utc::now().date_naive().and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis();
    let d0 = today + DAY + 9 * 3_600_000;
    let mut s = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Work\r\n");
    // weekly series, one week skipped
    s.push_str(&format!("BEGIN:VEVENT\r\nUID:series@t\r\nDTSTART:{}\r\nDTEND:{}\r\nRRULE:FREQ=WEEKLY\r\nEXDATE:{}\r\nSUMMARY:Team sync\r\nLOCATION:https://meet.google.com/abc-defg-hij\r\nORGANIZER;CN=Ayse:mailto:ayse@example.com\r\nATTENDEE;CN=Can:mailto:can@example.com\r\nEND:VEVENT\r\n", stamp(d0), stamp(d0 + 1_800_000), stamp(d0 + 7 * DAY)));
    // time zone: 10:00 in Istanbul (UTC+3) two days from now
    let d = chrono::DateTime::from_timestamp_millis(today + 2 * DAY).unwrap().format("%Y%m%d").to_string();
    s.push_str(&format!("BEGIN:VEVENT\r\nUID:tz@t\r\nDTSTART;TZID=Europe/Istanbul:{d}T100000\r\nDTEND;TZID=Europe/Istanbul:{d}T110000\r\nSUMMARY:Istanbul call\r\nX-MICROSOFT-SKYPETEAMSMEETINGURL:https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0\r\nEND:VEVENT\r\n"));
    // all day, three days from now
    let (a, b) = (chrono::DateTime::from_timestamp_millis(today + 3 * DAY).unwrap().format("%Y%m%d").to_string(), chrono::DateTime::from_timestamp_millis(today + 4 * DAY).unwrap().format("%Y%m%d").to_string());
    s.push_str(&format!("BEGIN:VEVENT\r\nUID:allday@t\r\nDTSTART;VALUE=DATE:{a}\r\nDTEND;VALUE=DATE:{b}\r\nSUMMARY:Offsite\r\nEND:VEVENT\r\n"));
    // zoom in the description
    s.push_str(&format!("BEGIN:VEVENT\r\nUID:zoom@t\r\nDTSTART:{}\r\nDTEND:{}\r\nSUMMARY:Customer call\r\nDESCRIPTION:Join Zoom Meeting\\nhttps://us02web.zoom.us/j/123456789?pwd=abc\r\nEND:VEVENT\r\n", stamp(today + 5 * DAY + 3_600_000), stamp(today + 5 * DAY + 7_200_000)));
    s.push_str("END:VCALENDAR\r\n");
    (s, d0)
}

struct Harness {
    _server: UiServer,
    url: String,
    token: String,
    port: u16,
    _dir: tempfile::TempDir,
}

async fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open_in_memory().unwrap();
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecrets::new());
    let router = Router::new(store.clone(), secrets.clone(), Arc::new(pm_providers::DefaultProviderFactory), Router::builtin_catalog()).await.unwrap();
    let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
    let cfg = EngineConfig { checkpoints_enabled: false, aliases: Router::default_aliases(), ..Default::default() };
    let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, cfg);
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    let deps = UiDeps { engine, router, store: store.clone(), mcp, gateway: None, tools: Some(tools), gate, hub, extras: UiExtras::default() };
    let server = UiServer::new(deps, UiConfig { token: Some("test-token-0123456789abcdef".into()), tick_interval_ms: 60_000, data_dir: Some(dir.path().to_path_buf()), ..Default::default() });
    let addr = server.start().await.unwrap();
    Harness { url: format!("ws://127.0.0.1:{}/", addr.port()), token: server.token().to_string(), port: addr.port(), _server: server, _dir: dir }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    events: VecDeque<Value>,
    next_id: u64,
}

impl Client {
    async fn open(h: &Harness) -> Client {
        let mut req = h.url.as_str().into_client_request().unwrap();
        req.headers_mut().insert("Origin", format!("http://127.0.0.1:{}", h.port).parse().unwrap());
        let (ws, _) = tokio_tungstenite::connect_async(req).await.expect("ws connect");
        let mut c = Client { ws, events: VecDeque::new(), next_id: 0 };
        let challenge = c.read().await;
        assert_eq!(challenge["event"], "connect.challenge");
        c.request("connect", json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "test", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": h.token } })).await;
        c
    }

    async fn read(&mut self) -> Value {
        loop {
            match tokio::time::timeout(Duration::from_secs(60), self.ws.next()).await.expect("timeout waiting for frame") {
                Some(Ok(WsMsg::Text(t))) => return serde_json::from_str(&t).unwrap(),
                Some(Ok(_)) => continue,
                other => panic!("socket ended: {other:?}"),
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let r = self.request_raw(method, params).await;
        assert_eq!(r["ok"], true, "{method} failed: {r}");
        r["payload"].clone()
    }

    async fn request_raw(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.ws.send(WsMsg::Text(json!({ "type": "req", "id": id, "method": method, "params": params }).to_string().into())).await.unwrap();
        loop {
            let f = self.read().await;
            if f["type"] == "res" && f["id"] == id.as_str() {
                return f;
            }
            if f["type"] == "event" {
                self.events.push_back(f);
            }
        }
    }
}

#[tokio::test]
async fn link_becomes_events_with_recurrence_zones_links_and_never_echoes_the_secret() {
    let (ics, d0) = feed();
    let port = feed_server(ics).await;
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let link = format!("http://127.0.0.1:{port}/cal.ics?token={SECRET}");

    // test first: shows the next events, stores nothing
    let t = c.request("polymind.calendar.sources.test", json!({ "url": link })).await;
    assert_eq!(t["ok"], true);
    assert!(t["count"].as_u64().unwrap() >= 5, "{t}");
    assert_eq!(t["name"], "Work");
    assert_eq!(c.request("polymind.calendar.sources.list", json!({})).await["sources"].as_array().unwrap().len(), 0);

    let added = c.request("polymind.calendar.sources.add", json!({ "url": link })).await;
    let id = added["source"]["id"].as_str().unwrap().to_string();
    assert_eq!(added["source"]["name"], "Work");
    assert_eq!(added["source"]["kind"], "ics-url");
    // adding the same link twice is refused
    assert_eq!(c.request_raw("polymind.calendar.sources.add", json!({ "url": link })).await["ok"], false);

    let ev = c.request("polymind.calendar.events", json!({ "fromMs": d0 - DAY, "toMs": d0 + 30 * DAY })).await;
    let rows = ev["events"].as_array().unwrap();
    let series: Vec<i64> = rows.iter().filter(|e| e["uid"] == "series@t").map(|e| e["startMs"].as_i64().unwrap()).collect();
    assert!(series.contains(&d0) && series.contains(&(d0 + 14 * DAY)), "{series:?}");
    assert!(!series.contains(&(d0 + 7 * DAY)), "EXDATE must remove one occurrence: {series:?}");
    let tz = rows.iter().find(|e| e["uid"] == "tz@t").unwrap();
    assert_eq!(tz["provider"], "teams");
    assert_eq!((tz["startMs"].as_i64().unwrap() - 7 * 3_600_000) % DAY, 0, "10:00 Istanbul is 07:00 UTC");
    assert_eq!(tz["endMs"].as_i64().unwrap() - tz["startMs"].as_i64().unwrap(), 3_600_000);
    let all = rows.iter().find(|e| e["uid"] == "allday@t").unwrap();
    assert_eq!(all["allDay"], true);
    assert!(all["startDate"].as_str().unwrap().len() == 10);
    assert_eq!(rows.iter().find(|e| e["uid"] == "zoom@t").unwrap()["provider"], "zoom");
    let first = rows.iter().find(|e| e["uid"] == "series@t").unwrap();
    assert_eq!(first["provider"], "meet");
    assert_eq!(first["attendees"].as_array().unwrap().len(), 1);
    assert_eq!(first["sourceName"], "Work");

    // the secret never comes back, in any answer
    let all_answers = format!("{added}{}{}{}", c.request("polymind.calendar.sources.list", json!({})).await, ev, c.request("polymind.calendar.settings.get", json!({})).await);
    assert!(!all_answers.contains(SECRET) && !all_answers.contains("cal.ics"), "the link leaked");
    assert_eq!(added["source"]["urlHint"], "127.0.0.1/…");

    // a pushed event tells open pages to reload
    c.request("polymind.calendar.sources.refresh", json!({ "id": id })).await;
    assert!(c.events.iter().any(|e| e["event"] == "polymind.calendar.updated"));

    // rename + disable hides its events
    let u = c.request("polymind.calendar.sources.update", json!({ "id": id, "name": "Team", "enabled": false })).await;
    assert_eq!(u["source"]["name"], "Team");
    assert_eq!(c.request("polymind.calendar.events", json!({ "fromMs": d0 - DAY, "toMs": d0 + 30 * DAY })).await["events"].as_array().unwrap().len(), 0);
    c.request("polymind.calendar.sources.update", json!({ "id": id, "enabled": true })).await;

    // remove
    c.request("polymind.calendar.sources.remove", json!({ "id": id })).await;
    assert_eq!(c.request("polymind.calendar.events", json!({ "fromMs": d0 - DAY, "toMs": d0 + 30 * DAY })).await["events"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn meeting_record_from_an_event_is_linked_once() {
    let (ics, d0) = feed();
    let port = feed_server(ics).await;
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.request("polymind.calendar.sources.add", json!({ "url": format!("http://127.0.0.1:{port}/cal.ics") })).await;
    let ev = c.request("polymind.calendar.events", json!({ "fromMs": d0 - DAY, "toMs": d0 + 2 * DAY })).await;
    let e = ev["events"].as_array().unwrap().iter().find(|e| e["uid"] == "series@t").unwrap().clone();
    assert_eq!(e["meetingId"], Value::Null);
    let r = c.request("polymind.calendar.createMeeting", json!({ "eventId": e["id"] })).await;
    assert_eq!(r["existing"], false);
    let m = &r["meeting"];
    assert_eq!(m["title"], "Team sync");
    assert_eq!(m["date"], d0);
    assert_eq!(m["participants"], json!(["Ayse", "Can"]));
    assert!(m["notes"].as_str().unwrap().contains("https://meet.google.com/abc-defg-hij"));
    assert!(m["notes"].as_str().unwrap().starts_with("Join: "), "{m}");
    // again: the same record comes back, no duplicate
    let r2 = c.request("polymind.calendar.createMeeting", json!({ "eventId": e["id"] })).await;
    assert_eq!(r2["existing"], true);
    assert_eq!(r2["meeting"]["id"], m["id"]);
    assert_eq!(c.request("polymind.meetings.list", json!({})).await["meetings"].as_array().unwrap().len(), 1);
    // the event now points at its record
    let ev = c.request("polymind.calendar.events", json!({ "fromMs": d0 - DAY, "toMs": d0 + 2 * DAY })).await;
    assert_eq!(ev["events"][0]["meetingId"], m["id"]);
    // unknown event, with a code the page can translate
    let r = c.request_raw("polymind.calendar.createMeeting", json!({ "eventId": "nope" })).await;
    assert_eq!(r["error"]["details"]["code"], "EVENT_NOT_FOUND", "{r}");
    // labels follow the page language
    let wide = c.request("polymind.calendar.events", json!({ "fromMs": d0 - DAY, "toMs": d0 + 10 * DAY })).await;
    let z = wide["events"].as_array().unwrap().iter().find(|e| e["uid"] == "zoom@t").unwrap().clone();
    let r = c.request("polymind.calendar.createMeeting", json!({ "eventId": z["id"], "language": "tr" })).await;
    assert!(r["meeting"]["notes"].as_str().unwrap().starts_with("Katıl: https://us02web.zoom.us/"), "{r}");
}

#[tokio::test]
async fn many_clicks_from_many_windows_make_one_meeting() {
    let (ics, d0) = feed();
    let port = feed_server(ics).await;
    let h = harness().await;
    let mut c = Client::open(&h).await;
    c.request("polymind.calendar.sources.add", json!({ "url": format!("http://127.0.0.1:{port}/cal.ics") })).await;
    let ev = c.request("polymind.calendar.events", json!({ "fromMs": d0 - DAY, "toMs": d0 + 10 * DAY })).await;
    let rows = ev["events"].as_array().unwrap();
    let a = rows.iter().find(|e| e["uid"] == "series@t").unwrap()["id"].clone();
    let b = rows.iter().find(|e| e["uid"] == "zoom@t").unwrap()["id"].clone();
    let mut tasks = Vec::new();
    for i in 0..6 {
        let id = if i % 2 == 0 { a.clone() } else { b.clone() };
        let mut w = Client::open(&h).await;
        tasks.push(tokio::spawn(async move { w.request("polymind.calendar.createMeeting", json!({ "eventId": id })).await }));
    }
    let mut ids = std::collections::HashSet::new();
    for t in tasks {
        ids.insert(t.await.unwrap()["meeting"]["id"].as_str().unwrap().to_string());
    }
    assert_eq!(ids.len(), 2, "one meeting per event: {ids:?}");
    assert_eq!(c.request("polymind.meetings.list", json!({})).await["meetings"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn private_networks_odd_schemes_html_and_big_files_are_refused() {
    let (ics, _) = feed();
    let port = feed_server(ics).await;
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let base = format!("http://127.0.0.1:{port}");
    for (url, why) in [
        ("http://169.254.169.254/latest/meta-data".to_string(), "metadata address"),
        ("http://[fe80::1]/cal.ics".to_string(), "link-local v6"),
        ("http://0.0.0.0/cal.ics".to_string(), "unspecified"),
        ("file:///etc/passwd".to_string(), "file scheme"),
        ("ftp://example.com/a.ics".to_string(), "ftp"),
        ("not a url".to_string(), "garbage"),
        (format!("{base}/redir-private"), "redirect into the LAN"),
        (format!("{base}/redir-meta"), "redirect to the metadata address"),
        (format!("{base}/html"), "not a calendar"),
        (format!("{base}/big"), "over 5 MB"),
        (format!("{base}/missing"), "404"),
    ] {
        let t = c.request("polymind.calendar.sources.test", json!({ "url": url })).await;
        assert_eq!(t["ok"], false, "{why} should be refused: {t}");
        assert!(!t["error"].as_str().unwrap_or("").is_empty(), "{why}");
        // every refusal has a stable code the page can translate
        let code = t["errorCode"].as_str().unwrap_or("");
        assert!(!code.is_empty() && code != "FAILED", "{why}: {t}");
        let a = c.request_raw("polymind.calendar.sources.add", json!({ "url": url })).await;
        assert_eq!(a["ok"], false, "{why}");
        assert_eq!(a["error"]["details"]["code"], code, "{why}: {a}");
        // errors never repeat the link
        assert!(!a.to_string().contains("meta-data") && !a.to_string().contains(&format!("{port}")), "{why}: {a}");
    }
    // a redirect that stays on the same typed host works
    assert_eq!(c.request("polymind.calendar.sources.test", json!({ "url": format!("{base}/redir-ok") })).await["ok"], true);
    assert_eq!(c.request("polymind.calendar.sources.list", json!({})).await["sources"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn ics_file_import_settings_and_connectors() {
    let (ics, d0) = feed();
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let r = c.request("polymind.calendar.import", json!({ "text": ics, "name": "Invite.ics" })).await;
    assert_eq!(r["source"]["kind"], "ics-file");
    assert!(r["count"].as_u64().unwrap() >= 4);
    let ev = c.request("polymind.calendar.events", json!({ "fromMs": d0 - DAY, "toMs": d0 + 7 * DAY })).await;
    assert!(ev["events"].as_array().unwrap().iter().any(|e| e["provider"] == "zoom"));
    assert_eq!(c.request_raw("polymind.calendar.import", json!({ "text": "hello" })).await["ok"], false);
    // the calendar's own name wins over the file name the page sends
    assert_eq!(r["source"]["name"], "Work");
    // the same file again (other line endings) is refused instead of listing every event twice
    let again = c.request_raw("polymind.calendar.import", json!({ "text": ics.replace("\r\n", "\n"), "name": "Invite.ics" })).await;
    assert_eq!(again["error"]["details"]["code"], "ALREADY_ADDED", "{again}");
    // a calendar with no events in the window is not imported as an empty source
    let empty = c.request_raw("polymind.calendar.import", json!({ "text": "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n", "name": "empty.ics" })).await;
    assert_eq!(empty["error"]["details"]["code"], "NO_EVENTS", "{empty}");
    // without a calendar name, the file name loses its extension
    let unnamed = ics.lines().filter(|l| !l.starts_with("X-WR-CALNAME")).collect::<Vec<_>>().join("\r\n");
    let r2 = c.request("polymind.calendar.import", json!({ "text": unnamed, "name": "Team plan.ics" })).await;
    assert_eq!(r2["source"]["name"], "Team plan");
    assert_eq!(c.request("polymind.calendar.sources.list", json!({})).await["sources"].as_array().unwrap().len(), 2);
    // a limit below the number of events says so
    let capped = c.request("polymind.calendar.events", json!({ "fromMs": d0 - DAY, "toMs": d0 + 30 * DAY, "limit": 1 })).await;
    assert_eq!(capped["events"].as_array().unwrap().len(), 1);
    assert_eq!(capped["truncated"], true, "{capped}");
    assert!(capped["total"].as_u64().unwrap() > 1);
    assert_eq!(ev["truncated"], false);

    // settings: defaults, clamps, validation
    let s = c.request("polymind.calendar.settings.get", json!({})).await;
    assert_eq!((s["intervalMinutes"].clone(), s["notify"].clone(), s["leadMinutes"].clone()), (json!(10), json!(true), json!(5)));
    let s = c.request("polymind.calendar.settings.set", json!({ "intervalMinutes": 1, "notify": false, "leadMinutes": 900, "googleEmail": "me@example.com" })).await;
    assert_eq!((s["intervalMinutes"].clone(), s["notify"].clone(), s["leadMinutes"].clone()), (json!(5), json!(false), json!(60)));
    assert_eq!(c.request_raw("polymind.calendar.settings.set", json!({ "googleEmail": "not an email" })).await["ok"], false);

    // connectors: honest about what is missing
    let l = c.request("polymind.calendar.sources.list", json!({})).await;
    let conns = l["connectors"].as_array().unwrap();
    assert_eq!(conns.len(), 2);
    assert!(conns.iter().all(|k| k["state"] == "notInstalled" && k["installed"] == false));
    assert_eq!(conns[0]["catalogId"], "google-workspace");
    assert_eq!(conns[1]["catalogId"], "microsoft-365");
    // switching a connector on whose server is missing reports the reason on the connector
    c.request("polymind.calendar.settings.set", json!({ "useMicrosoftMcp": true })).await;
    let l = c.request("polymind.calendar.sources.list", json!({})).await;
    assert_eq!(l["connectors"][1]["lastOk"], false);
    assert!(l["connectors"][1]["lastError"].as_str().unwrap().contains("not installed"));
    assert_eq!(l["connectors"][1]["lastErrorCode"], "CONNECTOR_NOT_INSTALLED");
}

#[tokio::test]
async fn a_slow_refresh_keeps_a_rename_made_meanwhile_and_never_brings_back_a_removed_calendar() {
    let (ics, _) = feed();
    let port = feed_server(ics).await;
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let mut c2 = Client::open(&h).await;
    let added = c.request("polymind.calendar.sources.add", json!({ "url": format!("http://127.0.0.1:{port}/slow.ics") })).await;
    let id = added["source"]["id"].as_str().unwrap().to_string();

    // renamed and switched off while the refresh is downloading: both survive the refresh
    let (r, _) = tokio::join!(c2.request("polymind.calendar.sources.refresh", json!({ "id": id })), async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        c.request("polymind.calendar.sources.update", json!({ "id": id, "name": "Renamed", "enabled": false })).await
    });
    assert_eq!(r["results"][0]["ok"], true, "{r}");
    let s = &c.request("polymind.calendar.sources.list", json!({})).await["sources"][0];
    assert_eq!((s["name"].clone(), s["enabled"].clone(), s["lastOk"].clone()), (json!("Renamed"), json!(false), json!(true)), "{s}");

    // removed while the refresh is downloading: it stays removed, and its events are gone
    let (_, _) = tokio::join!(c2.request("polymind.calendar.sources.refresh", json!({ "id": id })), async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        c.request("polymind.calendar.sources.remove", json!({ "id": id })).await
    });
    assert_eq!(c.request("polymind.calendar.sources.list", json!({})).await["sources"].as_array().unwrap().len(), 0);
    let u = c.request_raw("polymind.calendar.sources.update", json!({ "id": id, "enabled": true })).await;
    assert_eq!(u["error"]["details"]["code"], "SOURCE_NOT_FOUND", "{u}");
}

/// S2-205: names typed, sent by a feed or taken from a file go through the shared name rule.
#[tokio::test]
async fn calendar_names_lose_hidden_characters_and_are_never_empty() {
    let (ics, _) = feed();
    let port = feed_server(ics.replace("X-WR-CALNAME:Work", "X-WR-CALNAME:\u{202E}Wo\u{200B}rk")).await;
    let h = harness().await;
    let mut c = Client::open(&h).await;
    let link = |q: &str| format!("http://127.0.0.1:{port}/cal.ics?{q}");
    assert_eq!(c.request("polymind.calendar.sources.test", json!({ "url": link("a") })).await["name"], "Work");
    let added = c.request("polymind.calendar.sources.add", json!({ "url": link("a") })).await;
    assert_eq!(added["source"]["name"], "Work");
    let typed = c.request("polymind.calendar.sources.add", json!({ "url": link("b"), "name": "Ki\u{2066}şisel" })).await;
    assert_eq!(typed["source"]["name"], "Kişisel");

    // nothing to see: refused, and the old name stays
    let r = c.request_raw("polymind.calendar.sources.add", json!({ "url": link("c"), "name": "\u{200B}" })).await;
    assert_eq!(r["error"]["details"]["code"], "name_invisible", "{r}");
    let id = &added["source"]["id"];
    let r = c.request_raw("polymind.calendar.sources.update", json!({ "id": id, "name": "\u{3164}\u{200B}" })).await;
    assert_eq!(r["error"]["details"]["code"], "name_invisible", "{r}");
    let u = c.request("polymind.calendar.sources.update", json!({ "id": id, "name": "Ekip\u{202E} takvimi" })).await;
    assert_eq!(u["source"]["name"], "Ekip takvimi");
    let list = c.request("polymind.calendar.sources.list", json!({})).await;
    let mut names: Vec<&str> = list["sources"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["Ekip takvimi", "Kişisel"]);

    // a file: its own name has nothing to see, so the file name is used; without that, the default
    let hidden = ics.replace("X-WR-CALNAME:Work", "X-WR-CALNAME:\u{200B}");
    let r = c.request("polymind.calendar.import", json!({ "text": hidden, "name": "Pl\u{200B}an.ics" })).await;
    assert_eq!(r["source"]["name"], "Plan");
    let other = hidden.replace("SUMMARY:Team sync", "SUMMARY:Other");
    let r = c.request("polymind.calendar.import", json!({ "text": other, "name": "\u{200B}.ics", "language": "en" })).await;
    assert_eq!(r["source"]["name"], "Imported calendar");
}
