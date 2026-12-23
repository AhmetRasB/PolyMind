//! Polymind "logs", "debug" and "devices" screens: RPC adapter between the OpenClaw-protocol UI and the Polymind backend.
//! Owned by one feature; other code only calls `dispatch` / `METHODS` from `methods/mod.rs`.
//!
//! * Logs: `logs.tail` reads the in-memory ring that `crate::logcap` fills from the tracing output.
//! * Debug: `status` / `health` / `last-heartbeat` / `diagnostics.lanes` plus `polymind.debug.snapshot` (recent RPC
//!   errors, unknown methods, log counters) and `polymind.debug.call` (manual RPC, read-only methods only).
//! * Devices: `node.list` (this computer), `device.pair.list` / `system-presence` (the UI clients connected right now),
//!   `device.pair.remove` (disconnect one) and `device.pair.rename`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pm_types::SessionKind;
use serde_json::{json, Map, Value};

use crate::clients::{self, ClientInfo};
use crate::ctx::{lk, UiCtx};
use crate::logcap::{self, level_rank, TailQuery};
use crate::wire::*;

/// Methods this module answers (advertised in the hello frame). `status` and `health` are core methods that are
/// advertised already; this module only makes their answers richer.
pub const METHODS: &[&str] = &[
    "logs.tail",
    "diagnostics.lanes",
    "node.list",
    "device.pair.list",
    "device.pair.remove",
    "device.pair.rename",
    "system-presence",
    "last-heartbeat",
    "polymind.debug.snapshot",
    "polymind.debug.call",
];

/// `conn.rs` calls `logcap::note_rpc_ok` / `note_rpc_error` for every request it answers, and it is the only
/// transport that dispatches methods, so request tracking is part of every build of this server.
const RPC_TRACKING_INSTALLED: bool = true;
/// Most characters in a screen's label (the rename dialog has the same limit).
const DEVICE_LABEL_MAX: usize = 80;
const KV_DEVICE_LABELS: &str = "oc/device-labels";
const LOG_FILE_LABEL: &str = "Polymind (RAM)";
const SCOPES: [&str; 6] = ["operator.admin", "operator.read", "operator.write", "operator.approvals", "operator.pairing", "operator.talk.secrets"];
/// The id of the one node: this computer.
const LOCAL_NODE_ID: &str = "this-computer";

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "logs.tail" => logs_tail(p),
        "diagnostics.lanes" => lanes(ctx).await,
        "node.list" => node_list(ctx).await,
        "device.pair.list" => device_pair_list(ctx).await,
        "device.pair.remove" => device_pair_remove(ctx, p).await,
        "device.pair.rename" => device_pair_rename(ctx, p).await,
        "system-presence" => presence(ctx, p).await,
        "last-heartbeat" => Ok(heartbeat(ctx)),
        "status" => status(ctx).await,
        "health" => health(ctx).await,
        "polymind.debug.snapshot" => debug_snapshot(ctx),
        "polymind.debug.call" => debug_call(ctx, p).await,
        // The Debug overlay lists "working sessions" with `activeOnly`; the core list answers every session.
        "sessions.list" if p_bool(p, "activeOnly") == Some(true) => active_sessions(ctx, p).await,
        _ => return None,
    })
}

// ------------------------------------------------------------------------------------------------- logs

