//! In-app updates (`polymind.update.*`). The desktop shell supplies the updater (tauri-plugin-updater, signed releases on
//! GitHub); this module owns the state around it: when the last check ran, which version was skipped or snoozed, the
//! download progress, the "running tasks" warning before a restart and the "Updated to X" notice after it.
//!
//! * `status`: current state, no network.
//! * `check`: ask the update server; never an RPC error, a failed check is reported in `checkError`.
//! * `install`: download + verify + install (progress as `polymind.update.progress` events). Never restarts.
//! * `restart`: restart into the installed version; refused with `blocked:true` while tasks run unless `force`.
//! * `skip` / `snooze` / `setAuto` / `ackUpdated`: the user's choices (`skip: false` / `snooze: false` undo them).
//!
//! Nothing here installs without a call from the user's click: checks only look.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ctx::{lk, AppUpdater, UiCtx, UpdateProgressFn};
use crate::wire::*;

const KV_STATE: &str = "polymind/update/state";
/// "Later" hides the popup for this long, per version.
pub(crate) const SNOOZE_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Release {
    pub version: String,
    pub notes: Option<String>,
}

/// What survives a restart.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Persist {
    pub skipped: Option<String>,
    pub snoozed: HashMap<String, i64>,
    pub last_checked: Option<i64>,
    /// `None` = never set = on.
    pub auto: Option<bool>,
    /// Newest release the last successful check found.
    pub available: Option<Release>,
    /// Installed but not yet running (waiting for a restart), then the "Updated to X" notice until acknowledged.
    pub installed: Option<Release>,
}

impl Persist {
    pub fn auto_on(&self) -> bool {
        self.auto.unwrap_or(true)
    }

    /// Should the popup / badge show for `version` right now?
    pub fn should_notify(&self, version: &str, now: i64) -> bool {
        self.skipped.as_deref() != Some(version) && self.snoozed.get(version).is_none_or(|until| *until <= now)
    }

    pub fn snooze(&mut self, version: &str, now: i64) {
        self.snoozed.retain(|_, until| *until > now);
        self.snoozed.insert(version.to_string(), now + SNOOZE_MS);
    }

    /// Undo "Later" for `version`: the popup may show again at once.
    pub fn unsnooze(&mut self, version: &str) {
        self.snoozed.remove(version);
    }

    pub fn skip(&mut self, version: &str, skip: bool) {
        if skip {
            self.skipped = Some(version.to_string());
        } else if self.skipped.as_deref() == Some(version) {
            self.skipped = None;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Downloading,
    Ready,
    Restarting,
    Failed,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Downloading => "downloading",
            Phase::Ready => "ready",
            Phase::Restarting => "restarting",
            Phase::Failed => "failed",
        }
    }
}

/// Live state of the current install (not persisted).
#[derive(Debug, Clone)]
struct Runtime {
    phase: Phase,
    downloaded: u64,
    total: Option<u64>,
    version: Option<String>,
    error: Option<(String, String)>,
    check_error: Option<(String, String)>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self { phase: Phase::Idle, downloaded: 0, total: None, version: None, error: None, check_error: None }
    }
}

/// One runtime per server instance (keyed by the context's address): tests run several servers in one process.
fn runtimes() -> &'static Mutex<HashMap<usize, Runtime>> {
    static R: OnceLock<Mutex<HashMap<usize, Runtime>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

fn rt_key(ctx: &Arc<UiCtx>) -> usize {
    Arc::as_ptr(ctx) as usize
}

fn rt_get(ctx: &Arc<UiCtx>) -> Runtime {
    lk(runtimes()).get(&rt_key(ctx)).cloned().unwrap_or_default()
}

fn rt_set(ctx: &Arc<UiCtx>, f: impl FnOnce(&mut Runtime)) -> Runtime {
    let mut m = lk(runtimes());
    let r = m.entry(rt_key(ctx)).or_default();
    f(r);
    r.clone()
}

