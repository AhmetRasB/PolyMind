//! Polymind "automation" screens: RPC adapter between the OpenClaw-protocol UI (`cron.*`) and the Polymind scheduler
//! (`pm-gateway`: persistence, schedule maths, headless runs, run history).
//!
//! A cron job in the UI is one [`Automation`] of the gateway. What the gateway record cannot hold (description,
//! created / updated times, a few payload settings) lives in a small side record in the key-value store.
//! Supported: cron expressions, every N minutes, one-shot at a time; agent prompts (agent, model, project folder,
//! permissions); delivery to a new session, an existing session, a channel or a webhook. Event, on-exit, stream,
//! command and script jobs are not part of Polymind and are refused with a clear message.
//!
//! `polymind.automation.board` feeds the Workboard page from the same data (scheduled / running / done / failed).
//! `polymind.automation.preview` validates a schedule and returns its next run times.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, TimeZone, Utc};
use pm_gateway::{FolderState, Gateway};
use pm_types::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::convert::{convert_message, parse_target, target_to_string, ConvertOpts};
use crate::ctx::UiCtx;
use crate::wire::{p_str, p_u64, RpcError, RpcResult};

/// Methods this module answers (advertised in the hello frame).
pub const METHODS: &[&str] = &[
    "cron.list",
    "cron.get",
    "cron.status",
    "cron.add",
    "cron.update",
    "cron.remove",
    "cron.run",
    "cron.runs",
    "cron.history",
    "cron.listSuspended",
    "cron.acknowledgeFailure",
    "polymind.automation.board",
    "polymind.automation.preview",
];

const META_PREFIX: &str = "ui/cron-meta/";
/// How many upcoming run times the preview returns.
const PREVIEW_COUNT: usize = 5;
/// Size limits (characters) of what the user types.
const MAX_NAME: usize = 200;
const MAX_DESCRIPTION: usize = 2_000;
const MAX_PROMPT: usize = 200_000;
const MAX_CRON_EXPR: usize = 200;
const MAX_ZONE: usize = 64;
const MAX_THINKING: usize = 64;
/// Longest interval between two runs: ten years.
const MAX_INTERVAL_MINUTES: u32 = 3650 * 24 * 60;
/// Longest stored time limit of a run: 30 days.
const MAX_TIMEOUT_SECONDS: f64 = 2_592_000.0;

/// Held while an automation is added, changed or removed. Each change reads the stored automation and its side record,
/// then writes both: without the lock two windows saving at once overwrite each other, and both pass the revision check.
static WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Names of automations deleted while they may still be running, by id: the Background runs list keeps showing the name
/// until the run ended.
static REMOVED_NAMES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

/// The name an automation had when it was deleted, while its last run is still ending.
pub(super) fn removed_name(id: &str) -> Option<String> {
    REMOVED_NAMES.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
}

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    if !METHODS.contains(&method) {
        return None;
    }
    if let Some(gw) = ctx.deps.gateway.clone() {
        watch_changes(ctx, gw);
    }
    let r = match method {
        "cron.list" => list(ctx, p).await,
        "cron.get" => get(ctx, p).await,
        "cron.status" => status(ctx).await,
        "cron.add" => add(ctx, p).await,
        "cron.update" => update(ctx, p).await,
        "cron.remove" => remove(ctx, p).await,
        "cron.run" => run(ctx, p).await,
        "cron.runs" => runs(ctx, p).await,
        "cron.history" => history(ctx, p).await,
        // Polymind has no sign-in reset that pauses automations, so nothing is ever suspended.
        "cron.listSuspended" => Ok(json!({ "jobs": [] })),
        "cron.acknowledgeFailure" => acknowledge_failure(ctx, p).await,
        "polymind.automation.board" => board(ctx).await,
        "polymind.automation.preview" => preview(p),
        _ => return None,
    };
    // Messages the user reads (errors, the preview's schedule error) follow the UI language.
    if !crate::translate::prefers_turkish(ctx) {
        return Some(r);
    }
    Some(match r {
        Err(mut e) => {
            e.message = tr_message(&e.message);
            Err(e)
        }
        Ok(mut v) if method == "polymind.automation.preview" => {
            if let Some(s) = v.get("error").and_then(Value::as_str).map(tr_message) {
                v["error"] = json!(s);
            }
            Ok(v)
        }
        ok => ok,
    })
}

// ------------------------------------------------------------------ Turkish messages

/// English message -> Turkish. `{}` stands for the one variable part (a name, a time, an id ...).
const TR_MESSAGES: &[(&str, &str)] = &[
    ("Automations are not available: the scheduler is not running in this build.", "Otomasyonlar kullanılamıyor: zamanlayıcı bu sürümde çalışmıyor."),
    ("a cron expression is required", "Bir cron ifadesi gerekli."),
    ("the interval must be at least 1 minute", "Aralık en az 1 dakika olmalı."),
    ("interval must be at least 1 minute", "Aralık en az 1 dakika olmalı."),
    ("'{}' is not a valid date and time", "'{}' geçerli bir tarih ve saat değil."),
    ("'{}' schedules are not supported in Polymind; use a cron expression, an interval or a single time", "'{}' zamanlamaları Polymind'da desteklenmiyor; bir cron ifadesi, bir aralık ya da tek bir zaman kullanın."),
    ("unknown schedule kind '{}'", "Bilinmeyen zamanlama türü: '{}'."),
    ("invalid cron expression {}", "Geçersiz cron ifadesi: {}"),
    ("'{}' is not a valid cron expression: use five fields (minute hour day month weekday), such as 0 9 * * 1-5", "'{}' geçerli bir cron ifadesi değil: beş alan kullanın (dakika saat gün ay haftanın günü), örneğin 0 9 * * 1-5."),
    ("'{}' never runs: no date matches it", "'{}' hiç çalışmaz: ona uyan bir tarih yok."),
    ("'{}' runs more than once a minute; the shortest schedule is once a minute", "'{}' dakikada birden çok çalışır; en sık zamanlama dakikada bir kezdir."),
    ("the interval must be a whole number of minutes", "Aralık tam dakika olmalı (örneğin 2 dakika ya da 1,5 saat)."),
    ("active hours must look like 09:00 to 18:00", "Etkin saatler 09:00 - 18:00 biçiminde olmalı."),
    ("the project folder must be an absolute path", "Proje klasörü tam (mutlak) bir yol olmalı."),
    ("the whole disk cannot be the project folder; choose a folder in it", "Diskin tamamı proje klasörü olamaz; içinden bir klasör seçin."),
    ("this folder is too broad for the project folder; choose a folder in it", "Bu klasör proje klasörü olamayacak kadar geniş; içinden bir klasör seçin."),
    ("the project folder '{}' did not answer in time", "'{}' proje klasörü zamanında yanıt vermedi."),
    ("the permissions are not valid", "İzinler geçerli değil."),
    ("an automation cannot be given the permission '{}'", "Bir otomasyona '{}' izni verilemez."),
    ("the permission name is not valid", "İzin adı geçerli değil."),
    ("unknown wake mode '{}'", "Bilinmeyen uyandırma biçimi: '{}'."),
    ("unknown run mode '{}'", "Bilinmeyen çalıştırma biçimi: '{}'."),
    ("the description must not contain invisible or text-direction characters", "Açıklama görünmeyen karakter ya da yazı yönü karakteri içermemeli."),
    ("the webhook address has a hidden part; type the whole address again", "Webhook adresinin bir bölümü gizli; adresin tamamını yeniden yazın."),
    ("the project folder '{}' does not exist", "'{}' proje klasörü bulunamadı."),
    ("id required", "Kimlik gerekli."),
    ("cron job not found: {}", "Otomasyon bulunamadı: {}"),
    ("choose the chat this automation should continue", "Bu otomasyonun devam edeceği sohbeti seçin."),
    ("unknown session target '{}'", "Bilinmeyen oturum hedefi: '{}'."),
    ("a webhook address is required", "Bir webhook adresi gerekli."),
    ("the webhook address must start with http:// or https://", "Webhook adresi http:// veya https:// ile başlamalı."),
    ("the webhook address must name a host", "Webhook adresi bir sunucu adı içermeli."),
    ("the webhook address must not contain invisible or text-direction characters", "Webhook adresi görünmeyen karakter ya da yazı yönü karakteri içermemeli."),
    ("the webhook address must not contain a user name or password", "Webhook adresi kullanıcı adı ya da parola içermemeli."),
    ("the webhook address must be on the public internet, not this computer or a private network", "Webhook adresi bu bilgisayarda ya da özel bir ağda değil, genel internette olmalı."),
    // delivery errors of a run (pm-gateway outbound.rs)
    ("the webhook address is on this computer or a private network", "Webhook adresi bu bilgisayarda ya da özel bir ağda."),
    ("the webhook address is not a valid URL", "Webhook adresi geçerli bir adres değil."),
    ("the webhook address has no host", "Webhook adresinde sunucu adı yok."),
    ("the delivery setting is not valid", "Teslim ayarı geçerli değil."),
    ("unknown delivery mode '{}'", "Bilinmeyen teslim biçimi: '{}'."),
    ("the channel '{}' no longer exists; choose another one", "'{}' kanalı artık yok; başka bir kanal seçin."),
    ("no {} channel is set up yet; add one on the Channels page", "Henüz bir {} kanalı kurulmadı; Kanallar sayfasından ekleyin."),
    ("unknown channel '{}'", "Bilinmeyen kanal: '{}'."),
    ("'{}' jobs are not supported in Polymind; use an agent prompt", "'{}' işleri Polymind'da desteklenmiyor; bir ajan istemi kullanın."),
    ("the prompt is required", "İstem gerekli."),
    ("'{}' is not a model (use provider/model, polymind/free or polymind/auto)", "'{}' bir model değil (sağlayıcı/model, polymind/free ya da polymind/auto kullanın)."),
    ("that model is not known to Polymind; pick one from the list", "Bu model Polymind'da tanımlı değil; listeden bir model seçin."),
    ("a name or a prompt is required", "Bir ad ya da istem gerekli."),
    ("trigger scripts are not supported in Polymind", "Tetikleyici betikler Polymind'da desteklenmiyor."),
    ("patch required", "Değişiklik bilgisi gerekli."),
    ("this automation was changed elsewhere; reload it and try again", "Bu otomasyon başka bir yerde değiştirildi; yeniden yükleyip tekrar deneyin."),
    ("a name is required", "Bir ad gerekli."),
    ("that agent does not exist", "Bu ajan yok."),
    ("automation is already running", "Otomasyon zaten çalışıyor."),
    ("active hours follow this computer's time zone (UTC{}); leave the time zone empty", "Etkin saatler bu bilgisayarın saat dilimine (UTC{}) göre çalışır; saat dilimini boş bırakın."),
    ("the schedule runs in this computer's time zone (UTC{}); leave the time zone empty", "Zamanlama bu bilgisayarın saat diliminde (UTC{}) çalışır; saat dilimini boş bırakın."),
    ("this one-time automation already ran; pick a new time to run it again", "Bu tek seferlik otomasyon zaten çalıştı; yeniden çalıştırmak için yeni bir zaman seçin."),
    ("the name must be at most {} characters", "Ad en fazla {} karakter olabilir."),
    ("the name must not contain line breaks", "Ad satır sonu içermemeli."),
    ("the name must not contain invisible or text-direction characters", "Ad görünmeyen karakter ya da yazı yönü karakteri içermemeli."),
    ("the cron expression must be at most {} characters", "Cron ifadesi en fazla {} karakter olabilir."),
    ("the interval must be at most {} days", "Aralık en fazla {} gün olabilir."),
    ("there is no time zone named '{}'", "'{}' adında bir saat dilimi yok."),
    ("the time zone is not valid", "Saat dilimi geçerli değil."),
    ("the thinking level is not valid", "Düşünme düzeyi geçerli değil."),
    ("the time limit must be a number of seconds from 0 to {}", "Süre sınırı 0 ile {} saniye arasında bir sayı olmalı."),
    ("{} must be text", "{} metin olmalı."),
    ("{} must be true or false", "{} true ya da false olmalı."),
    ("the description must be at most {} characters", "Açıklama en fazla {} karakter olabilir."),
    ("the prompt must be at most {} characters", "İstem en fazla {} karakter olabilir."),
];

fn tr_message(msg: &str) -> String {
    tr_lookup(TR_MESSAGES, msg).unwrap_or_else(|| msg.to_string())
}

/// Shared by the Channels screen: finds `msg` in a table of `{}` patterns and returns the Turkish form.
pub(crate) fn tr_lookup(table: &[(&str, &str)], msg: &str) -> Option<String> {
    for (en, tr) in table {
        match en.split_once("{}") {
            None if *en == msg => return Some(tr.to_string()),
            None => {}
            Some((pre, post)) if msg.len() >= pre.len() + post.len() && msg.starts_with(pre) && msg.ends_with(post) => {
                let mid = &msg[pre.len()..msg.len() - post.len()];
                return Some(tr.replacen("{}", mid, 1));
            }
            Some(_) => {}
        }
    }
    None
}

// ------------------------------------------------------------------ side record

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    #[serde(default)]
    description: String,
    #[serde(default)]
    created_at_ms: i64,
    #[serde(default)]
    updated_at_ms: i64,
    #[serde(default)]
    delete_after_run: Option<bool>,
    /// The payload was entered as a "system event" text (it still runs as a prompt).
    #[serde(default)]
    system_event: bool,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    timeout_seconds: Option<f64>,
    #[serde(default)]
    light_context: Option<bool>,
    #[serde(default)]
    include_reasoning: Option<bool>,
    #[serde(default)]
    skip_if_scratch_empty: Option<bool>,
    #[serde(default)]
    active_hours_timezone: Option<String>,
}

async fn load_meta(ctx: &UiCtx, id: &str) -> Meta {
    ctx.deps
        .store
        .kv_get(&format!("{META_PREFIX}{id}"))
        .await
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

async fn save_meta(ctx: &UiCtx, id: &str, m: &Meta) -> Result<(), RpcError> {
    ctx.deps.store.kv_set(&format!("{META_PREFIX}{id}"), &serde_json::to_value(m)?).await?;
    Ok(())
}

async fn load_all_meta(ctx: &UiCtx) -> HashMap<String, Meta> {
    ctx.deps
        .store
        .kv_list(META_PREFIX)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(META_PREFIX)?.to_string(), serde_json::from_value(v).ok()?)))
        .collect()
}

fn gateway(ctx: &UiCtx) -> Result<Arc<Gateway>, RpcError> {
    ctx.deps.gateway.clone().ok_or_else(|| RpcError::unavailable("Automations are not available: the scheduler is not running in this build."))
}