fn logs_tail(p: &Value) -> RpcResult {
    let q = TailQuery {
        cursor: p_u64(p, "cursor"),
        limit: p_u64(p, "limit").unwrap_or(500) as usize,
        max_bytes: p_u64(p, "maxBytes").unwrap_or(250_000) as usize,
        min_level: match p_str(p, "level") {
            None | Some("all") => None,
            Some(l) => Some(level_rank(l).ok_or_else(|| RpcError::invalid("level must be trace, debug, info, warn or error"))?),
        },
        search: p_str(p, "search").map(str::to_string),
    };
    let r = logcap::log_buffer().tail(&q);
    let mut out = json!({ "file": LOG_FILE_LABEL, "cursor": r.cursor, "size": r.size, "lines": r.lines });
    if r.truncated {
        out["truncated"] = json!(true);
    }
    if r.reset {
        out["reset"] = json!(true);
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------- lanes / runs

fn lane_of(kind: Option<&SessionKind>) -> &'static str {
    match kind {
        Some(SessionKind::SubChat) => "sub-chat",
        Some(SessionKind::SubAgent) => "sub-agent",
        Some(SessionKind::Compare) => "compare",
        Some(SessionKind::Team) => "team",
        _ => "chat",
    }
}

const LANE_ORDER: [&str; 5] = ["chat", "sub-chat", "sub-agent", "compare", "team"];

async fn session_lane(ctx: &UiCtx, session_id: &str) -> &'static str {
    match ctx.deps.store.get_session(session_id).await {
        Ok(Some(meta)) => lane_of(Some(&meta.kind)),
        _ => lane_of(None),
    }
}

/// `(run id, session id, lane)` for every engine run in flight.
async fn active_runs(ctx: &UiCtx) -> Vec<(String, String, &'static str)> {
    let mut lanes: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut out = Vec::new();
    for (run, session) in ctx.deps.engine.active_runs() {
        let lane = match lanes.get(&session) {
            Some(l) => *l,
            None => {
                let l = session_lane(ctx, &session).await;
                lanes.insert(session.clone(), l);
                l
            }
        };
        out.push((run, session, lane));
    }
    out.sort();
    out
}

async fn lanes(ctx: &Arc<UiCtx>) -> RpcResult {
    let runs = active_runs(ctx).await;
    let queued: Vec<(String, usize)> = lk(&ctx.queue).iter().map(|(s, q)| (s.clone(), q.len())).filter(|(_, n)| *n > 0).collect();
    let mut active: BTreeMap<&str, usize> = BTreeMap::new();
    let mut waiting: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, _, lane) in &runs {
        *active.entry(lane).or_default() += 1;
    }
    for (session, n) in queued {
        *waiting.entry(session_lane(ctx, &session).await).or_default() += n;
    }
    // A session runs one turn at a time: more messages for a busy session wait in its queue.
    let rows: Vec<Value> = LANE_ORDER
        .iter()
        .map(|lane| {
            let a = active.get(lane).copied().unwrap_or(0);
            json!({
                "lane": lane,
                "activeCount": a,
                "maxConcurrent": 1,
                "queuedCount": waiting.get(lane).copied().unwrap_or(0),
                "concurrencyScope": "session",
                "saturatedLaneCount": a,
            })
        })
        .collect();
    Ok(json!({ "ts": now(), "lanes": rows, "dynamic": null }))
}

// ------------------------------------------------------------------------------------------------- status / health

fn os_name() -> &'static str {
    std::env::consts::OS
}

fn host_name() -> String {
    sysinfo::System::host_name().ok().filter(|h| !h.trim().is_empty()).unwrap_or_else(|| "This computer".into())
}

async fn status(ctx: &Arc<UiCtx>) -> RpcResult {
    let runs = active_runs(ctx).await;
    let (errors, unknown, calls, failed) = logcap::rpc_error_snapshot(&ctx.boot_id);
    let buf = logcap::log_buffer();
    Ok(json!({
        "ok": true,
        "ts": now(),
        "uptimeMs": ctx.started.elapsed().as_millis() as u64,
        "version": ctx.cfg.server_version,
        "bootId": ctx.boot_id,
        "os": os_name(),
        "arch": std::env::consts::ARCH,
        "pid": std::process::id(),
        "host": host_name(),
        "connections": connected_clients(ctx).len(),
        "activeRuns": runs.len(),
        "runs": runs.iter().map(|(run, session, lane)| json!({ "runId": run, "sessionId": session, "lane": lane })).collect::<Vec<_>>(),
        "logs": { "captureInstalled": buf.layer_attached(), "buffered": buf.len(), "capacity": buf.capacity(), "levels": buf.level_counts() },
        "rpc": { "calls": calls, "failed": failed, "recentErrors": errors.len(), "unknownMethods": unknown.len() },
    }))
}