/// Turns a raw updater error into a stable code and the raw detail. The UI words the code in plain language.
pub(crate) fn classify_error(raw: &str) -> (&'static str, String) {
    let l = raw.to_ascii_lowercase();
    let code = if l.contains("signature") || l.contains("minisign") || l.contains("verif") {
        "signature"
    } else if l.contains("404") || l.contains("valid release json") || l.contains("not found") {
        "no_release"
    } else if l.contains("permission denied") || l.contains("os error 13") || l.contains("read-only") || l.contains("not permitted") {
        "permission"
    } else if l.contains("no space") || l.contains("disk full") || l.contains("os error 28") {
        "disk"
    } else if l.contains("error sending request")
        || l.contains("dns")
        || l.contains("connect")
        || l.contains("timed out")
        || l.contains("timeout")
        || l.contains("network")
        || l.contains("tls")
        || l.contains("certificate")
        || l.contains("unreachable")
    {
        "network"
    } else {
        "other"
    };
    let detail: String = raw.chars().filter(|c| !c.is_control()).take(240).collect();
    (code, detail)
}

/// Throttles progress events: one per whole percent (or per 256 KiB when the size is unknown) and at most every 120 ms,
/// but always the first and the last.
pub(crate) struct ProgressGate {
    last_pct: i64,
    last_at: i64,
    last_bytes: u64,
}

impl ProgressGate {
    pub fn new() -> Self {
        Self { last_pct: -1, last_at: i64::MIN / 2, last_bytes: 0 }
    }

    pub fn accept(&mut self, downloaded: u64, total: Option<u64>, at: i64) -> bool {
        let done = total.is_some_and(|t| t > 0 && downloaded >= t);
        let first = self.last_pct < 0 && self.last_bytes == 0;
        let (pct, moved) = match total {
            Some(t) if t > 0 => {
                let p = (downloaded.min(t) * 100 / t) as i64;
                (p, p != self.last_pct)
            }
            _ => (-1, downloaded.saturating_sub(self.last_bytes) >= 256 * 1024),
        };
        if !(done || first || (moved && at - self.last_at >= 120)) {
            return false;
        }
        self.last_pct = pct.max(self.last_pct);
        self.last_at = at;
        self.last_bytes = downloaded.max(1);
        true
    }
}

fn percent(downloaded: u64, total: Option<u64>) -> Value {
    match total {
        Some(t) if t > 0 => json!(downloaded.min(t) * 100 / t),
        _ => Value::Null,
    }
}

fn err_json(e: &Option<(String, String)>) -> Value {
    match e {
        Some((code, detail)) => json!({ "code": code, "detail": detail }),
        None => Value::Null,
    }
}

/// Serializes every load-change-save of the saved state: a skip and a finishing download (or two windows) at the same
/// time must not overwrite each other's change.
fn persist_lock() -> &'static tokio::sync::Mutex<()> {
    static L: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// A version string from the UI (skip / snooze): trimmed and bounded, so a bad client cannot grow the saved state.
fn version_param(p: &Value) -> Result<String, RpcError> {
    // Control characters are checked before trimming, so a trailing line break is refused too.
    match p.get("version").and_then(Value::as_str).filter(|v| !v.contains(char::is_control)).map(str::trim) {
        Some(v) if !v.is_empty() && v.len() <= 64 => Ok(v.to_string()),
        _ => Err(RpcError::invalid("version required")),
    }
}

/// Marks a claimed install as failed if the install future ends without finishing (a panic in the updater), so the
/// phase never stays "downloading" for the rest of the session.
struct InstallGuard {
    ctx: Arc<UiCtx>,
    armed: bool,
}