// ------------------------------------------------------------------ pure conversions

/// Webhook-triggered automations (made on the Channels page) have no place on the schedule list.
fn is_scheduled(a: &Automation) -> bool {
    !matches!(a.schedule, Schedule::Webhook)
}

fn iso(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms).single().map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)).unwrap_or_default()
}

/// The UI sends an ISO timestamp; a bare local date-time ("2026-12-24T09:00") is read as local time.
pub(crate) fn parse_at(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.timestamp_millis());
    }
    for f in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(n) = chrono::NaiveDateTime::parse_from_str(s, f) {
            return local_wall_ms(&Local, n);
        }
    }
    None
}

/// A wall-clock time in `tz` -> unix ms. A time repeated by the autumn clock change is read as its first
/// occurrence; a time skipped by the spring change (02:30 on that night) moves one hour forward, like a clock would.
fn local_wall_ms<T: TimeZone>(tz: &T, n: chrono::NaiveDateTime) -> Option<i64> {
    tz.from_local_datetime(&n)
        .earliest()
        .or_else(|| tz.from_local_datetime(&(n + chrono::Duration::hours(1))).earliest())
        .map(|d| d.timestamp_millis())
}

/// This computer's UTC offset right now, as "+03:00".
fn local_offset() -> String {
    Local::now().format("%:z").to_string()
}

/// Is `tz` this computer's own time zone? The scheduler works in local time, so another zone cannot be honoured.
/// Empty, "local" and "user" mean the computer's zone; a named zone counts when its UTC offset matches the
/// computer's on every day of the coming year (so "Europe/Istanbul" on a computer in Istanbul is fine).
fn is_local_zone(tz: &str) -> bool {
    let tz = tz.trim();
    if tz.is_empty() || tz.eq_ignore_ascii_case("local") || tz.eq_ignore_ascii_case("user") {
        return true;
    }
    let today = Local::now().date_naive();
    (0..=366u64).all(|d| {
        let Some(day) = today.checked_add_days(chrono::Days::new(d)) else { return true };
        let noon = day.format("%Y-%m-%dT12:00:00").to_string();
        pm_calendar::wall_time_ms(&noon, Some(tz)) == pm_calendar::wall_time_ms(&noon, None)
    })
}

/// Does `tz` look like a time zone name ("Europe/Istanbul", "Turkey Standard Time", "Etc/GMT+12")?
fn zone_name_ok(tz: &str) -> bool {
    tz.chars().count() <= MAX_ZONE && !tz.contains("..") && tz.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '+' | '-' | '/' | '.' | ':' | '(' | ')'))
}

/// The time zone under `key`: text that names a real zone, or empty (this computer's).
fn zone_param<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    let tz = match v.get(key) {
        None | Some(Value::Null) => return Ok(""),
        Some(Value::String(s)) => s.trim(),
        Some(_) => return Err("the time zone is not valid".into()),
    };
    if !zone_name_ok(tz) {
        return Err("the time zone is not valid".into());
    }
    let named = !(tz.is_empty() || tz.eq_ignore_ascii_case("local") || tz.eq_ignore_ascii_case("user"));
    if named && !pm_calendar::is_known_zone(tz) {
        return Err(format!("there is no time zone named '{tz}'"));
    }
    Ok(tz)
}

/// `tz` of a schedule or of the active hours: empty or this computer's own zone. `foreign` is the refusal of another one.
fn check_zone(v: &Value, key: &str, foreign: &str) -> Result<(), String> {
    let tz = zone_param(v, key)?;
    if !is_local_zone(tz) {
        return Err(format!("{foreign} (UTC{}); leave the time zone empty", local_offset()));
    }
    Ok(())
}

pub(crate) fn schedule_from_json(v: &Value) -> Result<Schedule, String> {
    let kind = v.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    // an interval does not depend on the zone, but a wrong one is a mistake whatever the kind of schedule
    zone_param(v, "tz")?;
    let s = match kind {
        "cron" => {
            let expr = v.get("expr").and_then(|e| e.as_str()).unwrap_or("").trim();
            if expr.is_empty() {
                return Err("a cron expression is required".into());
            }
            if expr.chars().count() > MAX_CRON_EXPR {
                return Err(format!("the cron expression must be at most {MAX_CRON_EXPR} characters"));
            }
            check_zone(v, "tz", "the schedule runs in this computer's time zone")?;
            let s = Schedule::Cron { expr: expr.to_string() };
            // The parser's own text ("Component error: Number out of bounds") means nothing to the user and has no
            // translation: say what a cron expression looks like instead.
            match pm_gateway::validate_schedule(&s) {
                Err(e) if e.contains("more than once a minute") => return Err(e),
                // The parser also takes a sixth field (seconds first), which shifts every other field by one: a value
                // the page never explains. Only five fields, or a nickname such as @daily.
                Ok(()) if expr.starts_with('@') || expr.split_whitespace().count() == 5 => {}
                _ => {
                    return Err(format!("'{expr}' is not a valid cron expression: use five fields (minute hour day month weekday), such as 0 9 * * 1-5"))
                }
            }
            // A valid expression that matches no date (30 February) would be saved as "on" and never run.
            if pm_gateway::compute_next(&s, now_ms(), None).is_none() {
                return Err(format!("'{expr}' never runs: no date matches it"));
            }
            s
        }
        "every" => {
            let ms = v.get("everyMs").and_then(|e| e.as_f64()).unwrap_or(0.0);
            if ms < 60_000.0 {
                return Err("the interval must be at least 1 minute".into());
            }
            // The scheduler counts whole minutes. 1.5 minutes used to be rounded to 2 without a word: refuse it.
            let minutes = ms / 60_000.0;
            if minutes.fract().abs() > 1e-9 {
                return Err("the interval must be a whole number of minutes".into());
            }
            if minutes > f64::from(MAX_INTERVAL_MINUTES) {
                return Err(format!("the interval must be at most {} days", MAX_INTERVAL_MINUTES / (24 * 60)));
            }
            Schedule::Every { minutes: minutes.round() as u32 }
        }
        "at" => {
            let at = v.get("at").and_then(|e| e.as_str()).unwrap_or("");
            // a time without an offset is read in this computer's zone
            if DateTime::parse_from_rfc3339(at.trim()).is_err() {
                check_zone(v, "tz", "the schedule runs in this computer's time zone")?;
            }
            Schedule::At { at_ms: parse_at(at).ok_or_else(|| format!("'{at}' is not a valid date and time"))? }
        }
        "event" | "on-exit" | "stream" => {
            return Err(format!("'{kind}' schedules are not supported in Polymind; use a cron expression, an interval or a single time"))
        }
        other => return Err(format!("unknown schedule kind '{other}'")),
    };
    pm_gateway::validate_schedule(&s)?;
    Ok(s)
}

pub(crate) fn schedule_to_json(s: &Schedule) -> Option<Value> {
    Some(match s {
        Schedule::Cron { expr } => json!({ "kind": "cron", "expr": expr }),
        Schedule::Every { minutes } => json!({ "kind": "every", "everyMs": *minutes as i64 * 60_000 }),
        Schedule::At { at_ms } => json!({ "kind": "at", "at": iso(*at_ms) }),
        Schedule::Webhook => return None,
    })
}

fn schedule_kind(s: &Schedule) -> &'static str {
    match s {
        Schedule::Cron { .. } => "cron",
        Schedule::Every { .. } => "every",
        Schedule::At { .. } => "at",
        Schedule::Webhook => "webhook",
    }
}

/// "HH:MM" start/end (end may be "24:00") <-> the gateway's "HH:MM-HH:MM".
fn active_hours_from_json(v: &Value) -> Result<Option<String>, String> {
    if v.is_null() {
        return Ok(None);
    }
    if !v.is_object() {
        return Err("active hours must look like 09:00 to 18:00".into());
    }
    let start = v.get("start").and_then(|s| s.as_str()).unwrap_or("");
    let end = v.get("end").and_then(|s| s.as_str()).unwrap_or("");
    let end = if end == "24:00" { "00:00" } else { end };
    let spec = format!("{start}-{end}");
    if pm_gateway::parse_active_hours(&spec).is_none() {
        return Err("active hours must look like 09:00 to 18:00".into());
    }
    check_zone(v, "timezone", "active hours follow this computer's time zone")?;
    Ok(Some(spec))
}

fn active_hours_to_json(spec: &str, tz: Option<&str>) -> Option<Value> {
    let (s, e) = spec.split_once('-')?;
    pm_gateway::parse_active_hours(spec)?;
    let mut o = json!({ "start": s.trim(), "end": if e.trim() == "00:00" { "24:00" } else { e.trim() } });
    if let Some(tz) = tz.filter(|t| !t.is_empty()) {
        o["timezone"] = json!(tz);
    }
    Some(o)
}

fn model_to_string(t: &RouteTarget) -> String {
    match t {
        RouteTarget::Auto { tags } if tags.iter().any(|t| t == "free") => "polymind/free".into(),
        other => target_to_string(other),
    }
}

/// Permissions an automation may opt in to: `{ editProject, executeSafe, network }`. None = read the project only.
fn permissions_from_json(v: &Value) -> Result<Option<AutoApprove>, String> {
    if v.is_null() {
        return Ok(None);
    }
    let Some(given) = v.as_object() else { return Err("the permissions are not valid".into()) };
    // a permission an automation cannot have must not be dropped without a word (`yolo: true` answered ok)
    if let Some((k, _)) = given.iter().find(|(k, v)| !matches!(k.as_str(), "editProject" | "executeSafe" | "network") && !matches!(v, Value::Null | Value::Bool(false))) {
        let readable = pm_remote_proto::names::valid_name(k, 40);
        return Err(readable.map_or_else(|| "the permission name is not valid".into(), |k| format!("an automation cannot be given the permission '{k}'")));
    }
    // a wrong type must not pass for "off": the caller would believe the automation may do it
    let b = |k: &str| match v.get(k) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("{k} must be true or false")),
    };
    let (edit, exec, net) = (b("editProject")?, b("executeSafe")?, b("network")?);
    if !(edit || exec || net) {
        return Ok(None);
    }
    Ok(Some(AutoApprove { read_project: true, edit_project: edit, execute_safe: exec, network: net, notify: false, ..AutoApprove::default() }))
}

fn permissions_to_json(p: &Option<AutoApprove>) -> Value {
    match p {
        Some(a) => json!({ "editProject": a.edit_project, "executeSafe": a.execute_safe, "network": a.network }),
        None => json!({ "editProject": false, "executeSafe": false, "network": false }),
    }
}

/// Call it without a lock held: a folder on a drive that hangs is waited for (with a limit).
async fn project_dir_from(gw: &Gateway, v: &Value) -> Result<Option<String>, String> {
    if !v.is_null() && !v.is_string() {
        return Err("projectDir must be text".into());
    }
    let s = v.as_str().unwrap_or("").trim();
    if s.is_empty() {
        return Ok(None);
    }
    let p = std::path::Path::new(s);
    if !p.is_absolute() {
        return Err("the project folder must be an absolute path".into());
    }
    let no_answer = || format!("the project folder '{}' did not answer in time", truncate_chars(s, 200));
    match gw.folder_state(p).await {
        FolderState::There => {}
        FolderState::Missing => return Err(format!("the project folder '{}' does not exist", truncate_chars(s, 200))),
        FolderState::NoAnswer => return Err(no_answer()),
    }
    let dir = p.to_path_buf();
    let look = tokio::task::spawn_blocking(move || (super::polymind_council::is_whole_disk(&dir), super::polymind_council::is_too_broad(&dir)));
    match tokio::time::timeout(Duration::from_secs(5), look).await {
        Ok(Ok((true, _))) => return Err("the whole disk cannot be the project folder; choose a folder in it".into()),
        Ok(Ok((_, true))) => return Err("this folder is too broad for the project folder; choose a folder in it".into()),
        Ok(Ok(_)) => {}
        _ => return Err(no_answer()),
    }
    Ok(Some(s.to_string()))
}

/// Last-run summary of one automation, taken from its newest run record.
#[derive(Debug, Clone, Default)]
struct RunState {
    running_at: Option<i64>,
    last_run_at: Option<i64>,
    last_status: Option<&'static str>,
    last_error: Option<String>,
    last_duration_ms: Option<u64>,
    consecutive_errors: u32,
    last_delivered: Option<bool>,
    /// Why the last result could not be delivered (a failed delivery is shown as failed, not just "not delivered").
    last_delivery_error: Option<String>,
}

/// A run the user stopped before it finished (Background runs > Stop).
fn is_stopped(r: &AutomationRun) -> bool {
    r.status == "cancelled"
}

/// The run status on the wire: `ok`, `error`, or `skipped` for a stopped run (the protocol has no "stopped").
fn wire_status(r: &AutomationRun) -> &'static str {
    if r.status == "ok" {
        "ok"
    } else if is_stopped(r) {
        "skipped"
    } else {
        "error"
    }
}

/// What a stopped run's history row says, in the UI language.
fn stopped_text(turkish: bool) -> &'static str {
    if turkish {
        "Bitmeden durduruldu."
    } else {
        "Stopped before it finished."
    }
}

/// The next run that will really happen: a slot outside the active hours is skipped by the scheduler, so it is not
/// shown as "next run" either. A one-shot waits for the window instead; its planned time is shown as is.
fn next_run_in_hours(a: &Automation) -> Option<i64> {
    let n = a.next_run_at.filter(|_| a.enabled)?;
    let Some(hours) = a.active_hours.as_deref() else { return Some(n) };
    if matches!(a.schedule, Schedule::At { .. }) {
        return Some(n);
    }
    let mut t = n;
    for _ in 0..5_000 {
        let Some(local) = Local.timestamp_millis_opt(t).single() else { return Some(n) };
        if pm_gateway::in_active_hours(hours, local.time()) {
            return Some(t);
        }
        match pm_gateway::compute_next(&a.schedule, t, Some(t)) {
            Some(x) if x > t => t = x,
            _ => return Some(n),
        }
    }
    Some(n)
}

/// Why a run failed, worded as in the chat (the scheduler keeps the router's own text).
fn run_error_text(e: &str, turkish: bool) -> String {
    if let Some((_, text)) = pm_gateway::Gateway::run_refusal(e, turkish) {
        return text;
    }
    crate::translate::friendly_error(e, turkish)
}

/// Why a delivery failed, for the reader: without the error-kind prefix, and in Turkish for a Turkish window.
fn delivery_error_text(e: &str, turkish: bool) -> String {
    let e = e.strip_prefix("invalid: ").unwrap_or(e);
    if turkish {
        tr_message(e)
    } else {
        e.to_string()
    }
}