async fn health(ctx: &Arc<UiCtx>) -> RpcResult {
    let t0 = std::time::Instant::now();
    let store_ok = ctx.deps.store.kv_get("oc/health-probe").await.is_ok();
    let store_ms = t0.elapsed().as_millis() as u64;
    Ok(json!({
        "ok": store_ok,
        "ts": now(),
        "defaultAgentId": ctx.default_agent_id(),
        "uptimeMs": ctx.started.elapsed().as_millis() as u64,
        "components": {
            "store": { "ok": store_ok, "latencyMs": store_ms },
            "engine": { "ok": true, "activeRuns": ctx.deps.engine.active_runs().len() },
            "uiServer": { "ok": true, "connections": connected_clients(ctx).len() },
        },
    }))
}

fn heartbeat(ctx: &Arc<UiCtx>) -> Value {
    json!({
        "ts": now(),
        "ok": true,
        "uptimeMs": ctx.started.elapsed().as_millis() as u64,
        "tickIntervalMs": ctx.cfg.tick_interval_ms,
        "connections": connected_clients(ctx).len(),
        "activeRuns": ctx.deps.engine.active_runs().len(),
    })
}

// ------------------------------------------------------------------------------------------------- debug

/// A method is safe for the manual RPC box when its name says it only reads.
pub(crate) fn is_read_only(method: &str) -> bool {
    const EXACT: [&str; 12] = [
        "health", "status", "last-heartbeat", "system-presence", "system.info", "diagnostics.lanes", "logs.tail", "node.list",
        "device.pair.list", "models.list", "agents.list", "commands.list",
    ];
    if EXACT.contains(&method) {
        return true;
    }
    let lower = method.to_ascii_lowercase();
    if ["secret", "token", "password", "credential", "apikey", "setapikey", "polymind.debug.call"].iter().any(|w| lower.contains(w)) {
        return false;
    }
    let last = method.rsplit('.').next().unwrap_or(method);
    ["list", "get", "status", "describe", "search", "catalog", "effective", "history", "metadata", "snapshot", "schema", "info", "tail", "authStatus", "branches", "stat"].contains(&last)
}

fn read_only_methods(ctx: &UiCtx) -> Vec<String> {
    let mut v: Vec<String> = super::advertised_methods_for(ctx).into_iter().filter(|m| is_read_only(m)).map(str::to_string).collect();
    v.sort();
    v.dedup();
    v
}

fn debug_snapshot(ctx: &Arc<UiCtx>) -> RpcResult {
    let (errors, unknown, calls, failed) = logcap::rpc_error_snapshot(&ctx.boot_id);
    let buf = logcap::log_buffer();
    Ok(json!({
        "ts": now(),
        "uptimeMs": ctx.started.elapsed().as_millis() as u64,
        "version": ctx.cfg.server_version,
        "bootId": ctx.boot_id,
        "logs": {
            "captureInstalled": buf.layer_attached(),
            "buffered": buf.len(),
            "capacity": buf.capacity(),
            "dropped": buf.dropped(),
            "levels": buf.level_counts(),
        },
        "rpc": {
            "calls": calls,
            "failed": failed,
            // the connection loop (`conn.rs`) records every answered request, so tracking is always on
            // in this build; `calls` is 0 only until the first request finishes (this one counts after it returns)
            "tracked": RPC_TRACKING_INSTALLED,
            "errors": errors.iter().map(|e| json!({ "ts": e.ts_ms, "method": e.method, "code": e.code, "message": e.message })).collect::<Vec<_>>(),
            "unknownMethods": unknown.iter().map(|u| json!({ "method": u.method, "count": u.count, "firstAt": u.first_ms, "lastAt": u.last_ms })).collect::<Vec<_>>(),
        },
        "readOnlyMethods": read_only_methods(ctx),
    }))
}

/// The method name a failed request is logged under: a call through the manual call box names the method it called
/// (S2-138), so the Debug page does not list every such failure as `polymind.debug.call`.
pub(crate) fn logged_method(method: &str, params: &Value) -> String {
    match (method, p_str(params, "method").map(str::trim).filter(|m| !m.is_empty())) {
        ("polymind.debug.call", Some(inner)) => format!("{inner} (via polymind.debug.call)"),
        _ => method.to_string(),
    }
}