impl Drop for InstallGuard {
    fn drop(&mut self) {
        if self.armed {
            let rt = rt_set(&self.ctx, |r| {
                if r.phase == Phase::Downloading {
                    r.phase = Phase::Failed;
                    r.error = Some(("other".to_string(), DETAIL_STOPPED.to_string()));
                }
            });
            emit_progress(&self.ctx, &rt);
        }
    }
}

async fn load(ctx: &Arc<UiCtx>) -> Persist {
    match ctx.deps.store.kv_get(KV_STATE).await {
        Ok(Some(v)) => serde_json::from_value(v).unwrap_or_default(),
        _ => Persist::default(),
    }
}

async fn save(ctx: &Arc<UiCtx>, p: &Persist) {
    let _ = ctx.deps.store.kv_set(KV_STATE, &serde_json::to_value(p).unwrap_or(Value::Null)).await;
}

/// How many things would an app restart interrupt?
pub(crate) async fn running_tasks(ctx: &Arc<UiCtx>) -> Value {
    let chat = lk(&ctx.runs).values().filter(|r| !r.terminal_sent).count();
    let council = match super::super::polymind_council::dispatch(ctx, "polymind.council.runs", &json!({})).await {
        Some(Ok(v)) => v["runs"].as_array().map(|a| a.iter().filter(|r| r["running"] == true).count()).unwrap_or(0),
        _ => 0,
    };
    let recording = match super::super::feat_meetings::dispatch(ctx, "transcripts.status", &json!({})).await {
        Some(Ok(v)) => v["active"].as_array().map(|a| a.len()).unwrap_or(0),
        _ => 0,
    };
    let automation = ctx.deps.gateway.as_ref().map(|g| g.running_automations().len()).unwrap_or(0);
    json!({ "total": chat + council + recording + automation, "chat": chat, "council": council, "recording": recording, "automation": automation })
}

fn snapshot_of(p: &Persist, rt: &Runtime, current: &str, running: Value, now: i64) -> Value {
    let available = p.available.as_ref().filter(|a| a.version != current);
    // Installed and waiting for a restart (the running version is still the old one), or running it now: the notice.
    let waiting = p.installed.as_ref().filter(|i| i.version != current);
    let updated = p.installed.as_ref().filter(|i| i.version == current);
    // The server process outlives a "restart" only in the demo / tests: once the running version is the installed one,
    // the install is over.
    let phase = match rt.phase {
        Phase::Idle if waiting.is_some() => Phase::Ready,
        Phase::Ready | Phase::Restarting | Phase::Downloading if updated.is_some() => Phase::Idle,
        other => other,
    };
    let version = available.map(|a| a.version.as_str());
    json!({
        "supported": true,
        "current": current,
        "lastChecked": p.last_checked,
        "autoCheck": p.auto_on(),
        "available": available.is_some(),
        "version": version,
        "notes": available.and_then(|a| a.notes.clone()),
        "skippedVersion": p.skipped,
        "snoozedUntil": version.and_then(|v| p.snoozed.get(v)).filter(|u| **u > now),
        // The popup and the badges follow this flag.
        "notify": version.is_some_and(|v| p.should_notify(v, now)),
        "phase": phase.name(),
        "installVersion": rt.version.clone().or_else(|| waiting.map(|w| w.version.clone())),
        "progress": if phase == Phase::Downloading { json!({ "downloaded": rt.downloaded, "total": rt.total, "percent": percent(rt.downloaded, rt.total) }) } else { Value::Null },
        "error": err_json(&rt.error),
        "checkError": err_json(&rt.check_error),
        "running": running,
        "updated": updated.map(|u| json!({ "version": u.version, "notes": u.notes })),
    })
}

async fn snapshot(ctx: &Arc<UiCtx>, u: &Arc<dyn AppUpdater>) -> Value {
    let p = load(ctx).await;
    let rt = rt_get(ctx);
    let running = running_tasks(ctx).await;
    let current = u.current_version();
    snapshot_of(&p, &rt, &current, running, now())
}