fn run_state(a: &Automation, runs: &[&AutomationRun], running_at: Option<i64>) -> RunState {
    let mut st = RunState { running_at, ..Default::default() };
    if let Some(r) = runs.first() {
        st.last_run_at = Some(r.finished_at);
        st.last_status = Some(wire_status(r));
        st.last_error = r.error.clone();
        st.last_duration_ms = Some(r.duration_ms);
        st.last_delivered = Some(r.delivered);
        st.last_delivery_error = r.delivery_error.clone();
        // a stopped run is neither a success nor a failure: it does not end or extend a streak of errors
        st.consecutive_errors = runs.iter().filter(|r| !is_stopped(r)).take_while(|r| r.status != "ok").count() as u32;
    } else if let Some(t) = a.last_run_at {
        // runs recorded before the history existed
        st.last_run_at = Some(t);
        let res = a.last_result.clone().unwrap_or_default();
        if let Some(e) = res.strip_prefix("error: ") {
            st.last_status = Some("error");
            st.last_error = Some(e.to_string());
        } else {
            st.last_status = Some("ok");
        }
    }
    st
}

fn state_json(a: &Automation, st: &RunState) -> Value {
    let mut s = Map::new();
    if let Some(n) = next_run_in_hours(a) {
        s.insert("nextRunAtMs".into(), json!(n));
    }
    if let Some(t) = st.running_at {
        s.insert("runningAtMs".into(), json!(t));
    }
    if let Some(t) = st.last_run_at {
        s.insert("lastRunAtMs".into(), json!(t));
    }
    if let Some(x) = st.last_status {
        s.insert("lastRunStatus".into(), json!(x));
        s.insert("lastStatus".into(), json!(x));
    }
    if let Some(e) = &st.last_error {
        s.insert("lastError".into(), json!(e));
    }
    if let Some(d) = st.last_duration_ms {
        s.insert("lastDurationMs".into(), json!(d));
    }
    if st.consecutive_errors > 0 {
        s.insert("consecutiveErrors".into(), json!(st.consecutive_errors));
    }
    if let Some(d) = st.last_delivered {
        s.insert("lastDelivered".into(), json!(d));
        let status = if !delivery_requested(a) { "not-requested" } else if d { "delivered" } else { "not-delivered" };
        s.insert("lastDeliveryStatus".into(), json!(status));
    }
    if let Some(e) = &st.last_delivery_error {
        s.insert("lastDeliveryError".into(), json!(e));
    }
    if matches!(a.schedule, Schedule::At { .. }) && !a.enabled && st.last_run_at.is_some() {
        s.insert("oneShotEnded".into(), json!(true));
    }
    Value::Object(s)
}

/// The full wire job. `session_target` / `session_key` are resolved by the caller (they need the session list).
fn job_json(a: &Automation, meta: &Meta, st: &RunState, session_target: &str, session_key: Option<&str>) -> Value {
    let updated = if meta.updated_at_ms > 0 { meta.updated_at_ms } else { a.last_run_at.unwrap_or(1) };
    let created = if meta.created_at_ms > 0 { meta.created_at_ms } else { updated };
    let mut payload = if meta.system_event {
        json!({ "kind": "systemEvent", "text": a.prompt })
    } else {
        let mut p = json!({ "kind": "agentTurn", "message": a.prompt });
        if let Some(t) = &a.target {
            p["model"] = json!(model_to_string(t));
        }
        if let Some(x) = &meta.thinking {
            p["thinking"] = json!(x);
        }
        if let Some(x) = meta.timeout_seconds {
            p["timeoutSeconds"] = json!(x);
        }
        if let Some(x) = meta.light_context {
            p["lightContext"] = json!(x);
        }
        if let Some(x) = meta.include_reasoning {
            p["includeReasoning"] = json!(x);
        }
        if let Some(x) = meta.skip_if_scratch_empty {
            p["skipIfScratchEmpty"] = json!(x);
        }
        p
    };
    if payload.get("model").is_none() && meta.system_event {
        payload = json!({ "kind": "systemEvent", "text": a.prompt });
    }
    let delivery = match &a.delivery {
        Delivery::Session { .. } | Delivery::None => json!({ "mode": "none" }),
        Delivery::Notification => json!({ "mode": "announce", "channel": "last" }),
        Delivery::Channel { channel_id, to } => {
            let mut d = json!({ "mode": "announce", "channel": channel_id });
            if let Some(t) = to.as_deref().filter(|t| !t.is_empty()) {
                d["to"] = json!(t);
            }
            d
        }
        Delivery::Webhook { url } => json!({ "mode": "webhook", "to": super::feat_channels::mask_address(url) }),
    };
    let mut job = json!({
        "id": a.id,
        "name": a.name,
        "enabled": a.enabled,
        "createdAtMs": created,
        "updatedAtMs": updated,
        "configRevision": updated.to_string(),
        "canManage": true,
        "schedule": schedule_to_json(&a.schedule).unwrap_or(Value::Null),
        "sessionTarget": session_target,
        "wakeMode": "now",
        "payload": payload,
        "delivery": delivery,
        "state": state_json(a, st),
        "projectDir": a.cwd.clone().unwrap_or_default(),
        "permissions": permissions_to_json(&a.permissions),
    });
    let o = job.as_object_mut().expect("object");
    if !meta.description.is_empty() {
        o.insert("description".into(), json!(meta.description));
    }
    // The main agent is stored as "no profile"; the wire job still names it so Edit shows the agent the user picked.
    o.insert("agentId".into(), json!(a.agent_profile_id.as_deref().unwrap_or("main")));
    if let Some(k) = session_key {
        o.insert("sessionKey".into(), json!(k));
    }
    // `deleteAfterRun` is not echoed: Polymind keeps an ended one-shot (and its history), see `snapshot`.
    if let Some(h) = a.active_hours.as_deref().and_then(|h| active_hours_to_json(h, meta.active_hours_timezone.as_deref())) {
        o.insert("activeHours".into(), h);
    }
    if let Some(n) = next_run_in_hours(a) {
        o.insert("nextRunAtMs".into(), json!(n));
    }
    if let Some(t) = st.last_run_at {
        o.insert("lastRunAtMs".into(), json!(t));
    }
    if let Some(x) = st.last_status {
        o.insert("lastRunStatus".into(), json!(x));
    }
    if let Some(e) = &st.last_error {
        o.insert("lastRunError".into(), json!(e));
    }
    job
}

/// The compact row of the sidebar list.
fn compact_json(job: &Value) -> Value {
    let st = &job["state"];
    let next = job.get("nextRunAtMs").and_then(|n| n.as_i64());
    let last = st.get("lastRunAtMs").and_then(|n| n.as_i64());
    let mut o = Map::new();
    for k in ["id", "name", "displayName", "agentId", "enabled", "updatedAtMs", "description"] {
        if let Some(v) = job.get(k) {
            o.insert(k.into(), v.clone());
        }
    }
    o.insert("scheduleKind".into(), job["schedule"]["kind"].clone());
    o.insert("schedule".into(), job["schedule"].clone());
    o.insert("nextRunAtMs".into(), json!(next));
    o.insert("nextRunAt".into(), json!(next.map(iso)));
    o.insert("lastRunAtMs".into(), json!(last));
    o.insert("lastRunAt".into(), json!(last.map(iso)));
    o.insert("lastRunStatus".into(), st.get("lastRunStatus").cloned().unwrap_or(Value::Null));
    o.insert("lastRunError".into(), st.get("lastError").cloned().unwrap_or(Value::Null));
    for k in ["runningAtMs", "lastDurationMs", "oneShotEnded", "lastDelivered", "lastDeliveryStatus", "lastDeliveryError"] {
        if let Some(v) = st.get(k) {
            o.insert(k.into(), v.clone());
        }
    }
    Value::Object(o)
}

// ------------------------------------------------------------------ reading

struct Snapshot {
    automations: Vec<Automation>,
    runs: Vec<AutomationRun>,
    meta: HashMap<String, Meta>,
    running: HashMap<String, i64>,
    channels: Vec<ChannelRef>,
}

/// Everything the list, the detail view and the board read. An ended one-shot stays, with its run history: it used to
/// be deleted after its run when the (invisible) "delete after run" flag was set, which also deleted the run and left
/// an open detail page on "not found".
async fn snapshot(ctx: &UiCtx, gw: &Gateway) -> Snapshot {
    let automations: Vec<Automation> = gw.list_automations().await.into_iter().filter(is_scheduled).collect();
    let runs = gw.list_automation_runs(None).await;
    let meta = load_all_meta(ctx).await;
    let running = gw.running_automations();
    Snapshot { automations, runs, meta, running, channels: channel_refs(gw).await }
}

// ------------------------------------------------------------------ channel delivery

/// A chat channel as the delivery picker knows it: id, platform ("telegram" ...), enabled.
#[derive(Debug, Clone)]
struct ChannelRef {
    id: String,
    kind: &'static str,
    enabled: bool,
}

fn channel_kind_id(k: ChannelKind) -> &'static str {
    match k {
        ChannelKind::Telegram => "telegram",
        ChannelKind::Discord => "discord",
        ChannelKind::Slack => "slack",
        ChannelKind::Webhook => "webhook",
    }
}

fn channel_kind_label(k: &str) -> &str {
    match k {
        "telegram" => "Telegram",
        "discord" => "Discord",
        "slack" => "Slack",
        "webhook" => "Webhook",
        other => other,
    }
}

async fn channel_refs(gw: &Gateway) -> Vec<ChannelRef> {
    gw.list_channels().await.into_iter().map(|c| ChannelRef { kind: channel_kind_id(c.config.kind), enabled: c.config.enabled, id: c.config.id }).collect()
}

/// The stored delivery names a channel by its id; the UI names the platform (`channel: "telegram"`, as
/// `channels.status` lists them) and the account (`accountId`: the channel id).
fn wire_channel(job: &mut Value, channels: &[ChannelRef]) {
    let d = &mut job["delivery"];
    if d["mode"] != "announce" {
        return;
    }
    let Some(id) = d["channel"].as_str().filter(|c| *c != "last").map(str::to_string) else { return };
    if let Some(c) = channels.iter().find(|c| c.id == id) {
        d["channel"] = json!(c.kind);
        d["accountId"] = json!(c.id);
    }
}

/// UI `channel` (platform, a channel id or "last") + `accountId` -> the channel id to deliver to.
/// `Ok(None)`: "last" / no channel = an app notification.
fn pick_channel(channels: &[ChannelRef], channel: Option<&str>, account: Option<&str>) -> Result<Option<String>, String> {
    let channel = channel.filter(|c| *c != "last");
    if let Some(acc) = account {
        match channels.iter().find(|c| c.id == acc) {
            // an account of another platform is a leftover of the previous choice: the platform decides
            Some(c) if channel.is_none_or(|k| k == c.kind || k == c.id) => return Ok(Some(c.id.clone())),
            Some(_) => {}
            None => return Err(format!("the channel '{acc}' no longer exists; choose another one")),
        }
    }
    let Some(want) = channel else { return Ok(None) };
    if let Some(c) = channels.iter().find(|c| c.id == want) {
        return Ok(Some(c.id.clone()));
    }
    let of_kind = || channels.iter().filter(|c| c.kind == want);
    if let Some(c) = of_kind().find(|c| c.enabled).or_else(|| of_kind().next()) {
        return Ok(Some(c.id.clone()));
    }
    if ["telegram", "discord", "slack", "webhook"].contains(&want) {
        return Err(format!("no {} channel is set up yet; add one on the Channels page", channel_kind_label(want)));
    }
    Err(format!("unknown channel '{want}'"))
}

impl Snapshot {
    fn runs_of(&self, id: &str) -> Vec<&AutomationRun> {
        self.runs.iter().filter(|r| r.automation_id == id).collect()
    }
}

/// `sessionTarget` / `sessionKey` of a stored automation.
async fn session_target_of(ctx: &UiCtx, a: &Automation) -> (String, Option<String>) {
    match &a.delivery {
        Delivery::Session { session_id: Some(id) } => {
            let key = ctx.key_for_id(id).await;
            if ctx.is_main(id) {
                ("main".into(), Some(key))
            } else {
                (format!("session:{key}"), Some(key))
            }
        }
        Delivery::Session { session_id: None } => ("main".into(), None),
        _ => ("isolated".into(), None),
    }
}

async fn build_job(ctx: &UiCtx, snap: &Snapshot, a: &Automation) -> Value {
    let meta = snap.meta.get(&a.id).cloned().unwrap_or_default();
    let runs = snap.runs_of(&a.id);
    let mut st = run_state(a, &runs, snap.running.get(&a.id).copied());
    let turkish = crate::translate::prefers_turkish(ctx);
    st.last_delivery_error = st.last_delivery_error.map(|e| delivery_error_text(&e, turkish));
    st.last_error = st.last_error.map(|e| run_error_text(&e, turkish));
    let (target, key) = session_target_of(ctx, a).await;
    let mut job = job_json(a, &meta, &st, &target, key.as_deref());
    wire_channel(&mut job, &snap.channels);
    localize_seeded_name(&mut job, a, turkish);
    job
}

/// The scheduler seeds the heartbeat job as "Proactive check" (stored in English); while the user has not renamed
/// it, it is shown in the window's language.
/// The `cron` event of a run that started or finished. The seeded automation's name follows each window's language
/// (S2-174).
fn cron_frame(action: &str, a: &Automation, state: Value) -> crate::hub::OutFrame {
    let payload = json!({
        "action": action, "jobId": a.id,
        "job": { "id": a.id, "name": a.name, "enabled": a.enabled, "updatedAtMs": now_ms(), "state": state },
    });
    crate::translate::in_both(crate::hub::OutFrame::new("cron", payload), false, |v| localize_seeded_name(&mut v["job"], a, true))
}

/// The outcome of an automation with app notification delivery (`Delivery::Notification`), for a toast: `{jobId, name,
/// status, text, ts}`. `status` is `ok` (`text` is the answer) or `error` (`text` is why the run failed, worded as in
/// the run history and in each window's language). It belongs to no chat, and only the windows of this computer get it.
pub(crate) fn notice_frame(p: &Value) -> crate::hub::OutFrame {
    let failure = p["text"].as_str().filter(|_| p["failed"] == true);
    let text = failure.map_or_else(|| p["text"].clone(), |e| json!(run_error_text(e, false)));
    let status = if failure.is_some() { "error" } else { "ok" };
    let payload = json!({ "jobId": p["id"], "name": p["name"], "status": status, "text": text, "ts": now_ms() });
    let seeded = p["id"] == "heartbeat" && p["name"] == "Proactive check";
    crate::translate::in_both(crate::hub::OutFrame::new("polymind.automation.notice", payload), false, |v| {
        if seeded {
            v["name"] = json!("Proaktif kontrol");
        }
        if let Some(e) = failure {
            v["text"] = json!(run_error_text(e, true));
        }
    })
}