async fn debug_call(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let method = p_str(p, "method").ok_or_else(|| RpcError::invalid("method required"))?;
    if !is_read_only(method) {
        return Err(RpcError::invalid(format!("{method} can change data, so it is not available in the manual call box. Only read-only methods (list, get, status, ...) can be called here.")));
    }
    let params = match p.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(v @ Value::Object(_)) => v.clone(),
        Some(_) => return Err(RpcError::invalid("params must be a JSON object")),
    };
    let reply = Box::pin(super::dispatch(ctx, method, params)).await?;
    Ok(reply.payload)
}

/// `sessions.list` limited to sessions with a run in flight.
async fn active_sessions(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let mut inner = p.clone();
    if let Some(o) = inner.as_object_mut() {
        o.remove("activeOnly");
    }
    let mut payload = Box::pin(super::dispatch(ctx, "sessions.list", inner)).await?.payload;
    if let Some(list) = payload.get_mut("sessions").and_then(Value::as_array_mut) {
        list.retain(|s| s.get("hasActiveRun").and_then(Value::as_bool) == Some(true));
        let n = list.len();
        payload["count"] = json!(n);
        payload["totalCount"] = json!(n);
        payload["hasMore"] = json!(false);
        payload["nextOffset"] = Value::Null;
    }
    Ok(payload)
}

// ------------------------------------------------------------------------------------------------- devices

fn connected_clients(ctx: &UiCtx) -> Vec<ClientInfo> {
    clients::list(&ctx.boot_id)
}

async fn device_labels(ctx: &UiCtx) -> Map<String, Value> {
    match ctx.deps.store.kv_get(KV_DEVICE_LABELS).await {
        Ok(Some(Value::Object(m))) => m,
        _ => Map::new(),
    }
}

/// One entry per device (several tabs of one browser profile share an id): the earliest connection counts.
fn distinct_devices(list: Vec<ClientInfo>) -> Vec<(ClientInfo, usize)> {
    let mut out: Vec<(ClientInfo, usize)> = Vec::new();
    for c in list {
        match out.iter_mut().find(|(d, _)| d.device_id == c.device_id) {
            Some((_, n)) => *n += 1,
            None => out.push((c, 1)),
        }
    }
    out
}

fn mode_of(c: &ClientInfo) -> &str {
    if c.mode.is_empty() {
        "webchat"
    } else {
        &c.mode
    }
}

/// The name of a phone from the label `conn.rs` gave its session, in either language.
fn phone_of_label(label: &str) -> Option<&str> {
    label.strip_suffix(" (via relay)").or_else(|| label.strip_suffix(" (aktarıcı üzerinden)"))
}

/// A connected screen's name for a reader in `turkish` (or English). The stored label is in the language of the screen
/// itself, and a phone's has the name it connected with.
fn screen_label(ctx: &UiCtx, c: &ClientInfo, turkish: bool) -> String {
    if let (Some(name), "remote") = (phone_of_label(&c.label), c.mode.as_str()) {
        let name = clients::phone_name(&ctx.boot_id, &c.device_id).unwrap_or_else(|| name.to_string());
        return if turkish { format!("{name} (aktarıcı üzerinden)") } else { format!("{name} (via relay)") };
    }
    clients::label_for(c.display_name.as_deref(), c.user_agent.as_deref(), &c.platform, &c.mode, Some(if turkish { "tr" } else { "en" }))
}

/// Presence entries (as `clients.rs` builds them) with the screen names in the reader's language.
fn name_screens(ctx: &UiCtx, entries: &mut [Value], turkish: bool) {
    let screens = connected_clients(ctx);
    for e in entries {
        let Some(c) = screens.iter().find(|c| e["connectionId"] == c.conn_id.as_str()) else { continue };
        let label = screen_label(ctx, c, turkish);
        e["text"] = json!(if turkish { format!("{label} bağlandı") } else { format!("{label} connected") });
        e["host"] = json!(label);
    }
}