/// Details this file writes itself (the updater's own texts stay as they are; the page words the code).
const DETAIL_STOPPED: &str = "The download stopped unexpectedly.";
const DETAIL_NO_RESTART: &str = "Polymind did not restart.";

fn detail_tr(detail: &str) -> Option<&'static str> {
    match detail {
        DETAIL_STOPPED => Some("İndirme beklenmedik biçimde durdu."),
        DETAIL_NO_RESTART => Some("Polymind yeniden başlamadı."),
        _ => None,
    }
}

/// The progress event: English, plus a Turkish copy of the error detail for Turkish windows (S2-174).
fn progress_frame(rt: &Runtime) -> crate::hub::OutFrame {
    let payload = json!({
        "phase": rt.phase.name(), "version": rt.version, "downloaded": rt.downloaded, "total": rt.total,
        "percent": percent(rt.downloaded, rt.total), "error": err_json(&rt.error),
    });
    crate::translate::in_both(crate::hub::OutFrame::new("polymind.update.progress", payload), false, |v| {
        if let Some(t) = v["error"]["detail"].as_str().and_then(detail_tr) {
            v["error"]["detail"] = json!(t);
        }
    })
}

fn emit_progress(ctx: &Arc<UiCtx>, rt: &Runtime) {
    ctx.emit(progress_frame(rt));
}

/// Something other than the install changed (a check, a skip, a snooze, the automatic-check switch, the notice): every
/// window reads the state again. Sent as the progress event without a `phase`, which the page takes as "ask again".
fn emit_choice(ctx: &Arc<UiCtx>, reason: &str) {
    ctx.emit_event("polymind.update.progress", json!({ "reason": reason }));
}

pub(crate) async fn dispatch(ctx: &Arc<UiCtx>, u: &Arc<dyn AppUpdater>, method: &str, p: &Value) -> RpcResult {
    match method {
        "polymind.update.status" => Ok(snapshot(ctx, u).await),
        "polymind.update.check" => check(ctx, u).await,
        "polymind.update.install" => install(ctx, u).await,
        "polymind.update.restart" => restart(ctx, u, p_bool(p, "force").unwrap_or(false)).await,
        "polymind.update.skip" => {
            let v = version_param(p)?;
            {
                let _g = persist_lock().lock().await;
                let mut st = load(ctx).await;
                st.skip(&v, p_bool(p, "skip").unwrap_or(true));
                save(ctx, &st).await;
            }
            emit_choice(ctx, "skip");
            Ok(snapshot(ctx, u).await)
        }
        "polymind.update.snooze" => {
            let v = version_param(p)?;
            {
                let _g = persist_lock().lock().await;
                let mut st = load(ctx).await;
                // `snooze: false` undoes "Later" (as `skip: false` undoes a skip)
                if p_bool(p, "snooze").unwrap_or(true) {
                    st.snooze(&v, now());
                } else {
                    st.unsnooze(&v);
                }
                save(ctx, &st).await;
            }
            emit_choice(ctx, "snooze");
            Ok(snapshot(ctx, u).await)
        }
        "polymind.update.setAuto" => {
            let on = p_bool(p, "enabled").ok_or_else(|| RpcError::invalid("enabled required"))?;
            {
                let _g = persist_lock().lock().await;
                let mut st = load(ctx).await;
                st.auto = Some(on);
                save(ctx, &st).await;
            }
            emit_choice(ctx, "auto");
            Ok(snapshot(ctx, u).await)
        }
        "polymind.update.ackUpdated" => {
            let _g = persist_lock().lock().await;
            let mut st = load(ctx).await;
            let current = u.current_version();
            if st.installed.as_ref().is_some_and(|i| i.version == current) {
                st.installed = None;
                save(ctx, &st).await;
                // The restart is over: a leftover "restarting" phase must not outlive the notice.
                if matches!(rt_get(ctx).phase, Phase::Restarting | Phase::Ready | Phase::Downloading) {
                    rt_set(ctx, |r| *r = Runtime::default());
                }
                emit_choice(ctx, "acknowledged");
            }
            drop(_g);
            Ok(snapshot(ctx, u).await)
        }
        _ => Err(RpcError::invalid("unknown update method")),
    }
}