fn localize_seeded_name(job: &mut Value, a: &Automation, turkish: bool) {
    if turkish && a.id == "heartbeat" && a.name == "Proactive check" {
        job["name"] = json!("Proaktif kontrol");
    }
}

async fn list(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let limit = p_u64(p, "limit").unwrap_or(50).clamp(1, 200) as usize;
    let offset = p_u64(p, "offset").unwrap_or(0) as usize;
    let Some(gw) = ctx.deps.gateway.clone() else {
        return Ok(page(vec![], 0, offset, limit));
    };
    let snap = snapshot(ctx, &gw).await;
    let mut jobs = Vec::with_capacity(snap.automations.len());
    for a in &snap.automations {
        jobs.push(build_job(ctx, &snap, a).await);
    }
    let q = fold(p_str(p, "query").unwrap_or("").trim());
    let enabled = p_str(p, "enabled").unwrap_or("all");
    let kind = p_str(p, "scheduleKind").unwrap_or("all");
    let last = p_str(p, "lastRunStatus").unwrap_or("all");
    let include_disabled = p.get("includeDisabled").and_then(|v| v.as_bool()).unwrap_or(true);
    jobs.retain(|j| {
        let is_enabled = j["enabled"].as_bool().unwrap_or(false);
        (include_disabled || is_enabled)
            && match enabled {
                "enabled" => is_enabled,
                "disabled" => !is_enabled,
                _ => true,
            }
            && (kind == "all" || j["schedule"]["kind"].as_str() == Some(kind))
            && (last == "all"
                || match j["state"]["lastRunStatus"].as_str() {
                    Some(s) => s == last,
                    None => last == "unknown",
                })
            && (q.is_empty()
                || fold(j["name"].as_str().unwrap_or("")).contains(&q)
                || fold(j["payload"]["message"].as_str().unwrap_or("")).contains(&q)
                || fold(j["description"].as_str().unwrap_or("")).contains(&q))
    });
    let sort_by = p_str(p, "sortBy").unwrap_or("nextRunAtMs");
    let desc = p_str(p, "sortDir") == Some("desc");
    let turkish = crate::translate::prefers_turkish(ctx);
    jobs.sort_by(|a, b| {
        let ord = match sort_by {
            "name" => name_key(a["name"].as_str().unwrap_or(""), turkish).cmp(&name_key(b["name"].as_str().unwrap_or(""), turkish)),
            "updatedAtMs" => a["updatedAtMs"].as_i64().cmp(&b["updatedAtMs"].as_i64()),
            // jobs without a next run go last in ascending order
            _ => a["nextRunAtMs"].as_i64().unwrap_or(i64::MAX).cmp(&b["nextRunAtMs"].as_i64().unwrap_or(i64::MAX)),
        };
        let ord = if desc { ord.reverse() } else { ord };
        ord.then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    let total = jobs.len();
    let compact = p.get("compact").and_then(|v| v.as_bool()).unwrap_or(false);
    let rows: Vec<Value> = jobs.into_iter().skip(offset).take(limit).map(|j| if compact { compact_json(&j) } else { j }).collect();
    Ok(page(rows, total, offset, limit))
}

fn page(jobs: Vec<Value>, total: usize, offset: usize, limit: usize) -> Value {
    let next = offset + jobs.len();
    let has_more = next < total;
    // The snapshot revision changes whenever a job changes, so open pages know to refresh.
    let rev = jobs.iter().map(|j| j["updatedAtMs"].as_i64().unwrap_or(0)).max().unwrap_or(0);
    json!({
        "jobs": jobs, "total": total, "offset": offset, "limit": limit,
        "hasMore": has_more, "nextOffset": if has_more { json!(next) } else { Value::Null },
        "snapshotRevision": format!("polymind-{total}-{rev}"),
    })
}

fn id_param(p: &Value) -> Result<String, RpcError> {
    p_str(p, "id").or_else(|| p_str(p, "jobId")).filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| RpcError::invalid("id required"))
}

fn not_found(id: &str) -> RpcError {
    RpcError::invalid(format!("cron job not found: {id}")).with_detail_code("CRON_JOB_NOT_FOUND")
}

async fn one(ctx: &Arc<UiCtx>, gw: &Gateway, id: &str) -> RpcResult {
    let a = gw.get_automation(id).filter(is_scheduled).ok_or_else(|| not_found(id))?;
    let meta = load_meta(ctx, id).await;
    let runs = gw.list_automation_runs(Some(id)).await;
    let refs: Vec<&AutomationRun> = runs.iter().collect();
    let mut st = run_state(&a, &refs, gw.running_automations().get(id).copied());
    let turkish = crate::translate::prefers_turkish(ctx);
    st.last_delivery_error = st.last_delivery_error.map(|e| delivery_error_text(&e, turkish));
    st.last_error = st.last_error.map(|e| run_error_text(&e, turkish));
    let (target, key) = session_target_of(ctx, &a).await;
    let mut job = job_json(&a, &meta, &st, &target, key.as_deref());
    wire_channel(&mut job, &channel_refs(gw).await);
    localize_seeded_name(&mut job, &a, turkish);
    Ok(job)
}

async fn get(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = id_param(p)?;
    let gw = gateway(ctx)?;
    one(ctx, &gw, &id).await
}

async fn status(ctx: &Arc<UiCtx>) -> RpcResult {
    let Some(gw) = ctx.deps.gateway.clone() else {
        return Ok(json!({ "enabled": false, "triggersEnabled": false, "jobs": 0 }));
    };
    let list: Vec<Automation> = gw.list_automations().await.into_iter().filter(is_scheduled).collect();
    let next = list.iter().filter(|a| a.enabled).filter_map(|a| a.next_run_at).min();
    let mut v = json!({ "enabled": true, "triggersEnabled": false, "jobs": list.len() });
    if let Some(n) = next {
        v["nextWakeAtMs"] = json!(n);
    }
    Ok(v)
}

// ------------------------------------------------------------------ writing

/// The delivery setting as given: an object (or absent), with text where text belongs. A wrong type used to count as "not
/// given": `channel: 5` was saved as "the last channel".
fn check_delivery(d: Option<&Value>) -> Result<(), RpcError> {
    let Some(d) = d.filter(|d| !d.is_null()) else { return Ok(()) };
    if !d.is_object() || d.get("mode").is_some_and(|m| !m.is_null() && !m.is_string()) {
        return Err(bad_field("the delivery setting is not valid".into()));
    }
    for k in ["to", "channel", "accountId"] {
        if d.get(k).is_some_and(|v| !v.is_null() && !v.is_string()) {
            return Err(bad_field(format!("delivery.{k} must be text")));
        }
    }
    Ok(())
}

/// When a run starts after it is due. Polymind always starts it at once; other values the protocol knows are accepted.
fn check_wake_mode(p: &Value) -> Result<(), RpcError> {
    match text_param(p, "wakeMode")? {
        None | Some("" | "now" | "next-heartbeat") => Ok(()),
        Some(other) => Err(bad_field(format!("unknown wake mode '{}'", truncate_chars(other, 40)))),
    }
}

/// Resolve the UI's session target into the gateway delivery (a stored session) or leave it to the delivery mode.
async fn resolve_delivery(ctx: &UiCtx, session_target: &str, session_key: Option<&str>, delivery: Option<&Value>) -> Result<Delivery, RpcError> {
    check_delivery(delivery)?;
    match session_target {
        "isolated" => {}
        "main" => {
            let s = ctx.resolve_session(&crate::convert::main_key(ctx.default_agent_id()), None, true).await?;
            return Ok(Delivery::Session { session_id: Some(s.id) });
        }
        "current" => {
            let key = session_key.filter(|k| !k.is_empty()).ok_or_else(|| RpcError::invalid("choose the chat this automation should continue"))?;
            let s = ctx.resolve_session(key, None, false).await?;
            return Ok(Delivery::Session { session_id: Some(s.id) });
        }
        other => {
            let key = other.strip_prefix("session:").ok_or_else(|| RpcError::invalid(format!("unknown session target '{other}'")))?;
            let s = ctx.resolve_session(key, None, false).await?;
            return Ok(Delivery::Session { session_id: Some(s.id) });
        }
    }
    let Some(d) = delivery.filter(|d| !d.is_null()) else { return Ok(Delivery::None) };
    let mode = d.get("mode").and_then(|m| m.as_str()).unwrap_or("none");
    let to = d.get("to").and_then(|t| t.as_str()).map(str::trim).filter(|t| !t.is_empty());
    let channel = d.get("channel").and_then(|c| c.as_str()).map(str::trim).filter(|c| !c.is_empty());
    Ok(match mode {
        "none" => Delivery::None,
        "announce" => {
            let account = d.get("accountId").and_then(|c| c.as_str()).map(str::trim).filter(|c| !c.is_empty());
            let channels = match &ctx.deps.gateway {
                Some(gw) => channel_refs(gw).await,
                None => vec![],
            };
            match pick_channel(&channels, channel, account).map_err(RpcError::invalid)? {
                Some(id) => Delivery::Channel { channel_id: id, to: to.map(str::to_string) },
                None => Delivery::Notification,
            }
        }
        "webhook" => {
            let url = to.ok_or_else(|| RpcError::invalid("a webhook address is required"))?;
            check_webhook_url(url)?;
            Delivery::Webhook { url: url.to_string() }
        }
        other => return Err(RpcError::invalid(format!("unknown delivery mode '{other}'"))),
    })
}

/// The address a run's result is sent to. The same rules as an outgoing address on the Channels page, checked when the
/// automation is saved and not only when its first run fails to deliver.
fn check_webhook_url(url: &str) -> Result<(), RpcError> {
    use super::feat_channels::{http_url, private_network_url, url_has_login, ADDRESS_HIDDEN_CODE, ADDRESS_MASK, ADDRESS_MASKED_CODE};
    if url.contains(ADDRESS_MASK) {
        return Err(RpcError::invalid("the webhook address has a hidden part; type the whole address again").with_detail_code(ADDRESS_MASKED_CODE));
    }
    let l = url.to_ascii_lowercase();
    if !(l.starts_with("http://") || l.starts_with("https://")) {
        return Err(RpcError::invalid("the webhook address must start with http:// or https://"));
    }
    if !http_url(url) {
        return Err(RpcError::invalid("the webhook address must name a host"));
    }
    if url.chars().any(pm_remote_proto::names::is_hidden_char) {
        return Err(RpcError::invalid("the webhook address must not contain invisible or text-direction characters").with_detail_code(ADDRESS_HIDDEN_CODE));
    }
    if url_has_login(url) {
        return Err(RpcError::invalid("the webhook address must not contain a user name or password"));
    }
    if private_network_url(url) {
        return Err(RpcError::invalid("the webhook address must be on the public internet, not this computer or a private network").with_detail_code("private_network_url"));
    }
    Ok(())
}

/// Code of a setting that has the wrong type.
const BAD_FIELD: &str = "CRON_BAD_FIELD";

fn bad_field(m: String) -> RpcError {
    RpcError::invalid(m).with_detail_code(BAD_FIELD)
}

/// A text setting: `None` when absent or null. Another type is refused: it used to count as "clear this setting".
fn text_param<'a>(p: &'a Value, k: &str) -> Result<Option<&'a str>, RpcError> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim())),
        Some(_) => Err(RpcError::invalid(format!("{k} must be text")).with_detail_code(BAD_FIELD)),
    }
}

/// An on/off setting: `None` when absent or null. `"false"` is refused: it used to save the automation as turned on.
fn bool_param(p: &Value, k: &str) -> Result<Option<bool>, RpcError> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(RpcError::invalid(format!("{k} must be true or false")).with_detail_code(BAD_FIELD)),
    }
}

/// Refuses a model or an agent Polymind does not know, when it differs from what is stored (an automation whose model
/// was delisted can still be renamed or turned off).
async fn check_known(ctx: &Arc<UiCtx>, a: &Automation, old: Option<&Automation>) -> Result<(), RpcError> {
    if let Some(t) = a.target.as_ref().filter(|t| old.and_then(|o| o.target.as_ref()) != Some(*t)) {
        super::polymind_accounts::check_target_known(ctx, t, "model")
            .await
            .map_err(|_| RpcError::invalid("that model is not known to Polymind; pick one from the list").with_detail_code("unknown_model"))?;
    }
    if let Some(id) = a.agent_profile_id.as_deref().filter(|id| old.and_then(|o| o.agent_profile_id.as_deref()) != Some(*id)) {
        // by profile id or handle, as the engine looks it up
        let plain = |s: &str| s.trim().trim_start_matches('@').to_lowercase();
        if !ctx.load_agents().await.iter().any(|x| x.id == id || plain(&x.handle) == plain(id) || crate::convert::sanitize_agent_id(&x.handle) == id) {
            return Err(RpcError::invalid("that agent does not exist"));
        }
    }
    Ok(())
}

/// Payload -> (prompt, target, extras written into the side record).
fn apply_payload(pl: &Value, a: &mut Automation, meta: &mut Meta, patch: bool) -> Result<(), RpcError> {
    if !pl.is_null() && !pl.is_object() {
        return Err(RpcError::invalid("the prompt is required").with_detail_code(BAD_FIELD));
    }
    let kind = text_param(pl, "kind")?.unwrap_or("agentTurn");
    let text = match kind {
        "agentTurn" => {
            meta.system_event = false;
            pl.get("message")
        }
        "systemEvent" => {
            meta.system_event = true;
            pl.get("text")
        }
        other => return Err(RpcError::invalid(format!("'{other}' jobs are not supported in Polymind; use an agent prompt"))),
    };
    if text.is_some_and(|t| !t.is_null() && !t.is_string()) {
        return Err(RpcError::invalid("the prompt is required"));
    }
    if let Some(t) = text.and_then(|t| t.as_str()) {
        if t.trim().is_empty() {
            return Err(RpcError::invalid("the prompt is required"));
        }
        if t.trim().chars().count() > MAX_PROMPT {
            return Err(RpcError::invalid(format!("the prompt must be at most {MAX_PROMPT} characters")));
        }
        a.prompt = t.trim().to_string();
    } else if !patch {
        return Err(RpcError::invalid("the prompt is required"));
    }
    // absent: unchanged; null or empty: cleared
    let opt_str = |k: &str| -> Result<Option<Option<String>>, RpcError> {
        let v = text_param(pl, k)?.filter(|s| !s.is_empty()).map(str::to_string);
        Ok(pl.get(k).map(|_| v))
    };
    if let Some(m) = opt_str("model")? {
        a.target = match m {
            None => None,
            Some(s) => Some(parse_target(&s).ok_or_else(|| RpcError::invalid(format!("'{s}' is not a model (use provider/model, polymind/free or polymind/auto)")))?),
        };
    }
    if let Some(x) = opt_str("thinking")? {
        if x.as_deref().is_some_and(|s| s.chars().count() > MAX_THINKING || s.chars().any(char::is_control)) {
            return Err(RpcError::invalid("the thinking level is not valid"));
        }
        meta.thinking = x;
    }
    if let Some(v) = pl.get("timeoutSeconds") {
        let n = v.as_f64();
        if !v.is_null() && !n.is_some_and(|n| (0.0..=MAX_TIMEOUT_SECONDS).contains(&n)) {
            return Err(RpcError::invalid(format!("the time limit must be a number of seconds from 0 to {MAX_TIMEOUT_SECONDS}")));
        }
        meta.timeout_seconds = n;
    }
    for (k, slot) in [("lightContext", &mut meta.light_context), ("includeReasoning", &mut meta.include_reasoning), ("skipIfScratchEmpty", &mut meta.skip_if_scratch_empty)] {
        if pl.get(k).is_some() {
            *slot = bool_param(pl, k)?;
        }
    }
    Ok(())
}