async fn device_pair_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let turkish = crate::translate::prefers_turkish(ctx);
    let labels = device_labels(ctx).await;
    let t = now();
    let paired: Vec<Value> = distinct_devices(connected_clients(ctx))
        .into_iter()
        .map(|(c, _)| {
            let mut d = json!({
                "deviceId": c.device_id,
                "displayName": screen_label(ctx, &c, turkish),
                "clientId": c.client_id,
                "clientMode": mode_of(&c),
                "platform": c.platform,
                "role": "operator",
                "roles": ["operator"],
                "scopes": SCOPES,
                "approvedAtMs": c.connected_at,
                "lastSeenAtMs": t,
                "connected": true,
                "tokens": [],
            });
            if let Some(ip) = &c.remote_ip {
                d["remoteIp"] = json!(ip);
            }
            if let Some(f) = &c.device_family {
                d["deviceFamily"] = json!(f);
            }
            if let Some(l) = labels.get(&c.device_id).and_then(Value::as_str) {
                d["operatorLabel"] = json!(l);
            }
            d
        })
        .collect();
    Ok(json!({ "pending": [], "paired": paired }))
}

async fn device_pair_remove(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "deviceId").ok_or_else(|| RpcError::invalid("deviceId required"))?;
    let n = clients::kick_device(&ctx.boot_id, id);
    if n == 0 {
        return Err(RpcError::invalid("this device is not connected any more"));
    }
    Ok(json!({ "deviceId": id, "removed": true, "disconnected": n }))
}

fn label_error(ctx: &UiCtx, en: &str, tr: &str) -> RpcError {
    RpcError::invalid(if crate::translate::prefers_turkish(ctx) { tr } else { en }).with_detail_code("DEVICE_LABEL_INVALID")
}

async fn device_pair_rename(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "deviceId").ok_or_else(|| RpcError::invalid("deviceId required"))?;
    // an empty label clears it; anything that is not a string is refused, so a broken call cannot erase a name
    let label = p.get("label").and_then(Value::as_str).map(str::trim).ok_or_else(|| label_error(ctx, "the label must be a string", "Ad metin olmalı."))?;
    if !label.is_empty() && pm_remote_proto::names::valid_name(label, DEVICE_LABEL_MAX).is_none() {
        return Err(label_error(ctx, "the label must be at most 80 characters, without line breaks or hidden characters", "Ad en fazla 80 karakter olabilir; satır sonu ya da gizli karakter içeremez."));
    }
    if !connected_clients(ctx).iter().any(|c| c.device_id == id) {
        return Err(RpcError::invalid("this device is not connected any more"));
    }
    let _g = ctx.pref_lock.lock().await;
    let mut labels = device_labels(ctx).await;
    let before = labels.get(id).cloned();
    if label.is_empty() {
        labels.remove(id);
    } else {
        labels.insert(id.to_string(), json!(label));
    }
    let changed = labels.get(id) != before.as_ref();
    ctx.deps.store.kv_set(KV_DEVICE_LABELS, &Value::Object(labels)).await?;
    if changed {
        // the Devices page of every other window reads the list again
        ctx.emit_event("device.pair.changed", json!({ "deviceId": id, "reason": "renamed", "ts": now() }));
    }
    Ok(json!({ "deviceId": id, "label": label }))
}

/// `system-presence`: the connected screens. `{ snapshot: true }` asks for the full-list form the UI's presence observer
/// keeps; the Devices page asks without it and gets a plain array.
async fn presence(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let turkish = crate::translate::prefers_turkish(ctx);
    if p_bool(p, "snapshot") == Some(true) {
        let mut v = clients::presence_reset(&ctx.boot_id, now(), false);
        if let Some(list) = v["presence"].as_array_mut() {
            name_screens(ctx, list, turkish);
        }
        return Ok(v);
    }
    let mut list: Vec<Value> = clients::presence_entries(&ctx.boot_id, now()).into_iter().map(|(_, e)| e).collect();
    name_screens(ctx, &mut list, turkish);
    Ok(Value::Array(list))
}