async fn check(ctx: &Arc<UiCtx>, u: &Arc<dyn AppUpdater>) -> RpcResult {
    if matches!(rt_get(ctx).phase, Phase::Downloading | Phase::Restarting) {
        return Ok(snapshot(ctx, u).await);
    }
    let found = u.check().await;
    let _g = persist_lock().lock().await;
    let mut st = load(ctx).await;
    match found {
        Ok(info) => {
            st.last_checked = Some(now());
            st.available = info.available.map(|version| Release { version, notes: info.notes.filter(|n| !n.trim().is_empty()) });
            rt_set(ctx, |r| r.check_error = None);
        }
        Err(e) => {
            let (code, detail) = classify_error(&e);
            rt_set(ctx, |r| r.check_error = Some((code.to_string(), detail)));
        }
    }
    save(ctx, &st).await;
    drop(_g);
    emit_choice(ctx, "check");
    Ok(snapshot(ctx, u).await)
}

async fn install(ctx: &Arc<UiCtx>, u: &Arc<dyn AppUpdater>) -> RpcResult {
    let current = u.current_version();
    let saved = load(ctx).await;
    let Some(release) = saved.available.filter(|a| a.version != current) else {
        return Err(RpcError::invalid("There is no newer version to install. Check for updates first."));
    };
    // Already downloaded and waiting for a restart (a second window, a retry after the popup): nothing to fetch again.
    if saved.installed.as_ref().is_some_and(|i| i.version == release.version) && rt_get(ctx).phase != Phase::Failed {
        return Ok(snapshot(ctx, u).await);
    }
    // Claim the install in one step: two clicks (two windows) must not start two downloads.
    let rt = {
        let mut m = lk(runtimes());
        let r = m.entry(rt_key(ctx)).or_default();
        if matches!(r.phase, Phase::Downloading | Phase::Restarting) {
            return Err(RpcError::invalid("An update is already being installed."));
        }
        *r = Runtime { phase: Phase::Downloading, version: Some(release.version.clone()), ..Default::default() };
        r.clone()
    };
    emit_progress(ctx, &rt);
    let mut guard = InstallGuard { ctx: ctx.clone(), armed: true };

    let gate = Mutex::new(ProgressGate::new());
    let cb_ctx = ctx.clone();
    let cb: UpdateProgressFn = Arc::new(move |downloaded, total| {
        if !lk(&gate).accept(downloaded, total, now()) {
            return;
        }
        let rt = rt_set(&cb_ctx, |r| {
            r.downloaded = downloaded;
            r.total = total;
        });
        emit_progress(&cb_ctx, &rt);
    });
    let res = u.install(cb).await;
    guard.armed = false;
    match res {
        Ok(()) => {
            // Re-read: the download can take minutes, and a skip / snooze / auto-check choice made meanwhile must survive.
            {
                let _g = persist_lock().lock().await;
                let mut st = load(ctx).await;
                st.installed = Some(release);
                save(ctx, &st).await;
            }
            let rt = rt_set(ctx, |r| {
                r.phase = Phase::Ready;
                r.error = None;
                if let Some(t) = r.total {
                    r.downloaded = t;
                }
            });
            emit_progress(ctx, &rt);
        }
        Err(e) => {
            let (code, detail) = classify_error(&e);
            let rt = rt_set(ctx, |r| {
                r.phase = Phase::Failed;
                r.error = Some((code.to_string(), detail));
            });
            emit_progress(ctx, &rt);
        }
    }
    Ok(snapshot(ctx, u).await)
}

const RESTART_GRACE_SECS: u64 = 45;