/// A typed name: trimmed, one line, visible, at most [`MAX_NAME`] characters.
fn clean_name(n: &str) -> Result<String, RpcError> {
    let n = n.trim();
    if super::feat_channels::nothing_to_see(n) {
        return Err(RpcError::invalid("a name is required"));
    }
    if n.chars().any(char::is_control) {
        return Err(RpcError::invalid("the name must not contain line breaks"));
    }
    if pm_remote_proto::names::has_hidden(n) {
        return Err(RpcError::invalid("the name must not contain invisible or text-direction characters").with_detail_code(super::users::HIDDEN_CHARS_CODE));
    }
    if n.chars().count() > MAX_NAME {
        return Err(RpcError::invalid(format!("the name must be at most {MAX_NAME} characters")));
    }
    Ok(n.to_string())
}

/// The name of an automation saved without one: the first line of its prompt by the rule for chat titles. A prompt that
/// shows a sign of a secret anywhere gives a neutral name. `None`: there is nothing to see in the prompt.
fn name_from_prompt(text: &str, turkish: bool) -> Option<String> {
    let line = text.lines().find_map(|l| pm_remote_proto::names::clean_name(l, usize::MAX))?;
    let name = pm_engine::safe_title(text).and_then(|all| pm_engine::safe_title(&line).or(Some(all)));
    Some(name.unwrap_or_else(|| if turkish { "Yeni otomasyon" } else { "New automation" }.to_string()))
}

fn clean_description(d: &str) -> Result<String, RpcError> {
    let d = d.trim();
    if d.chars().count() > MAX_DESCRIPTION {
        return Err(RpcError::invalid(format!("the description must be at most {MAX_DESCRIPTION} characters")));
    }
    if super::feat_channels::hidden_in_text(d) {
        return Err(bad_field("the description must not contain invisible or text-direction characters".into()));
    }
    Ok(d.to_string())
}

fn agent_profile(p: &Value) -> Result<Option<String>, RpcError> {
    Ok(text_param(p, "agentId")?.filter(|s| !s.is_empty() && *s != "main").map(str::to_string))
}

async fn add(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gw = gateway(ctx)?;
    // The UI leaves the name out when the user did not type one: it is taken from the prompt.
    let name = match text_param(p, "name")?.filter(|n| !n.is_empty()) {
        Some(n) => clean_name(n)?,
        None => {
            let pl = p.get("payload").unwrap_or(&Value::Null);
            let text = pl.get("message").or_else(|| pl.get("text")).and_then(|t| t.as_str()).unwrap_or("");
            name_from_prompt(text, crate::translate::prefers_turkish(ctx)).ok_or_else(|| RpcError::invalid("a name or a prompt is required"))?
        }
    };
    let schedule = schedule_from_json(p.get("schedule").unwrap_or(&Value::Null)).map_err(bad_field)?;
    check_wake_mode(p)?;
    if p.get("trigger").is_some_and(|t| !t.is_null()) {
        return Err(RpcError::invalid("trigger scripts are not supported in Polymind"));
    }
    let mut a = Automation {
        id: String::new(),
        name,
        enabled: bool_param(p, "enabled")?.unwrap_or(true),
        schedule,
        prompt: String::new(),
        agent_profile_id: agent_profile(p)?,
        target: None,
        cwd: project_dir_from(&gw, p.get("projectDir").unwrap_or(&Value::Null)).await.map_err(bad_field)?,
        delivery: Delivery::None,
        active_hours: None,
        allow_silent: true,
        last_run_at: None,
        next_run_at: None,
        last_result: None,
        permissions: permissions_from_json(p.get("permissions").unwrap_or(&Value::Null)).map_err(bad_field)?,
        webhook_secret: None,
    };
    let mut meta = Meta { created_at_ms: now_ms(), updated_at_ms: now_ms(), ..Default::default() };
    apply_payload(p.get("payload").unwrap_or(&Value::Null), &mut a, &mut meta, false)?;
    meta.description = clean_description(text_param(p, "description")?.unwrap_or(""))?;
    meta.delete_after_run = bool_param(p, "deleteAfterRun")?;
    if let Some(h) = p.get("activeHours").filter(|h| !h.is_null()) {
        a.active_hours = active_hours_from_json(h).map_err(bad_field)?;
        meta.active_hours_timezone = h.get("timezone").and_then(|t| t.as_str()).map(str::to_string);
    }
    let session_target = text_param(p, "sessionTarget")?.filter(|s| !s.is_empty()).unwrap_or("isolated");
    a.delivery = resolve_delivery(ctx, session_target, text_param(p, "sessionKey")?, p.get("delivery")).await?;
    let _writing = WRITES.lock().await;
    // from the check of the model to the save: a provider deleted now is gone before the check, or its delete names this
    // automation (S2-252)
    let config = ctx.config_lock.lock().await;
    check_known(ctx, &a, None).await?;
    let saved = gw.save_automation(a).await?;
    drop(config);
    if let Err(e) = save_meta(ctx, &saved.id, &meta).await {
        // half a job (no side record) would lose its description and "delete after run": take it back
        let _ = gw.delete_automation(&saved.id).await;
        return Err(e);
    }
    changed(ctx);
    one(ctx, &gw, &saved.id).await
}

async fn update(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gw = gateway(ctx)?;
    let id = id_param(p)?;
    let patch = p.get("patch").filter(|v| v.is_object()).ok_or_else(|| RpcError::invalid("patch required"))?;
    let project_dir = match patch.get("projectDir") {
        Some(v) => Some(project_dir_from(&gw, v).await),
        None => None,
    };
    let _writing = WRITES.lock().await;
    let mut a = gw.get_automation(&id).filter(is_scheduled).ok_or_else(|| not_found(&id))?;
    let before = a.clone();
    let mut meta = load_meta(ctx, &id).await;
    // a revision that cannot be read must not switch the check off
    let rev = match p.get("expectedConfigRevision") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        Some(_) => return Err(RpcError::invalid("expectedConfigRevision must be text").with_detail_code(BAD_FIELD)),
    };
    if let Some(rev) = rev {
        let cur = if meta.updated_at_ms > 0 { meta.updated_at_ms } else { a.last_run_at.unwrap_or(1) };
        if rev != cur.to_string() {
            return Err(RpcError::invalid("this automation was changed elsewhere; reload it and try again").with_detail_code("CRON_CONFIG_REVISION_MISMATCH"));
        }
    }
    if patch.get("trigger").is_some_and(|t| !t.is_null()) {
        return Err(RpcError::invalid("trigger scripts are not supported in Polymind"));
    }
    if let Some(n) = text_param(patch, "name")? {
        a.name = clean_name(n)?;
    }
    if let Some(n) = text_param(patch, "displayName")? {
        if !n.is_empty() {
            a.name = clean_name(n)?;
        }
    }
    if let Some(d) = text_param(patch, "description")? {
        // the form sends the stored text along with every change: one saved by an earlier version must not block it
        if d != meta.description.trim() {
            meta.description = clean_description(d)?;
        }
    }
    check_wake_mode(patch)?;
    let enabled_patch = bool_param(patch, "enabled")?;
    if let Some(e) = enabled_patch {
        a.enabled = e;
    }
    if patch.get("deleteAfterRun").is_some() {
        meta.delete_after_run = bool_param(patch, "deleteAfterRun")?;
    }
    if patch.get("agentId").is_some() {
        a.agent_profile_id = agent_profile(patch)?;
    }
    if let Some(s) = patch.get("schedule") {
        let was_ended_one_shot = matches!(a.schedule, Schedule::At { .. }) && !a.enabled && a.last_run_at.is_some();
        let old = a.schedule.clone();
        a.schedule = schedule_from_json(s).map_err(bad_field)?;
        if matches!(a.schedule, Schedule::At { .. }) && a.schedule != old {
            // A new time is a new one-shot: it runs then (or right away when that time has passed), even if an
            // earlier time already ran. Rescheduling an ended one-shot turns it back on unless the patch says otherwise.
            a.last_run_at = None;
            if was_ended_one_shot && enabled_patch.is_none() {
                a.enabled = true;
            }
        }
    }
    if a.enabled && matches!(a.schedule, Schedule::At { .. }) && pm_gateway::compute_next(&a.schedule, now_ms(), a.last_run_at).is_none() {
        // turned on again without a new time: it would sit "on" and never run
        return Err(RpcError::invalid("this one-time automation already ran; pick a new time to run it again"));
    }
    if let Some(h) = patch.get("activeHours") {
        a.active_hours = active_hours_from_json(h).map_err(bad_field)?;
        meta.active_hours_timezone = h.get("timezone").and_then(|t| t.as_str()).map(str::to_string);
    }
    if let Some(dir) = project_dir {
        a.cwd = dir.map_err(bad_field)?;
    }
    if let Some(v) = patch.get("permissions") {
        a.permissions = permissions_from_json(v).map_err(bad_field)?;
    }
    if let Some(pl) = patch.get("payload") {
        apply_payload(pl, &mut a, &mut meta, true)?;
        // `model: null` clears the model (handled above through opt_str); nothing else to do
    }
    // before it is merged: the merge drops what it cannot read
    check_delivery(patch.get("delivery"))?;
    if patch.get("sessionTarget").is_some() || patch.get("delivery").is_some() || patch.get("sessionKey").is_some() {
        let current_target = session_target_of(ctx, &a).await;
        let target = text_param(patch, "sessionTarget")?.filter(|s| !s.is_empty()).map(str::to_string).unwrap_or(current_target.0);
        let key = text_param(patch, "sessionKey")?.map(str::to_string).or(current_target.1);
        // a delivery patch only has the changed keys: start from what is stored
        let delivery_in = merge_delivery(&a, patch.get("delivery"), &channel_refs(&gw).await);
        a.delivery = resolve_delivery(ctx, &target, key.as_deref(), Some(&delivery_in)).await?;
    }
    meta.updated_at_ms = now_ms().max(meta.updated_at_ms + 1);
    // as in `add`
    let config = ctx.config_lock.lock().await;
    check_known(ctx, &a, Some(&before)).await?;
    let saved = gw.save_automation(a).await?;
    drop(config);
    save_meta(ctx, &saved.id, &meta).await?;
    changed(ctx);
    one(ctx, &gw, &saved.id).await
}

/// Current delivery as the wire object, with the patch keys applied (null removes a key). A patch that switches
/// the mode starts from scratch, so a webhook address never becomes a chat recipient (or the other way round).
fn merge_delivery(a: &Automation, patch: Option<&Value>, channels: &[ChannelRef]) -> Value {
    let mut cur = match &a.delivery {
        Delivery::Session { .. } | Delivery::None => json!({ "mode": "none" }),
        Delivery::Notification => json!({ "mode": "announce", "channel": "last" }),
        Delivery::Channel { channel_id, to } => {
            let mut d = json!({ "mode": "announce", "channel": channel_id, "to": to });
            if let Some(c) = channels.iter().find(|c| &c.id == channel_id) {
                d["channel"] = json!(c.kind);
                d["accountId"] = json!(c.id);
            }
            d
        }
        Delivery::Webhook { url } => json!({ "mode": "webhook", "to": url }),
    };
    if let Some(mode) = patch.and_then(|p| p.get("mode")).and_then(Value::as_str) {
        if cur["mode"].as_str() != Some(mode) {
            cur = json!({ "mode": mode });
        }
    }
    if let Some(Value::Object(m)) = patch {
        let o = cur.as_object_mut().expect("object");
        for (k, v) in m {
            if v.is_null() {
                o.remove(k);
            } else {
                o.insert(k.clone(), v.clone());
            }
        }
    }
    // the form sends the address back as it was shown to it
    if let (Delivery::Webhook { url }, Some(to)) = (&a.delivery, cur["to"].as_str()) {
        let to = super::feat_channels::unmask_address(to.trim(), Some(url)).to_string();
        cur["to"] = json!(to);
    }
    cur
}

async fn remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gw = gateway(ctx)?;
    let id = id_param(p)?;
    let _writing = WRITES.lock().await;
    let a = gw.get_automation(&id).filter(is_scheduled).ok_or_else(|| not_found(&id))?;
    REMOVED_NAMES.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), a.name);
    // deleted first, so no new run starts; then the run that is going on is stopped
    if let Err(e) = gw.delete_automation(&id).await {
        REMOVED_NAMES.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        return Err(e.into());
    }
    tokio::spawn(stop_removed_run(ctx.clone(), gw.clone(), id.clone()));
    let _ = ctx.deps.store.kv_delete(&format!("{META_PREFIX}{id}")).await;
    changed(ctx);
    Ok(json!({ "ok": true, "removed": true }))
}