// ----------------------------------------------------------------- this computer (node.list)

struct HostFacts {
    cpu_count: usize,
    load: Option<[f64; 3]>,
    mem_total: u64,
    mem_free: u64,
    disk_total: u64,
    disk_free: u64,
    arch: String,
}

fn disk_for(path: &Path) -> (u64, u64) {
    let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else { return (0, 0) };
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    let probe = probe.canonicalize().unwrap_or(probe);
    disks
        .iter()
        .filter(|d| probe.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| (d.total_space(), d.available_space()))
        .unwrap_or((0, 0))
}

fn host_facts(data_dir: Option<PathBuf>) -> HostFacts {
    use sysinfo::{MemoryRefreshKind, RefreshKind, System};
    let sys = System::new_with_specifics(RefreshKind::nothing().with_memory(MemoryRefreshKind::everything())).ok();
    let path = data_dir.or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| PathBuf::from("/"));
    let (disk_total, disk_free) = disk_for(&path);
    HostFacts {
        cpu_count: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        load: System::load_average().ok().map(|l| [l.one, l.five, l.fifteen]),
        mem_total: sys.as_ref().map(|s| s.total_memory()).unwrap_or(0),
        mem_free: sys.as_ref().map(|s| s.available_memory()).unwrap_or(0),
        disk_total,
        disk_free,
        arch: System::cpu_arch(),
    }
}

async fn node_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let data_dir = ctx.cfg.data_dir.clone();
    let facts = tokio::task::spawn_blocking(move || host_facts(data_dir)).await.map_err(|e| RpcError::unavailable(e.to_string()))?;
    let t = now();
    let start = t - ctx.started.elapsed().as_millis() as i64;
    let mut caps = vec!["system", "file", "mcp"];
    if ctx.deps.router.list_providers().await.iter().any(|s| s.enabled && s.config.id == "ollama") {
        caps.push("local-inference");
    }
    let mut stats = json!({ "cpuCount": facts.cpu_count, "memoryTotalBytes": facts.mem_total, "memoryFreeBytes": facts.mem_free });
    if let Some(l) = facts.load {
        stats["loadAverage"] = json!(l);
    }
    if facts.disk_total > 0 {
        stats["diskTotalBytes"] = json!(facts.disk_total);
        stats["diskAvailableBytes"] = json!(facts.disk_free);
    }
    Ok(json!({
        "ts": t,
        "nodes": [{
            "nodeId": LOCAL_NODE_ID,
            "displayName": host_name(),
            "platform": os_name(),
            "version": ctx.cfg.server_version,
            "coreVersion": ctx.cfg.server_version,
            "clientId": "polymind",
            "clientMode": "node",
            "deviceFamily": facts.arch,
            "caps": caps,
            "commands": [],
            "paired": false,
            "connected": true,
            "connectedAtMs": start,
            "lastSeenAtMs": t,
            "hostStats": stats,
        }],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_classification() {
        for m in ["health", "status", "logs.tail", "node.list", "sessions.list", "config.get", "polymind.debug.snapshot", "models.authStatus", "sessions.groups.list", "tools.catalog", "chat.history", "polymind.skills.get"] {
            assert!(is_read_only(m), "{m} should be callable");
        }
        for m in ["chat.send", "config.set", "sessions.delete", "models.authSetApiKey", "polymind.debug.call", "device.pair.remove", "projects.remove", "approval.resolve", "polymind.accounts.token.get", "sessions.abort"] {
            assert!(!is_read_only(m), "{m} must not be callable");
        }
    }

    #[test]
    fn lanes_by_kind() {
        assert_eq!(lane_of(Some(&SessionKind::SubAgent)), "sub-agent");
        assert_eq!(lane_of(Some(&SessionKind::Chat)), "chat");
        assert_eq!(lane_of(None), "chat");
    }

    #[test]
    fn host_facts_are_real() {
        let f = host_facts(None);
        assert!(f.cpu_count >= 1 && f.mem_total > 0);
    }
}