async fn restart(ctx: &Arc<UiCtx>, u: &Arc<dyn AppUpdater>, force: bool) -> RpcResult {
    let st = load(ctx).await;
    let current = u.current_version();
    if !st.installed.as_ref().is_some_and(|i| i.version != current) {
        return Err(RpcError::invalid("No installed update is waiting for a restart."));
    }
    match rt_get(ctx).phase {
        Phase::Restarting => return Ok(snapshot(ctx, u).await),
        // A newer version is downloading over the waiting one: restarting now would cut it off half written.
        Phase::Downloading => return Err(RpcError::invalid("An update is still downloading. Restart when it is ready.")),
        _ => {}
    }
    let running = running_tasks(ctx).await;
    if running["total"].as_u64().unwrap_or(0) > 0 && !force {
        let mut snap = snapshot(ctx, u).await;
        snap["blocked"] = json!(true);
        return Ok(snap);
    }
    // Claim the restart in one step so a double click never schedules two relaunches.
    let claimed = {
        let mut m = lk(runtimes());
        let r = m.entry(rt_key(ctx)).or_default();
        if matches!(r.phase, Phase::Restarting | Phase::Downloading) {
            // Restarting already, or a download started while the running tasks were counted.
            None
        } else {
            r.phase = Phase::Restarting;
            r.error = None;
            Some(r.clone())
        }
    };
    let Some(rt) = claimed else { return Ok(snapshot(ctx, u).await) };
    emit_progress(ctx, &rt);
    let u2 = u.clone();
    // Let this reply and the event reach the window before the process goes away.
    let ctx2 = ctx.clone();
    let before = current.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(900)).await;
        u2.restart();
        // A real relaunch ends this process. If we are still here and still on the old version, the relaunch failed:
        // say so instead of showing "restarting" forever.
        tokio::time::sleep(std::time::Duration::from_secs(RESTART_GRACE_SECS)).await;
        if u2.current_version() == before && rt_get(&ctx2).phase == Phase::Restarting {
            let rt = rt_set(&ctx2, |r| {
                r.phase = Phase::Failed;
                r.error = Some(("other".to_string(), DETAIL_NO_RESTART.to_string()));
            });
            emit_progress(&ctx2, &rt);
        }
    });
    Ok(snapshot(ctx, u).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_and_snooze_decide_who_gets_the_popup() {
        let mut p = Persist::default();
        assert!(p.should_notify("1.2.0", 1_000));
        p.snooze("1.2.0", 1_000);
        assert!(!p.should_notify("1.2.0", 1_000 + SNOOZE_MS - 1), "still snoozed");
        assert!(p.should_notify("1.2.0", 1_000 + SNOOZE_MS), "snooze is over after 24 h");
        assert!(p.should_notify("1.3.0", 1_000), "a snooze is per version");
        p.skip("1.3.0", true);
        assert!(!p.should_notify("1.3.0", i64::MAX / 2), "a skipped version never nags");
        assert!(p.should_notify("1.4.0", 5), "a newer version is not skipped");
        p.skip("1.2.0", false);
        assert_eq!(p.skipped.as_deref(), Some("1.3.0"), "un-skipping another version changes nothing");
        p.skip("1.3.0", false);
        assert!(p.should_notify("1.3.0", 5));
    }

    #[test]
    fn snooze_forgets_expired_entries() {
        let mut p = Persist::default();
        p.snooze("1.0.1", 0);
        p.snooze("1.0.2", SNOOZE_MS + 5);
        assert!(!p.snoozed.contains_key("1.0.1"));
        assert!(p.snoozed.contains_key("1.0.2"));
    }

    #[test]
    fn automatic_checks_default_to_on() {
        let mut p = Persist::default();
        assert!(p.auto_on());
        p.auto = Some(false);
        assert!(!p.auto_on());
    }

    #[test]
    fn progress_events_are_throttled_but_first_and_last_always_pass() {
        let mut g = ProgressGate::new();
        assert!(g.accept(0, Some(1000), 0), "first");
        assert!(!g.accept(5, Some(1000), 10), "same percent, too soon");
        assert!(!g.accept(20, Some(1000), 50), "new percent but within 120 ms");
        assert!(g.accept(30, Some(1000), 200), "new percent after 120 ms");
        assert!(!g.accept(31, Some(1000), 900), "same percent later");
        assert!(g.accept(1000, Some(1000), 901), "finished always passes");
        let mut g = ProgressGate::new();
        assert!(g.accept(10, None, 0));
        assert!(!g.accept(1000, None, 500), "unknown total: wait for 256 KiB");
        assert!(g.accept(300_000, None, 1000));
    }

    #[test]
    fn progress_error_detail_follows_each_windows_language() {
        let mut rt = Runtime { phase: Phase::Failed, error: Some(("other".to_string(), DETAIL_NO_RESTART.to_string())), ..Runtime::default() };
        let f = progress_frame(&rt);
        assert_eq!(f.payload_for(false)["error"]["detail"], "Polymind did not restart.");
        assert_eq!(f.payload_for(true)["error"]["detail"], "Polymind yeniden başlamadı.");
        assert_eq!(f.payload_for(true)["error"]["code"], "other");
        rt.error = Some(("network".to_string(), "error sending request".to_string()));
        assert_eq!(progress_frame(&rt).payload_for(true)["error"]["detail"], "error sending request");
        rt.error = None;
        assert!(progress_frame(&rt).payload_for(true)["error"].is_null());
    }

    #[test]
    fn errors_are_classified_for_plain_wording() {
        assert_eq!(classify_error("error sending request for url (https://github.com/x)").0, "network");
        assert_eq!(classify_error("the signature could not be verified").0, "signature");
        assert_eq!(classify_error("Could not fetch a valid release JSON from the remote").0, "no_release");
        assert_eq!(classify_error("Permission denied (os error 13)").0, "permission");
        assert_eq!(classify_error("No space left on device (os error 28)").0, "disk");
        assert_eq!(classify_error("something odd").0, "other");
        assert!(classify_error(&"x\n".repeat(500)).1.len() <= 240);
    }

    #[test]
    fn snapshot_reports_notice_and_waiting_install() {
        let rel = |v: &str| Release { version: v.into(), notes: Some("Fixes".into()) };
        let mut p = Persist { available: Some(rel("1.1.0")), last_checked: Some(7), ..Default::default() };
        let s = snapshot_of(&p, &Runtime::default(), "1.0.0", json!({ "total": 0 }), 100);
        assert_eq!((s["available"].clone(), s["version"].clone(), s["notify"].clone()), (json!(true), json!("1.1.0"), json!(true)));
        p.snooze("1.1.0", 100);
        let s = snapshot_of(&p, &Runtime::default(), "1.0.0", json!({}), 200);
        assert_eq!((s["available"].clone(), s["notify"].clone()), (json!(true), json!(false)), "snoozed: still available, no popup");
        // installed, app not restarted yet
        p.installed = Some(rel("1.1.0"));
        let s = snapshot_of(&p, &Runtime::default(), "1.0.0", json!({}), 200);
        assert_eq!(s["phase"], "ready");
        // after the restart the running version is the installed one: the notice shows, the update is no longer "available"
        let s = snapshot_of(&p, &Runtime::default(), "1.1.0", json!({}), 200);
        assert_eq!((s["available"].clone(), s["phase"].clone(), s["updated"]["version"].clone()), (json!(false), json!("idle"), json!("1.1.0")));
        let restarting = Runtime { phase: Phase::Restarting, ..Runtime::default() };
        let s = snapshot_of(&p, &restarting, "1.1.0", json!({}), 200);
        assert_eq!(s["phase"], "idle", "a finished restart is not 'restarting' any more");
    }
}