/// Stops the run of an automation that was just deleted: it would go on working (and spending requests) for something
/// the user removed. The run is found by the chat its runner reported, which can take a moment after it started; a run
/// that was only asked for just before the delete gets a second to show up.
async fn stop_removed_run(ctx: Arc<UiCtx>, gw: Arc<Gateway>, id: String) {
    let since = Instant::now();
    let mut seen = false;
    loop {
        if gw.running_automations().contains_key(&id) {
            seen = true;
            if let Some(sid) = gw.running_automation_session(&id) {
                for (run, session, depth) in ctx.deps.engine.headless_runs() {
                    if depth == 0 && session == sid {
                        // `false` = the run ended by itself meanwhile, which is as good: nobody is told "stopped" here, and
                        // the loop goes on until the scheduler has let go of the automation (S2-217)
                        let _ = ctx.deps.engine.cancel(&run);
                    }
                }
            }
        } else if seen || since.elapsed() > Duration::from_secs(1) {
            break;
        }
        // a runner that never reports its chat cannot be stopped from here; do not watch it for ever
        if since.elapsed() > Duration::from_secs(600) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    REMOVED_NAMES.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
}

/// How `cron.run` was asked to run. Only a mode that is absent or null means "now": one that is there but blank or
/// unknown is a mistake, and must not start a run.
fn run_mode(p: &Value) -> Result<&str, RpcError> {
    match text_param(p, "mode")? {
        None => Ok("force"),
        Some(m @ ("force" | "due" | "if-enabled")) => Ok(m),
        Some(other) => Err(bad_field(format!("unknown run mode '{}'", truncate_chars(other, 40)))),
    }
}

async fn run(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gw = gateway(ctx)?;
    let id = id_param(p)?;
    let mode = run_mode(p)?;
    let a = gw.get_automation(&id).filter(is_scheduled).ok_or_else(|| not_found(&id))?;
    if gw.running_automations().contains_key(&id) {
        return Ok(json!({ "ok": true, "ran": false, "reason": "already-running" }));
    }
    if mode == "due" && !a.next_run_at.is_some_and(|n| n <= now_ms()) {
        return Ok(json!({ "ok": true, "ran": false, "reason": "not-due" }));
    }
    if mode == "if-enabled" && !a.enabled {
        return Ok(json!({ "ok": true, "ran": false, "reason": "disabled" }));
    }
    if a.prompt.trim().is_empty() {
        return Ok(json!({ "ok": true, "ran": false, "reason": "invalid-spec" }));
    }
    // "Manual runs follow it too", as the editor says about the active hours.
    if gw.outside_active_hours(&id) {
        let hours = a.active_hours.as_deref().and_then(|h| active_hours_to_json(h, None));
        return Ok(json!({ "ok": true, "ran": false, "reason": "outside-active-hours", "activeHours": hours }));
    }
    if let Some((code, text)) = gw.folder_refusal(&a).await.and_then(|e| Gateway::run_refusal(&e, false)) {
        return Err(RpcError::invalid(text).with_detail_code(code));
    }
    match gw.start_automation_now(&id) {
        Ok(()) => Ok(json!({ "ok": true, "enqueued": true, "runId": new_id() })),
        // started by the scheduler between the check above and this call
        Err(PmError::Invalid(m)) if m.contains("already running") => Ok(json!({ "ok": true, "ran": false, "reason": "already-running" })),
        // deleted in the meantime
        Err(PmError::NotFound(_)) => Err(not_found(&id)),
        Err(e) => Err(e.into()),
    }
}

/// Legacy inbox import: answers with the time of the job's last failure (the dismissals themselves live in the browser).
async fn acknowledge_failure(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gw = gateway(ctx)?;
    let id = id_param(p)?;
    gw.get_automation(&id).filter(is_scheduled).ok_or_else(|| not_found(&id))?;
    let at = match p.get("failedAtMs").and_then(|v| v.as_i64()) {
        Some(t) => t,
        None => gw.list_automation_runs(Some(&id)).await.iter().find(|r| wire_status(r) == "error").map(|r| r.finished_at).unwrap_or(0),
    };
    Ok(json!({ "acknowledgedAtMs": at }))
}

// ------------------------------------------------------------------ run history

fn delivery_requested(a: &Automation) -> bool {
    !matches!(a.delivery, Delivery::None)
}

/// `requested`: the automation sends its result somewhere (anything but "history only").
async fn run_entry(ctx: &UiCtx, r: &AutomationRun, next: Option<i64>, requested: bool) -> Value {
    let mut e = json!({
        "ts": r.finished_at,
        "jobId": r.automation_id,
        "jobName": r.automation_name,
        "action": "finished",
        "status": wire_status(r),
        "runId": r.id,
        "runAtMs": r.started_at,
        "durationMs": r.duration_ms,
        "delivered": r.delivered,
        "deliveryStatus": if !requested { "not-requested" } else if r.delivered { "delivered" } else { "not-delivered" },
        "trigger": r.trigger,
    });
    let o = e.as_object_mut().expect("object");
    if is_stopped(r) {
        o.insert("stopped".into(), json!(true));
        o.insert("error".into(), json!(stopped_text(crate::translate::prefers_turkish(ctx))));
    } else if let Some(x) = &r.error {
        o.insert("error".into(), json!(run_error_text(x, crate::translate::prefers_turkish(ctx))));
    }
    if let Some(x) = &r.summary {
        o.insert("summary".into(), json!(x));
    }
    if let Some(x) = &r.delivery_error {
        o.insert("deliveryError".into(), json!(delivery_error_text(x, crate::translate::prefers_turkish(ctx))));
    }
    if let Some(x) = &r.model {
        o.insert("model".into(), json!(x));
    }
    if r.tokens > 0 {
        o.insert("usage".into(), json!({ "total_tokens": r.tokens }));
    }
    if let Some(n) = next {
        o.insert("nextRunAtMs".into(), json!(n));
    }
    if let Some(sid) = &r.session_id {
        o.insert("sessionId".into(), json!(sid));
        o.insert("sessionKey".into(), json!(ctx.key_for_id(sid).await));
    }
    e
}

async fn runs(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let limit = p_u64(p, "limit").unwrap_or(50).clamp(1, 200) as usize;
    let offset = p_u64(p, "offset").unwrap_or(0) as usize;
    let Some(gw) = ctx.deps.gateway.clone() else {
        return Ok(json!({ "entries": [], "total": 0, "offset": offset, "limit": limit, "hasMore": false, "nextOffset": null }));
    };
    let scope_all = p_str(p, "scope") == Some("all");
    let job = p_str(p, "id").or_else(|| p_str(p, "jobId")).filter(|s| !s.is_empty());
    let mut all = match (scope_all, job) {
        (false, Some(id)) => {
            gw.get_automation(id).filter(is_scheduled).ok_or_else(|| not_found(id))?;
            gw.list_automation_runs(Some(id)).await
        }
        (false, None) => return Err(RpcError::invalid("id required")),
        (true, _) => gw.list_automation_runs(None).await,
    };
    // runs of the webhook-triggered automations belong to the Channels page
    let automations = gw.list_automations().await;
    let hidden: HashSet<String> = automations.iter().filter(|a| !is_scheduled(a)).map(|a| a.id.clone()).collect();
    all.retain(|r| !hidden.contains(&r.automation_id));
    let requested: HashMap<String, bool> = automations.iter().map(|a| (a.id.clone(), delivery_requested(a))).collect();
    let ds_of = |r: &AutomationRun| if !requested.get(&r.automation_id).copied().unwrap_or(false) { "not-requested" } else if r.delivered { "delivered" } else { "not-delivered" };
    let mut statuses: Vec<String> = p.get("statuses").and_then(|s| s.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if let Some(s) = p_str(p, "status").filter(|s| *s != "all") {
        statuses.push(s.to_string());
    }
    let mut delivery: Vec<String> = p.get("deliveryStatuses").and_then(|s| s.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if let Some(s) = p_str(p, "deliveryStatus") {
        delivery.push(s.to_string());
    }
    let q = fold(p_str(p, "query").unwrap_or("").trim());
    let run_id = p_str(p, "runId");
    all.retain(|r| {
        let st = wire_status(r);
        let ds = ds_of(r);
        run_id.is_none_or(|id| r.id == id)
            && (statuses.is_empty() || statuses.iter().any(|s| s == st))
            && (delivery.is_empty() || delivery.iter().any(|s| s == ds))
            && (q.is_empty()
                || fold(&r.automation_name).contains(&q)
                || fold(r.summary.as_deref().unwrap_or("")).contains(&q)
                || fold(r.error.as_deref().unwrap_or("")).contains(&q))
    });
    if p_str(p, "sortDir") == Some("asc") {
        all.reverse();
    }
    let total = all.len();
    let nexts: HashMap<String, Option<i64>> = automations.iter().map(|a| (a.id.clone(), a.next_run_at.filter(|_| a.enabled))).collect();
    let mut entries = Vec::new();
    for r in all.iter().skip(offset).take(limit) {
        entries.push(run_entry(ctx, r, nexts.get(&r.automation_id).copied().flatten(), requested.get(&r.automation_id).copied().unwrap_or(false)).await);
    }
    let next = offset + entries.len();
    let has_more = next < total;
    Ok(json!({ "entries": entries, "total": total, "offset": offset, "limit": limit, "hasMore": has_more, "nextOffset": if has_more { json!(next) } else { Value::Null } }))
}

/// `cron.history`: the transcript of one run (the session the run worked in).
async fn history(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let gw = gateway(ctx)?;
    let id = id_param(p)?;
    let runs = gw.list_automation_runs(Some(&id)).await;
    let run = match p_str(p, "runId") {
        Some(rid) => runs.iter().find(|r| r.id == rid),
        None => match p.get("runAtMs").and_then(|v| v.as_i64()) {
            Some(t) => runs.iter().find(|r| r.started_at == t),
            None => runs.first(),
        },
    };
    let Some(sid) = run.and_then(|r| r.session_id.clone()) else {
        return Ok(json!({ "messages": [] }));
    };
    let limit = p_u64(p, "limit").unwrap_or(100).clamp(1, 200) as usize;
    let msgs = ctx.deps.store.list_messages(&sid).await?;
    let turkish = crate::translate::prefers_turkish(ctx);
    let mut out: Vec<Value> = Vec::new();
    let mut seq = 1u64;
    for m in &msgs {
        let conv = convert_message(m, &ConvertOpts { seq_start: seq, turkish, ..Default::default() });
        seq += conv.len() as u64;
        out.extend(conv);
    }
    let start = out.len().saturating_sub(limit);
    Ok(json!({ "messages": out.split_off(start) }))
}

// ------------------------------------------------------------------ workboard

/// Board columns built from the same jobs and runs: scheduled, running, done, failed (the last 30 runs of each kind).
async fn board(ctx: &Arc<UiCtx>) -> RpcResult {
    let Some(gw) = ctx.deps.gateway.clone() else {
        return Ok(json!({ "available": false, "columns": { "scheduled": [], "running": [], "done": [], "failed": [] }, "counts": {} }));
    };
    let snap = snapshot(ctx, &gw).await;
    let by_id: HashMap<&str, &Automation> = snap.automations.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut scheduled = vec![];
    let mut running = vec![];
    for a in &snap.automations {
        let ended = matches!(a.schedule, Schedule::At { .. }) && !a.enabled && a.last_run_at.is_some();
        let card = json!({
            "id": a.id,
            "kind": "job",
            "jobId": a.id,
            "title": a.name,
            "prompt": truncate_chars(&a.prompt, 240),
            "schedule": schedule_to_json(&a.schedule),
            "scheduleKind": schedule_kind(&a.schedule),
            "enabled": a.enabled,
            "nextRunAtMs": next_run_in_hours(a),
            "activeHours": a.active_hours.as_deref().and_then(|h| active_hours_to_json(h, None)),
            "oneShotEnded": ended,
            "lastRunAtMs": a.last_run_at,
            "projectDir": a.cwd,
            "model": a.target.as_ref().map(model_to_string),
            "agentId": a.agent_profile_id,
            "runningAtMs": snap.running.get(&a.id),
        });
        if snap.running.contains_key(&a.id) {
            running.push(card);
        } else {
            scheduled.push(card);
        }
    }
    scheduled.sort_by_key(|c| (!c["enabled"].as_bool().unwrap_or(false), c["nextRunAtMs"].as_i64().unwrap_or(i64::MAX)));
    running.sort_by_key(|c| c["runningAtMs"].as_i64().unwrap_or(0));
    let mut done = vec![];
    let mut failed = vec![];
    for r in snap.runs.iter().filter(|r| by_id.contains_key(r.automation_id.as_str())) {
        // a stopped run did not finish: it sits with the failed ones (with "Run again"), marked as stopped
        let target = if r.status == "ok" { &mut done } else { &mut failed };
        if target.len() >= 30 {
            continue;
        }
        let mut c = run_entry(ctx, r, None, by_id.get(r.automation_id.as_str()).is_some_and(|a| delivery_requested(a))).await;
        let o = c.as_object_mut().expect("object");
        o.insert("id".into(), json!(r.id));
        o.insert("kind".into(), json!("run"));
        o.insert("title".into(), json!(r.automation_name));
        target.push(c);
    }
    let counts = json!({ "scheduled": scheduled.len(), "running": running.len(), "done": snap.runs.iter().filter(|r| r.status == "ok" && by_id.contains_key(r.automation_id.as_str())).count(), "failed": snap.runs.iter().filter(|r| r.status != "ok" && by_id.contains_key(r.automation_id.as_str())).count() });
    Ok(json!({ "available": true, "now": now_ms(), "columns": { "scheduled": scheduled, "running": running, "done": done, "failed": failed }, "counts": counts }))
}

/// Search folding: lower case, and the four Turkish i letters (İ, I, ı, i) match each other, so "ILIK" finds "ılık"
/// and "istanbul" finds "İSTANBUL" whichever keyboard typed them.
fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '\u{307}')
        .flat_map(|c| if matches!(c, 'İ' | 'I' | 'ı') { 'i'.to_lowercase() } else { c.to_lowercase() })
        .collect()
}

/// Sort key of a name in alphabet order: ç after c, ı before i, ş after s ... Other accented letters sort with their
/// plain letter, digits and signs before the letters, other scripts after them. "I" is ı for a Turkish reader.
fn name_key(s: &str, turkish: bool) -> Vec<u32> {
    const LETTERS: &str = "abcçdefgğhıijklmnoöpqrsştuüvwxyz";
    let place = |c: char| LETTERS.chars().position(|l| l == c).map(|i| 1_000 + i as u32);
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars() {
        let lower: Vec<char> = match c {
            'İ' => vec!['i'],
            'I' if turkish => vec!['ı'],
            c => c.to_lowercase().collect(),
        };
        for l in lower {
            let plain = || super::sessions::fold_with(l.encode_utf8(&mut [0; 4]), true).0.chars().next().and_then(place);
            out.push(place(l).or_else(plain).unwrap_or(if l < 'a' { l as u32 } else { 2_000 + l as u32 }));
        }
    }
    out
}

fn truncate_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(n).collect::<String>().trim_end())
    }
}

// ------------------------------------------------------------------ schedule preview

/// `{ schedule: {kind, expr|everyMs|at} }` -> `{ ok, nextRuns: [ms], timezone }` or `{ ok: false, error }`.
fn preview(p: &Value) -> RpcResult {
    let sched = p.get("schedule").unwrap_or(p);
    let tz = Local::now().format("%:z").to_string();
    match schedule_from_json(sched) {
        Err(e) => Ok(json!({ "ok": false, "error": e })),
        Ok(s) => {
            let mut out = vec![];
            let mut after = now_ms();
            for _ in 0..PREVIEW_COUNT {
                match pm_gateway::compute_next(&s, after, None) {
                    Some(t) if t > after => {
                        out.push(t);
                        after = t;
                    }
                    _ => break,
                }
            }
            let note = match &s {
                Schedule::At { at_ms } if *at_ms <= now_ms() => Some("this time is in the past: the job runs as soon as it is saved"),
                _ => None,
            };
            Ok(json!({ "ok": true, "nextRuns": out, "utcOffset": tz, "note": note }))
        }
    }
}

// ------------------------------------------------------------------ live updates

fn changed(ctx: &UiCtx) {
    ctx.emit_event("cron.inventory.changed", json!({ "ts": now_ms() }));
}

/// Starts (once per server) a light watcher that turns scheduler state changes into UI events: `cron`
/// started/finished and `cron.inventory.changed`, so open pages refresh when a scheduled run starts or ends.
fn watch_changes(ctx: &Arc<UiCtx>, gw: Arc<Gateway>) {
    static STARTED: OnceLock<Mutex<HashSet<usize>>> = OnceLock::new();
    let key = Arc::as_ptr(ctx) as usize;
    if !STARTED.get_or_init(Default::default).lock().map(|mut s| s.insert(key)).unwrap_or(false) {
        return;
    }
    let weak = Arc::downgrade(ctx);
    tokio::spawn(async move {
        #[allow(clippy::type_complexity)] // local snapshot map, read only in this loop
        let mut prev: HashMap<String, (bool, Option<i64>, Option<i64>, Option<i64>)> = HashMap::new();
        let mut first = true;
        loop {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let Some(ctx) = weak.upgrade() else {
                if let Some(s) = STARTED.get() {
                    if let Ok(mut s) = s.lock() {
                        s.remove(&key);
                    }
                }
                return;
            };
            if ctx.deps.hub.client_count() == 0 {
                continue;
            }
            let running = gw.running_automations();
            let list = gw.list_automations().await;
            let mut cur = HashMap::new();
            let mut dirty = false;
            for a in list.iter().filter(|a| is_scheduled(a)) {
                let state = (a.enabled, a.next_run_at, a.last_run_at, running.get(&a.id).copied());
                if !first {
                    match prev.get(&a.id) {
                        None => dirty = true,
                        Some(old) if *old != state => {
                            dirty = true;
                            let action = if old.3.is_none() && state.3.is_some() {
                                "started"
                            } else if old.3.is_some() && state.3.is_none() {
                                "finished"
                            } else {
                                "updated"
                            };
                            if action != "updated" {
                                let st = RunState { running_at: state.3, last_run_at: a.last_run_at, ..Default::default() };
                                ctx.emit(cron_frame(action, a, state_json(a, &st)));
                            }
                        }
                        _ => {}
                    }
                }
                cur.insert(a.id.clone(), state);
            }
            if !first && prev.keys().any(|k| !cur.contains_key(k)) {
                dirty = true;
            }
            prev = cur;
            first = false;
            if dirty {
                changed(&ctx);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_round_trip() {
        let s = schedule_from_json(&json!({ "kind": "cron", "expr": "0 9 * * 1-5" })).unwrap();
        assert_eq!(schedule_to_json(&s).unwrap(), json!({ "kind": "cron", "expr": "0 9 * * 1-5" }));
        let s = schedule_from_json(&json!({ "kind": "every", "everyMs": 900_000 })).unwrap();
        assert_eq!(s, Schedule::Every { minutes: 15 });
        assert_eq!(schedule_to_json(&s).unwrap()["everyMs"], 900_000);
        let s = schedule_from_json(&json!({ "kind": "at", "at": "2030-01-02T03:04:05.000Z" })).unwrap();
        assert_eq!(schedule_to_json(&s).unwrap()["at"], "2030-01-02T03:04:05.000Z");
    }

    #[test]
    fn schedule_errors_are_plain() {
        for bad in [
            json!({ "kind": "cron", "expr": "99 * * * *" }),
            json!({ "kind": "cron", "expr": "" }),
            json!({ "kind": "every", "everyMs": 1000 }),
            json!({ "kind": "at", "at": "tomorrow-ish" }),
            json!({ "kind": "event", "source": "mcp-events", "options": {} }),
            json!({ "kind": "stream", "command": ["tail"] }),
            json!({ "kind": "nope" }),
        ] {
            assert!(schedule_from_json(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_time_zone_is_checked_for_every_kind_of_schedule() {
        for tz in [json!("Mars/X"), json!(5)] {
            for mut s in [json!({ "kind": "every", "everyMs": 900_000 }), json!({ "kind": "at", "at": "2030-01-02T03:04:05Z" }), json!({ "kind": "cron", "expr": "0 9 * * *" })] {
                s["tz"] = tz.clone();
                let e = schedule_from_json(&s).unwrap_err();
                assert!(e.contains("time zone"), "{s}: {e}");
                assert_ne!(tr_message(&e), e);
            }
        }
        // a zone elsewhere changes nothing about an interval or an exact moment, but it does about a wall-clock time
        let far = if local_offset() == "+14:00" { "Pacific/Honolulu" } else { "Pacific/Kiritimati" };
        assert!(schedule_from_json(&json!({ "kind": "every", "everyMs": 900_000, "tz": far })).is_ok());
        assert!(schedule_from_json(&json!({ "kind": "at", "at": "2030-01-02T03:04:05Z", "tz": far })).is_ok());
        assert!(schedule_from_json(&json!({ "kind": "at", "at": "2030-01-02T03:04", "tz": far })).is_err());
    }

    #[test]
    fn a_permission_an_automation_cannot_have_is_refused() {
        for bad in [json!({ "yolo": true }), json!({ "executeAll": true }), json!({ "editProject": true, "readAll": 1 }), json!({ "a\u{202E}b": true })] {
            let e = permissions_from_json(&bad).unwrap_err();
            assert!(tr_message(&e) != e && !e.contains('\u{202E}'), "{bad}: {e}");
        }
        assert_eq!(permissions_from_json(&json!({ "yolo": false, "executeAll": null })).unwrap(), None, "off is what it gets");
    }

    #[test]
    fn active_hours_map() {
        assert_eq!(active_hours_from_json(&json!({ "start": "09:00", "end": "18:00" })).unwrap().as_deref(), Some("09:00-18:00"));
        assert_eq!(active_hours_from_json(&json!({ "start": "09:00", "end": "24:00" })).unwrap().as_deref(), Some("09:00-00:00"));
        assert!(active_hours_from_json(&json!({ "start": "9", "end": "x" })).is_err());
        assert_eq!(active_hours_to_json("09:00-00:00", None).unwrap()["end"], "24:00");
    }

    #[test]
    fn permissions_default_to_read_only() {
        assert_eq!(permissions_from_json(&json!({ "editProject": false })).unwrap(), None);
        let p = permissions_from_json(&json!({ "editProject": true, "network": true })).unwrap().unwrap();
        assert!(p.read_project && p.edit_project && p.network && !p.execute_safe && !p.yolo);
        assert_eq!(permissions_to_json(&None)["editProject"], false);
    }

    #[test]
    fn job_shape() {
        let a = Automation {
            id: "j1".into(),
            name: "Daily".into(),
            enabled: true,
            schedule: Schedule::Cron { expr: "0 9 * * *".into() },
            prompt: "summarise".into(),
            agent_profile_id: None,
            target: parse_target("groq/llama"),
            cwd: Some("/tmp".into()),
            delivery: Delivery::None,
            active_hours: Some("08:00-22:00".into()),
            allow_silent: true,
            last_run_at: None,
            // 09:00 local: inside the active hours, so it is the next run shown
            next_run_at: local_wall_ms(&Local, Local::now().date_naive().and_hms_opt(9, 0, 0).unwrap()),
            last_result: None,
            permissions: None,
            webhook_secret: None,
        };
        let run = AutomationRun {
            id: "r1".into(),
            automation_id: "j1".into(),
            automation_name: "Daily".into(),
            started_at: 10,
            finished_at: 20,
            duration_ms: 10,
            status: "error".into(),
            trigger: "manual".into(),
            error: Some("boom".into()),
            summary: None,
            session_id: None,
            model: None,
            tokens: 0,
            delivered: false,
            delivery_error: None,
        };
        let st = run_state(&a, &[&run], None);
        let j = job_json(&a, &Meta { created_at_ms: 1, updated_at_ms: 2, ..Default::default() }, &st, "isolated", None);
        assert_eq!(j["payload"]["message"], "summarise");
        assert_eq!(j["payload"]["model"], "groq/llama");
        assert_eq!(j["schedule"]["kind"], "cron");
        assert_eq!(j["state"]["lastRunStatus"], "error");
        assert_eq!(j["state"]["lastError"], "boom");
        assert_eq!(j["state"]["consecutiveErrors"], 1);
        assert_eq!(j["nextRunAtMs"].as_i64(), a.next_run_at);
        assert_eq!(j["activeHours"]["start"], "08:00");
        assert_eq!(j["delivery"]["mode"], "none");
        let c = compact_json(&j);
        assert_eq!(c["scheduleKind"], "cron");
        assert_eq!(c["lastRunStatus"], "error");
    }

    fn chans() -> Vec<ChannelRef> {
        vec![
            ChannelRef { id: "c-off".into(), kind: "telegram", enabled: false },
            ChannelRef { id: "c-tg".into(), kind: "telegram", enabled: true },
            ChannelRef { id: "c-dc".into(), kind: "discord", enabled: true },
        ]
    }

    #[test]
    fn channel_delivery_resolves_platform_and_account() {
        let c = chans();
        // the UI names the platform: the enabled channel of that platform is picked
        assert_eq!(pick_channel(&c, Some("telegram"), None).unwrap().as_deref(), Some("c-tg"));
        // an explicit account wins
        assert_eq!(pick_channel(&c, Some("telegram"), Some("c-off")).unwrap().as_deref(), Some("c-off"));
        // a stored channel id still works
        assert_eq!(pick_channel(&c, Some("c-dc"), None).unwrap().as_deref(), Some("c-dc"));
        // an account left over from another platform does not win over the chosen platform
        assert_eq!(pick_channel(&c, Some("discord"), Some("c-tg")).unwrap().as_deref(), Some("c-dc"));
        // "last" / nothing = app notification
        assert_eq!(pick_channel(&c, Some("last"), None).unwrap(), None);
        assert_eq!(pick_channel(&c, None, None).unwrap(), None);
        // a platform without a channel and a deleted account say so
        assert!(pick_channel(&c, Some("slack"), None).unwrap_err().contains("no Slack channel"));
        assert!(pick_channel(&c, Some("telegram"), Some("gone")).unwrap_err().contains("no longer exists"));
        assert!(pick_channel(&c, Some("carrier-pigeon"), None).unwrap_err().contains("unknown channel"));
    }

    fn auto(delivery: Delivery, schedule: Schedule, enabled: bool) -> Automation {
        Automation {
            id: "j".into(),
            name: "n".into(),
            enabled,
            schedule,
            prompt: "p".into(),
            agent_profile_id: None,
            target: None,
            cwd: None,
            delivery,
            active_hours: None,
            allow_silent: true,
            last_run_at: None,
            next_run_at: None,
            last_result: None,
            permissions: None,
            webhook_secret: None,
        }
    }

    /// S2-174: the seeded automation's name in a `cron` event follows each window's language; other names are the
    /// user's own and go out once.
    #[test]
    fn cron_events_name_the_seeded_automation_in_each_windows_language() {
        let mut a = auto(Delivery::Notification, Schedule::Every { minutes: 30 }, true);
        a.id = "heartbeat".into();
        a.name = "Proactive check".into();
        let f = cron_frame("started", &a, json!({}));
        assert_eq!(f.payload_for(false)["job"]["name"], "Proactive check");
        assert_eq!(f.payload_for(true)["job"]["name"], "Proaktif kontrol");
        let own = cron_frame("finished", &auto(Delivery::Notification, Schedule::Every { minutes: 5 }, true), json!({}));
        assert!(own.other_language.is_none());
        assert_eq!(own.payload_for(true)["job"]["name"], "n");
    }

    #[test]
    fn channel_delivery_goes_out_as_platform_and_account() {
        let a = auto(Delivery::Channel { channel_id: "c-dc".into(), to: Some("#general".into()) }, Schedule::Every { minutes: 5 }, true);
        let mut j = job_json(&a, &Meta::default(), &RunState::default(), "isolated", None);
        wire_channel(&mut j, &chans());
        assert_eq!((j["delivery"]["channel"].clone(), j["delivery"]["accountId"].clone(), j["delivery"]["to"].clone()), (json!("discord"), json!("c-dc"), json!("#general")));
        // the merged patch keeps the account when only the recipient changes
        let m = merge_delivery(&a, Some(&json!({ "to": "#ops" })), &chans());
        assert_eq!((m["channel"].clone(), m["accountId"].clone(), m["to"].clone()), (json!("discord"), json!("c-dc"), json!("#ops")));
    }

    #[test]
    fn switching_delivery_mode_drops_the_old_fields() {
        let a = auto(Delivery::Webhook { url: "https://example.com/hook".into() }, Schedule::Every { minutes: 5 }, true);
        let m = merge_delivery(&a, Some(&json!({ "mode": "announce", "channel": "telegram" })), &chans());
        assert_eq!(m, json!({ "mode": "announce", "channel": "telegram" }), "the webhook URL must not become the chat recipient");
        let same = merge_delivery(&a, Some(&json!({ "mode": "webhook", "to": null })), &chans());
        assert_eq!(same, json!({ "mode": "webhook" }));
    }

    fn run_with(status: &str) -> AutomationRun {
        AutomationRun {
            id: "r".into(),
            automation_id: "j".into(),
            automation_name: "n".into(),
            started_at: 1,
            finished_at: 2,
            duration_ms: 1,
            status: status.into(),
            trigger: "manual".into(),
            error: None,
            summary: None,
            session_id: None,
            model: None,
            tokens: 0,
            delivered: false,
            delivery_error: None,
        }
    }

    #[test]
    fn stopped_runs_are_not_successes_or_errors() {
        assert_eq!(wire_status(&run_with("ok")), "ok");
        assert_eq!(wire_status(&run_with("error")), "error");
        assert_eq!(wire_status(&run_with("cancelled")), "skipped");
        let a = auto(Delivery::None, Schedule::Every { minutes: 5 }, true);
        let (stopped, err, ok) = (run_with("cancelled"), run_with("error"), run_with("ok"));
        // newest first: stopped, error, ok -> the last run was stopped, one error in a row
        let st = run_state(&a, &[&stopped, &err, &ok], None);
        assert_eq!((st.last_status, st.consecutive_errors), (Some("skipped"), 1));
        assert_eq!(stopped_text(true), "Bitmeden durduruldu.");
    }

    #[test]
    fn a_failed_delivery_is_reported_with_its_reason() {
        let a = auto(Delivery::Webhook { url: "https://example.invalid/hook".into() }, Schedule::Every { minutes: 5 }, true);
        let mut r = run_with("ok");
        r.delivery_error = Some("the webhook answered 500".into());
        let st = run_state(&a, &[&r], None);
        let j = state_json(&a, &st);
        assert_eq!(j["lastDeliveryStatus"], "not-delivered");
        assert_eq!(j["lastDeliveryError"], "the webhook answered 500");
        let ok = run_with("ok");
        assert!(state_json(&a, &run_state(&a, &[&ok], None)).get("lastDeliveryError").is_none());
    }

    #[test]
    fn next_run_skips_slots_outside_the_active_hours() {
        let mut a = auto(Delivery::None, Schedule::Every { minutes: 30 }, true);
        // a slot today at 05:00 local, window 09:00-10:00: the first slot shown is 09:00
        let five = Local::now().date_naive().and_hms_opt(5, 0, 0).unwrap();
        let five_ms = local_wall_ms(&Local, five).unwrap();
        a.next_run_at = Some(five_ms);
        a.active_hours = Some("09:00-10:00".into());
        let n = next_run_in_hours(&a).unwrap();
        let t = Local.timestamp_millis_opt(n).single().unwrap().time();
        assert_eq!(t.format("%H:%M").to_string(), "09:00");
        // no window, or a paused job: unchanged / none
        a.active_hours = None;
        assert_eq!(next_run_in_hours(&a), Some(five_ms));
        a.enabled = false;
        assert_eq!(next_run_in_hours(&a), None);
    }

    #[test]
    fn intervals_are_whole_minutes_and_cron_errors_plain() {
        assert!(matches!(schedule_from_json(&json!({ "kind": "every", "everyMs": 5_400_000 })), Ok(Schedule::Every { minutes: 90 })));
        let e = schedule_from_json(&json!({ "kind": "every", "everyMs": 90_000 })).unwrap_err();
        assert_eq!(e, "the interval must be a whole number of minutes");
        assert_eq!(tr_message(&e), "Aralık tam dakika olmalı (örneğin 2 dakika ya da 1,5 saat).");
        // the parser's English never reaches the user
        for bad in ["61 * * * *", "abc", "0 0 1 1 * 2030"] {
            let e = schedule_from_json(&json!({ "kind": "cron", "expr": bad })).unwrap_err();
            assert!(e.contains("is not a valid cron expression") && !e.contains("error"), "{e}");
            assert!(tr_message(&e).contains("geçerli bir cron ifadesi değil"), "{}", tr_message(&e));
        }
        // 30 February matches no date: refused, not saved as an automation that never runs
        let e = schedule_from_json(&json!({ "kind": "cron", "expr": "0 7 30 2 *" })).unwrap_err();
        assert!(e.contains("never runs"), "{e}");
        assert!(tr_message(&e).contains("hiç çalışmaz"));
        // S2-81: a per-second cron is refused (never saved as a job that starts a model run every second)
        for fast in ["* * * * * *", "*/5 * * * * *"] {
            let e = schedule_from_json(&json!({ "kind": "cron", "expr": fast })).unwrap_err();
            assert!(e.contains("more than once a minute") || e.contains("is not a valid cron expression"), "{fast}: {e}");
            assert!(!tr_message(&e).contains("minute"), "{}", tr_message(&e));
        }
        assert!(schedule_from_json(&json!({ "kind": "cron", "expr": "* * * * *" })).is_ok(), "once a minute is allowed");
        assert_eq!(
            tr_message("'* * * * * *' runs more than once a minute; the shortest schedule is once a minute"),
            "'* * * * * *' dakikada birden çok çalışır; en sık zamanlama dakikada bir kezdir."
        );
    }

    #[test]
    fn the_seeded_heartbeat_name_follows_the_language() {
        let mut a = auto(Delivery::Notification, Schedule::Every { minutes: 60 }, false);
        (a.id, a.name) = ("heartbeat".into(), "Proactive check".into());
        let mut job = json!({ "name": a.name });
        localize_seeded_name(&mut job, &a, true);
        assert_eq!(job["name"], "Proaktif kontrol");
        let mut job = json!({ "name": a.name });
        localize_seeded_name(&mut job, &a, false);
        assert_eq!(job["name"], "Proactive check");
        a.name = "My check".into();
        let mut job = json!({ "name": a.name });
        localize_seeded_name(&mut job, &a, true);
        assert_eq!(job["name"], "My check", "a name the user chose stays");
    }

    #[test]
    fn turkish_messages_keep_the_variable_part() {
        assert_eq!(tr_message("cron job not found: abc"), "Otomasyon bulunamadı: abc");
        assert_eq!(tr_message("'tomorrow' is not a valid date and time"), "'tomorrow' geçerli bir tarih ve saat değil.");
        assert_eq!(tr_message("the prompt is required"), "İstem gerekli.");
        assert_eq!(tr_message("something new"), "something new");
        // a pattern never matches a message shorter than its fixed parts
        assert_eq!(tr_lookup(&[("ab{}ba", "x{}")], "aba"), None);
        assert_eq!(tr_lookup(&[("ab{}ba", "x{}")], "abba").as_deref(), Some("x"));
    }

    #[test]
    fn time_zones_other_than_the_computers_are_refused() {
        for tz in ["", "local", "user", " Local "] {
            assert!(is_local_zone(tz), "{tz}");
        }
        // a made-up name is not taken for this computer's zone
        for (made_up, key) in [("Mars/Olympus", "tz"), ("Europe/Istanbull", "tz")] {
            let e = schedule_from_json(&json!({ "kind": "cron", "expr": "0 9 * * *", key: made_up })).unwrap_err();
            assert_eq!(e, format!("there is no time zone named '{made_up}'"));
            assert_eq!(tr_message(&e), format!("'{made_up}' adında bir saat dilimi yok."));
        }
        assert!(active_hours_from_json(&json!({ "start": "09:00", "end": "18:00", "timezone": "Mars/Olympus" })).unwrap_err().contains("no time zone"));
        // UTC+14 and UTC-12 cannot both be this computer's zone
        let far = ["Pacific/Kiritimati", "Etc/GMT+12"].into_iter().find(|z| !is_local_zone(z)).expect("one zone is foreign");
        let e = schedule_from_json(&json!({ "kind": "cron", "expr": "0 9 * * *", "tz": far })).unwrap_err();
        assert!(e.starts_with("the schedule runs in this computer's time zone (UTC"), "{e}");
        assert!(tr_message(&e).starts_with("Zamanlama bu bilgisayarın saat diliminde (UTC"), "{}", tr_message(&e));
        assert!(schedule_from_json(&json!({ "kind": "cron", "expr": "0 9 * * *", "tz": "local" })).is_ok());
        let e = active_hours_from_json(&json!({ "start": "09:00", "end": "18:00", "timezone": far })).unwrap_err();
        assert!(e.starts_with("active hours follow"), "{e}");
        assert!(active_hours_from_json(&json!({ "start": "09:00", "end": "18:00", "timezone": "user" })).is_ok());
    }

    #[test]
    fn typed_text_is_bounded() {
        assert_eq!(clean_name("  Daily  ").unwrap(), "Daily");
        assert!(clean_name("   ").is_err());
        assert!(clean_name("two\nlines").unwrap_err().message.contains("line breaks"));
        assert!(clean_name(&"ş".repeat(MAX_NAME)).is_ok(), "the limit counts characters, not bytes");
        let e = clean_name(&"x".repeat(MAX_NAME + 1)).unwrap_err();
        assert_eq!(tr_message(&e.message), format!("Ad en fazla {MAX_NAME} karakter olabilir."));
        assert!(clean_description(&"d".repeat(MAX_DESCRIPTION + 1)).is_err());
        let mut a = auto(Delivery::None, Schedule::Every { minutes: 5 }, true);
        let e = apply_payload(&json!({ "kind": "agentTurn", "message": "p".repeat(MAX_PROMPT + 1) }), &mut a, &mut Meta::default(), false).unwrap_err();
        assert!(e.message.contains("at most"), "{}", e.message);
    }

    #[test]
    fn a_name_taken_from_the_prompt_follows_the_name_rules() {
        assert_eq!(name_from_prompt("\u{7}bell\u{1b}[31mred", false).as_deref(), Some("bell[31mred"));
        assert_eq!(name_from_prompt("\u{200B}\n\u{202E}\n  second line  \nthird", false).as_deref(), Some("second line"));
        assert_eq!(name_from_prompt(" \u{200B}\u{200D} \n", false), None);
        assert_eq!(name_from_prompt("Çalışma özeti 👩‍💻", false).as_deref(), Some("Çalışma özeti 👩‍💻"));
        // QA15-C 9: never the raw prompt when it shows a sign of a secret, on whatever line
        for secret in ["curl -u ali:swordfish h.invalid explain it", "Check the server\npassword: swordfish"] {
            assert_eq!(name_from_prompt(secret, false).as_deref(), Some("New automation"));
            assert_eq!(name_from_prompt(secret, true).as_deref(), Some("Yeni otomasyon"));
        }
        let long = name_from_prompt(&"word ".repeat(40), false).unwrap();
        assert!(long.ends_with('…') && long.chars().count() <= 60, "{long}");
        for bad in ["\u{200B}\u{200B}", "\u{200D}", "a\u{202E}b", "a\u{FEFF}b"] {
            assert!(clean_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(clean_name("👩‍💻 işler").unwrap(), "👩‍💻 işler", "emoji joiners stay");
    }

    #[test]
    fn a_webhook_address_is_checked_when_saved() {
        for bad in ["http://169.254.169.254/latest", "http://localhost:18964/", "http://127.0.0.1/x", "http://[::1]/", "http://10.0.0.1/", "http://2852039166/", "http://0/", "http://[::ffff:127.0.0.1]/", "http://x.localhost/"] {
            let e = check_webhook_url(bad).unwrap_err();
            assert_eq!(e.details.as_ref().and_then(|d| d["code"].as_str()), Some("private_network_url"), "{bad}");
            assert_ne!(tr_message(&e.message), e.message);
        }
        for bad in ["http:///etc/passwd", "ftp://example.com/", "https://user:pw@example.com/", "https://exa\u{202E}mple.com/", "https://"] {
            let e = check_webhook_url(bad).unwrap_err();
            assert_ne!(tr_message(&e.message), e.message, "{bad}");
        }
        assert!(check_webhook_url("https://example.com/hook?x=1").is_ok());
        assert_eq!(delivery_error_text("invalid: the webhook address is on this computer or a private network", true), "Webhook adresi bu bilgisayarda ya da özel bir ağda.");
        assert_eq!(delivery_error_text("the webhook answered 500", true), "the webhook answered 500");
        let gone = "model not found: lab/m. That provider is not set up in Polymind; pick another model.";
        assert_eq!(run_error_text(gone, true), "Bu modelin sağlayıcısı Polymind'de kurulu değil. Başka bir model seçin.");
        assert_eq!(run_error_text("boom", false), "boom");
    }

    #[test]
    fn odd_schedules_and_payloads_are_refused_with_a_text_in_both_languages() {
        let long = format!("0 9 * * {}", "1,".repeat(200));
        for bad in [
            json!({ "kind": "cron", "expr": "0 0 9 * * *" }),
            json!({ "kind": "cron", "expr": long }),
            json!({ "kind": "cron", "expr": "0 9 * * *", "tz": "../../etc" }),
            json!({ "kind": "cron", "expr": "0 9 * * *", "tz": 3 }),
            json!({ "kind": "every", "everyMs": 1e300 }),
        ] {
            let e = schedule_from_json(&bad).unwrap_err();
            assert_ne!(tr_message(&e), e, "{bad}");
        }
        assert!(schedule_from_json(&json!({ "kind": "every", "everyMs": 365i64 * 86_400_000 })).is_ok());
        for bad in [json!({ "timeoutSeconds": -100 }), json!({ "timeoutSeconds": "5" }), json!({ "thinking": "x".repeat(65) }), json!({ "model": 7 })] {
            let mut p = bad.clone();
            (p["kind"], p["message"]) = (json!("agentTurn"), json!("m"));
            let mut a = auto(Delivery::None, Schedule::Every { minutes: 5 }, true);
            let e = apply_payload(&p, &mut a, &mut Meta::default(), true).unwrap_err();
            assert_ne!(tr_message(&e.message), e.message, "{bad}");
        }
    }

    #[test]
    fn names_sort_in_alphabet_order() {
        let mut v = vec!["Zebra", "ılık su", "Çay", "izin", "Cam", "ISPARTA", "9 iş", "Dağ", "Éclair", "Ελλάδα"];
        v.sort_by_key(|s| name_key(s, true));
        assert_eq!(v, ["9 iş", "Cam", "Çay", "Dağ", "Éclair", "ılık su", "ISPARTA", "izin", "Zebra", "Ελλάδα"]);
        let mut v = vec!["Item", "Idea", "ice"];
        v.sort_by_key(|s| name_key(s, false));
        assert_eq!(v, ["ice", "Idea", "Item"]);
    }

    #[test]
    fn search_folds_turkish_dotted_i() {
        assert!(fold("ılık su").contains(&fold("ILIK")) && fold("ISPARTA").contains(&fold("ıSPARTA")));
        assert!(fold("İstanbul raporu").contains(&fold("istanbul")));
        assert!(fold("ISTANBUL").contains("istanbul"));
    }

    #[test]
    fn local_times_parse() {
        assert!(parse_at("2030-01-02T03:04").is_some());
        assert!(parse_at("2030-01-02 03:04").is_some());
        assert!(parse_at("2030-13-02T03:04").is_none());
    }

    #[test]
    fn preview_lists_next_runs() {
        let v = preview(&json!({ "schedule": { "kind": "every", "everyMs": 120_000 } })).unwrap();
        assert_eq!(v["ok"], true);
        let runs = v["nextRuns"].as_array().unwrap();
        assert_eq!(runs.len(), PREVIEW_COUNT);
        assert_eq!(runs[1].as_i64().unwrap() - runs[0].as_i64().unwrap(), 120_000);
        let v = preview(&json!({ "schedule": { "kind": "cron", "expr": "nope" } })).unwrap();
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().unwrap().contains("not a valid cron expression"));
    }
}
