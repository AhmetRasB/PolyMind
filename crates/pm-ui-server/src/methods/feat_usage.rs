//! Polymind "usage" screens: RPC adapter between the OpenClaw-protocol UI and the Polymind backend.
//! Owned by one feature; other code only calls `dispatch` / `METHODS` from `methods/mod.rs`.
//!
//! Everything here is computed from the `UsageRecord`s the router writes (one per model attempt): tokens in/out,
//! requests, latency, success/failure, grouped per provider / model / session / day / source. There are no money
//! figures: the cost fields the page protocol carries are always zero and the page does not show them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use pm_types::{SessionMeta, UsageRecord};
use serde_json::{json, Map, Value};

use crate::ctx::UiCtx;
use crate::wire::{now, p_bool, p_str, p_str_list, p_u64, RpcError, RpcResult};

/// Methods this module answers (advertised in the hello frame).
pub const METHODS: &[&str] = &["usage.status", "sessions.usage", "sessions.usage.timeseries", "sessions.usage.logs"];

/// Most records one request reads (newest first).
const RECORD_LIMIT: usize = 200_000;
const PAGE_SIZE: usize = 50;
const UNATTRIBUTED: &str = "usage:unattributed:";
const DELETED: &str = "usage:deleted:";

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    match method {
        "usage.status" => Some(Ok(json!({ "updatedAt": now(), "providers": [] }))),
        "sessions.usage" => Some(sessions_usage(ctx, p).await),
        "sessions.usage.timeseries" => Some(timeseries(ctx, p).await),
        "sessions.usage.logs" => Some(logs(ctx, p).await),
        _ => None,
    }
}

// ------------------------------------------------------------------ calendar helpers

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn fmt_day(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn parse_day(s: &str) -> Option<i64> {
    let mut it = s.trim().split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    // the year is bounded so the day arithmetic can never overflow on odd input
    if it.next().is_some() || !(1..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let days = days_from_civil(y, m, d);
    // "2026-02-31" is not a day (it would silently become March 3)
    (civil_from_days(days) == (y, m, d)).then_some(days)
}

/// "UTC+3", "UTC-5:30", "UTC" -> minutes east of UTC.
fn parse_offset(s: &str) -> Option<i64> {
    let rest = s.trim().strip_prefix("UTC")?;
    if rest.is_empty() {
        return Some(0);
    }
    let sign = match rest.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let body = &rest[1..];
    let (h, m) = body.split_once(':').unwrap_or((body, "0"));
    let (h, m) = (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?);
    // real offsets are -12:00 ..= +14:00; anything else is not a time zone (and must not overflow)
    if !(0..=14).contains(&h) || !(0..=59).contains(&m) {
        return None;
    }
    Some(sign * (h * 60 + m))
}

/// Calendar of one request: minutes east of UTC used for every day / hour bucket.
#[derive(Clone, Copy)]
struct Cal {
    off_min: i64,
}

impl Cal {
    fn local_ms(&self, ts: i64) -> i64 {
        ts + self.off_min * 60_000
    }
    fn days(&self, ts: i64) -> i64 {
        self.local_ms(ts).div_euclid(86_400_000)
    }
    fn day(&self, ts: i64) -> String {
        fmt_day(self.days(ts))
    }
    fn hour(&self, ts: i64) -> usize {
        (self.local_ms(ts).div_euclid(3_600_000).rem_euclid(24)) as usize
    }
    fn weekday(&self, ts: i64) -> usize {
        (self.days(ts) + 4).rem_euclid(7) as usize
    }
}

// ------------------------------------------------------------------ aggregation primitives

#[derive(Default, Clone)]
struct Tot {
    input: u64,
    output: u64,
    requests: u64,
    errors: u64,
    /// Requests the user stopped before the model finished (not errors, S2-103).
    stopped: u64,
}

/// Was this request stopped by the user (Stop, a cancelled run) before the model finished?
fn is_stopped(r: &UsageRecord) -> bool {
    r.ok && r.error.as_deref() == Some(pm_router::USAGE_STOPPED)
}

impl Tot {
    fn add(&mut self, r: &UsageRecord) {
        self.input += r.input_tokens;
        self.output += r.output_tokens;
        self.requests += 1;
        if !r.ok {
            self.errors += 1;
        }
        if is_stopped(r) {
            self.stopped += 1;
        }
    }
    fn total(&self) -> u64 {
        self.input + self.output
    }
    /// The page's `CostUsageTotals`; the money fields exist for the wire format only and stay zero.
    fn json(&self) -> Value {
        json!({
            "input": self.input, "output": self.output, "cacheRead": 0, "cacheWrite": 0,
            "totalTokens": self.total(), "totalCost": 0, "inputCost": 0, "outputCost": 0,
            "cacheReadCost": 0, "cacheWriteCost": 0, "missingCostEntries": 0, "cacheUnmeasuredInput": 0,
            "requests": self.requests, "errors": self.errors, "stopped": self.stopped,
        })
    }
    fn with_date(&self, date: &str) -> Value {
        let mut v = self.json();
        v["date"] = json!(date);
        v["tokens"] = json!(self.total());
        v["cost"] = json!(0);
        v
    }
}

/// Latency of a set of requests. `timedMs` / `timedTokens` feed the page's tokens-per-minute figure: output tokens
/// over the time models were actually answering.
fn latency_of(recs: &[&UsageRecord]) -> Value {
    if recs.is_empty() {
        return Value::Null;
    }
    let mut durations: Vec<u64> = recs.iter().map(|r| r.duration_ms).collect();
    durations.sort_unstable();
    let ttft: Vec<u64> = recs.iter().filter_map(|r| r.ttft_ms).collect();
    let n = durations.len();
    let sum: u64 = durations.iter().sum();
    let p95 = durations[((n as f64 * 0.95).ceil() as usize).clamp(1, n) - 1];
    let timed: Vec<&&UsageRecord> = recs.iter().filter(|r| r.ok && r.output_tokens > 0 && r.duration_ms > 0).collect();
    let mut v = json!({
        "count": n, "avgMs": sum as f64 / n as f64, "p95Ms": p95,
        "minMs": durations[0], "maxMs": durations[n - 1],
        "timedMs": timed.iter().map(|r| r.duration_ms).sum::<u64>(),
        "timedTokens": timed.iter().map(|r| r.output_tokens).sum::<u64>(),
        "timedCost": 0,
    });
    if !ttft.is_empty() {
        v["avgTtftMs"] = json!(ttft.iter().sum::<u64>() as f64 / ttft.len() as f64);
    }
    v
}

fn with_date(mut v: Value, date: &str) -> Value {
    v["date"] = json!(date);
    v
}

struct SessionInfo {
    key: String,
    label: String,
    session_id: Option<String>,
    agent_id: Option<String>,
    channel: String,
    updated_at: i64,
    recs: Vec<UsageRecord>,
}

impl SessionInfo {
    fn tokens(&self) -> u64 {
        self.recs.iter().map(|r| r.input_tokens + r.output_tokens).sum()
    }
    fn errors(&self) -> u64 {
        self.recs.iter().filter(|r| !r.ok).count() as u64
    }
    fn providers(&self) -> BTreeSet<String> {
        self.recs.iter().map(|r| r.model.provider.clone()).collect()
    }
    fn models(&self) -> BTreeSet<String> {
        self.recs.iter().map(|r| r.model.model.clone()).collect()
    }
}

fn model_usage(recs: &[&UsageRecord], by_model: bool) -> Vec<Value> {
    let mut map: BTreeMap<(String, String), (u64, Tot)> = BTreeMap::new();
    for r in recs {
        let key = (r.model.provider.clone(), if by_model { r.model.model.clone() } else { String::new() });
        let e = map.entry(key).or_default();
        e.0 += 1;
        e.1.add(r);
    }
    let mut rows: Vec<_> = map.into_iter().collect();
    rows.sort_by(|a, b| b.1 .1.total().cmp(&a.1 .1.total()).then(a.0.cmp(&b.0)));
    rows.into_iter()
        .map(|((provider, model), (count, t))| {
            let mut v = json!({ "provider": provider, "count": count, "totals": t.json() });
            if by_model {
                v["model"] = json!(model);
            }
            v
        })
        .collect()
}

fn by_day<'a>(recs: impl Iterator<Item = &'a UsageRecord>, cal: Cal) -> BTreeMap<String, Vec<&'a UsageRecord>> {
    let mut m: BTreeMap<String, Vec<&UsageRecord>> = BTreeMap::new();
    for r in recs {
        m.entry(cal.day(r.created_at)).or_default().push(r);
    }
    m
}

fn tot_of(recs: &[&UsageRecord]) -> Tot {
    let mut t = Tot::default();
    for r in recs {
        t.add(r);
    }
    t
}

fn message_counts(recs: &[&UsageRecord]) -> Value {
    let errors = recs.iter().filter(|r| !r.ok).count();
    let stopped = recs.iter().filter(|r| is_stopped(r)).count();
    json!({ "total": recs.len(), "user": 0, "assistant": recs.len() - errors, "toolCalls": 0, "toolResults": 0, "errors": errors, "stopped": stopped })
}

fn day_message_counts(date: &str, recs: &[&UsageRecord]) -> Value {
    let mut v = message_counts(recs);
    v["date"] = json!(date);
    v
}

/// The per-session `usage` object (`SessionCostUsageSummary` on the page).
fn session_usage(s: &SessionInfo, cal: Cal) -> Value {
    let recs: Vec<&UsageRecord> = s.recs.iter().collect();
    let t = tot_of(&recs);
    let first = recs.iter().map(|r| r.created_at).min().unwrap_or(0);
    let last = recs.iter().map(|r| r.created_at).max().unwrap_or(0);
    let days = by_day(recs.iter().copied(), cal);
    let mut v = t.json();
    let mut daily_model: BTreeMap<(String, String, String), (u64, u64)> = BTreeMap::new();
    for r in &recs {
        let e = daily_model.entry((cal.day(r.created_at), r.model.provider.clone(), r.model.model.clone())).or_default();
        e.0 += r.input_tokens + r.output_tokens;
        e.1 += 1;
    }
    let obj = v.as_object_mut().expect("totals are an object");
    obj.insert("sessionId".into(), json!(s.session_id));
    obj.insert("firstActivity".into(), json!(first));
    obj.insert("lastActivity".into(), json!(last));
    obj.insert("durationMs".into(), json!((last - first).max(0)));
    obj.insert("activityDates".into(), json!(days.keys().collect::<Vec<_>>()));
    obj.insert("dailyBreakdown".into(), json!(days.iter().map(|(d, r)| tot_of(r).with_date(d)).collect::<Vec<_>>()));
    obj.insert("dailyMessageCounts".into(), json!(days.iter().map(|(d, r)| day_message_counts(d, r)).collect::<Vec<_>>()));
    obj.insert("messageCounts".into(), message_counts(&recs));
    obj.insert("toolUsage".into(), json!({ "totalCalls": 0, "uniqueTools": 0, "tools": [] }));
    obj.insert("modelUsage".into(), json!(model_usage(&recs, true)));
    obj.insert("latency".into(), latency_of(&recs));
    obj.insert(
        "dailyLatency".into(),
        json!(days
            .iter()
            .map(|(d, r)| with_date(latency_of(r), d))
            .collect::<Vec<_>>()),
    );
    obj.insert(
        "dailyModelUsage".into(),
        json!(daily_model
            .into_iter()
            .map(|((date, provider, model), (tokens, count))| json!({ "date": date, "provider": provider, "model": model, "tokens": tokens, "cost": 0, "count": count }))
            .collect::<Vec<_>>()),
    );
    v
}

fn session_entry(s: &SessionInfo, cal: Cal) -> Value {
    let mut by_model: HashMap<(&str, &str), u64> = HashMap::new();
    for r in &s.recs {
        *by_model.entry((r.model.provider.as_str(), r.model.model.as_str())).or_default() += 1;
    }
    let top = by_model.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).map(|(k, _)| k);
    let mut v = json!({
        "key": s.key,
        "label": s.label,
        "sessionId": s.session_id,
        "channel": s.channel,
        "updatedAt": s.updated_at,
        "usage": session_usage(s, cal),
    });
    if let Some(a) = &s.agent_id {
        v["agentId"] = json!(a);
    }
    if let Some((p, m)) = top {
        v["modelProvider"] = json!(p);
        v["model"] = json!(m);
    }
    v
}

// ------------------------------------------------------------------ loading

struct Loaded {
    cal: Cal,
    start_day: i64,
    end_day: i64,
    sessions: Vec<SessionInfo>,
}

fn source_label(src: &str) -> String {
    src.to_string()
}

fn deleted_label(tr: bool) -> String {
    if tr { "Silinmiş oturum" } else { "Deleted session" }.to_string()
}

fn unattributed_label(src: &str, tr: bool) -> String {
    if tr {
        format!("Oturumsuz ({})", source_label(src))
    } else {
        format!("No session ({})", source_label(src))
    }
}

/// Reads the records inside the requested dates and groups them per session. `selected_days` narrows the
/// records themselves (the page's day filter).
async fn load(ctx: &Arc<UiCtx>, p: &Value, apply_days: bool) -> Result<Loaded, RpcError> {
    let off_min = match p_str(p, "mode") {
        Some("utc") => 0,
        _ => p_str(p, "utcOffset").and_then(parse_offset).unwrap_or(0),
    };
    let cal = Cal { off_min };
    let today = cal.days(now());
    let (start_day, end_day) = match p_str(p, "range") {
        Some("all") => (days_from_civil(2000, 1, 1), today),
        Some(_) => (today - 29, today),
        None => {
            let end = p_str(p, "endDate").and_then(parse_day).unwrap_or(today);
            let start = p_str(p, "startDate").and_then(parse_day).unwrap_or(end - 29);
            (start.min(end), start.max(end))
        }
    };
    let selected_days: BTreeSet<String> = if apply_days { p_str_list(p, "selectedDays").into_iter().collect() } else { BTreeSet::new() };
    let store = &ctx.deps.store;
    let records = store.recent_usage(RECORD_LIMIT).await.map_err(|e| RpcError::unavailable(format!("usage records unavailable: {e}")))?;
    let metas: HashMap<String, SessionMeta> =
        store.list_sessions(None, true).await.unwrap_or_default().into_iter().map(|m| (m.id.clone(), m)).collect();
    let agents = ctx.load_agents().await;
    // The labels of sessions without a title of their own are read on the page: word them in the UI language.
    let tr = crate::translate::prefers_turkish(ctx);

    let mut groups: BTreeMap<String, SessionInfo> = BTreeMap::new();
    for r in records {
        let d = cal.days(r.created_at);
        if d < start_day || d > end_day {
            continue;
        }
        if !selected_days.is_empty() && !selected_days.contains(&fmt_day(d)) {
            continue;
        }
        let (key, label, sid, agent) = match r.session_id.as_deref() {
            Some(id) => match metas.get(id) {
                Some(m) => {
                    let agent = ctx.agent_id_of(m, &agents);
                    (ctx.key_of(m, &agents), m.title.clone(), Some(ctx.wire_session_id(id)), Some(agent))
                }
                None => (format!("{DELETED}{id}"), deleted_label(tr), None, None),
            },
            None => (format!("{UNATTRIBUTED}{}", r.source), unattributed_label(&r.source, tr), None, None),
        };
        let g = groups.entry(key.clone()).or_insert_with(|| SessionInfo {
            key,
            label,
            session_id: sid,
            agent_id: agent,
            channel: r.source.clone(),
            updated_at: 0,
            recs: vec![],
        });
        g.updated_at = g.updated_at.max(r.created_at);
        g.recs.push(r);
    }
    // The channel of a session is the source that sent most of its requests.
    for g in groups.values_mut() {
        let mut c: HashMap<&str, usize> = HashMap::new();
        for r in &g.recs {
            *c.entry(r.source.as_str()).or_default() += 1;
        }
        if let Some((s, _)) = c.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0))) {
            g.channel = s.to_string();
        }
        g.recs.sort_by_key(|r| r.created_at);
    }
    Ok(Loaded { cal, start_day, end_day, sessions: groups.into_values().collect() })
}

// ------------------------------------------------------------------ query language

struct Term {
    key: Option<String>,
    value: String,
}

fn split_terms(q: &str) -> Vec<Term> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let flush = |cur: &mut String, out: &mut Vec<Term>| {
        if cur.is_empty() {
            return;
        }
        let raw = std::mem::take(cur);
        match raw.split_once(':') {
            Some((k, v)) if !k.is_empty() => out.push(Term { key: Some(super::sessions::fold_with(k, false).0), value: v.trim_matches('"').to_string() }),
            _ => out.push(Term { key: None, value: raw.trim_matches('"').to_string() }),
        }
    };
    for ch in q.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                cur.push(ch);
            }
            c if c.is_whitespace() && !quoted => flush(&mut cur, &mut out),
            c => cur.push(c),
        }
    }
    flush(&mut cur, &mut out);
    out
}

fn parse_count(v: &str) -> Option<f64> {
    let v = v.trim().to_lowercase();
    let (num, mul) = if let Some(n) = v.strip_suffix('k') {
        (n.to_string(), 1_000.0)
    } else if let Some(n) = v.strip_suffix('m') {
        (n.to_string(), 1_000_000.0)
    } else {
        (v, 1.0)
    };
    num.parse::<f64>().ok().map(|n| n * mul)
}

/// Case and accents do not matter, and `İ` is an `i`: "model:OPENAİ" finds openai.
fn fold(s: &str) -> String {
    super::sessions::fold_with(s, true).0
}

/// A filter term the query language does not understand, in the reader's language.
enum QueryWarning<'a> {
    MissingValue(&'a str),
    UnknownFilter(&'a str),
    UnknownHas(&'a str),
    BadNumber(&'a str),
}

impl QueryWarning<'_> {
    fn text(&self, tr: bool) -> String {
        let clip = |s: &str| s.chars().take(60).collect::<String>();
        match (self, tr) {
            (Self::MissingValue(k), false) => format!("Missing value for {k}"),
            (Self::MissingValue(k), true) => format!("{k} filtresinin değeri eksik"),
            (Self::UnknownFilter(k), false) => format!("Unknown filter: {}", clip(k)),
            (Self::UnknownFilter(k), true) => format!("Bilinmeyen filtre: {}", clip(k)),
            (Self::UnknownHas(v), false) => format!("Unknown has:{}", clip(v)),
            (Self::UnknownHas(v), true) => format!("Bilinmeyen değer: has:{}", clip(v)),
            (Self::BadNumber(k), false) => format!("Invalid number for {k}"),
            (Self::BadNumber(k), true) => format!("{k} filtresinde geçersiz sayı"),
        }
    }
}

/// Returns the matching sessions and the warnings for terms that were not understood (in Turkish when `tr`).
fn filter_sessions(sessions: Vec<SessionInfo>, query: &str, tr: bool) -> (Vec<SessionInfo>, Vec<String>) {
    let terms = split_terms(query);
    if terms.is_empty() {
        return (sessions, vec![]);
    }
    let mut warnings = vec![];
    // multi-value keys: any of the values of the same key matches
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut single: Vec<(String, String)> = vec![];
    for t in &terms {
        let v = fold(&t.value);
        match t.key.as_deref() {
            None => single.push((String::new(), v)),
            Some(k @ ("channel" | "provider" | "model" | "tool")) => {
                if v.is_empty() {
                    warnings.push(QueryWarning::MissingValue(k).text(tr));
                } else {
                    grouped.entry(k.to_string()).or_default().push(v);
                }
            }
            Some(k @ ("agent" | "chat" | "label" | "key" | "session" | "id" | "has" | "mintokens" | "maxtokens" | "minmessages" | "maxmessages")) => {
                if v.is_empty() {
                    warnings.push(QueryWarning::MissingValue(k).text(tr));
                } else {
                    single.push((k.to_string(), v));
                }
            }
            Some(k) => warnings.push(QueryWarning::UnknownFilter(k).text(tr)),
        }
    }
    for (k, v) in &single {
        match k.as_str() {
            "has" if !["errors", "tools", "context", "usage", "model", "provider"].contains(&v.as_str()) => warnings.push(QueryWarning::UnknownHas(v).text(tr)),
            "mintokens" | "maxtokens" | "minmessages" | "maxmessages" if parse_count(v).is_none() => warnings.push(QueryWarning::BadNumber(k).text(tr)),
            _ => {}
        }
    }
    let keep = |s: &SessionInfo| -> bool {
        for (k, v) in &single {
            let ok = match k.as_str() {
                "" => fold(&s.label).contains(v.as_str()) || fold(&s.key).contains(v.as_str()),
                "agent" => fold(s.agent_id.as_deref().unwrap_or("")).contains(v.as_str()),
                "chat" => false,
                "label" => fold(&s.label).contains(v.as_str()),
                "key" | "session" | "id" => fold(&s.key).contains(v.as_str()) || fold(s.session_id.as_deref().unwrap_or("")).contains(v.as_str()),
                "has" => match v.as_str() {
                    "errors" => s.errors() > 0,
                    "tools" | "context" => false,
                    "usage" | "model" | "provider" => !s.recs.is_empty(),
                    _ => true,
                },
                "mintokens" => parse_count(v).is_none_or(|n| s.tokens() as f64 >= n),
                "maxtokens" => parse_count(v).is_none_or(|n| s.tokens() as f64 <= n),
                "minmessages" => parse_count(v).is_none_or(|n| s.recs.len() as f64 >= n),
                "maxmessages" => parse_count(v).is_none_or(|n| s.recs.len() as f64 <= n),
                _ => true,
            };
            if !ok {
                return false;
            }
        }
        for (k, vals) in &grouped {
            let any = vals.iter().any(|v| match k.as_str() {
                "channel" => s.recs.iter().any(|r| fold(&r.source).contains(v.as_str())),
                "provider" => s.providers().iter().any(|p| fold(p).contains(v.as_str())),
                "model" => s.models().iter().any(|m| fold(m).contains(v.as_str())),
                _ => false,
            });
            if !any {
                return false;
            }
        }
        true
    };
    (sessions.into_iter().filter(keep).collect(), warnings)
}

// ------------------------------------------------------------------ sessions.usage

fn sort_sessions(rows: &mut [&SessionInfo], sort: &str, asc: bool) {
    let val = |s: &SessionInfo| -> i64 {
        match sort {
            "tokens" | "cost" => s.tokens() as i64,
            "messages" => s.recs.len() as i64,
            "errors" => s.errors() as i64,
            _ => s.updated_at,
        }
    };
    rows.sort_by(|a, b| {
        let o = val(b).cmp(&val(a)).then(b.updated_at.cmp(&a.updated_at)).then(a.key.cmp(&b.key));
        if asc {
            o.reverse()
        } else {
            o
        }
    });
}

fn counts_json(m: &BTreeMap<String, u64>) -> Value {
    Value::Object(m.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>())
}

async fn sessions_usage(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    // Day-filtered records feed the table, totals and aggregates; the calendar (costDaily) always sees every day.
    let loaded = load(ctx, p, true).await?;
    let all_days = if p_str_list(p, "selectedDays").is_empty() { None } else { Some(load(ctx, p, false).await?) };
    let cal = loaded.cal;
    let (start_day, end_day) = (loaded.start_day, loaded.end_day);

    let agent = p_str(p, "agentId").map(str::to_lowercase);
    let by_agent = |s: &SessionInfo| agent.as_ref().is_none_or(|a| s.agent_id.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(a)));
    let single_key = p_str(p, "key").map(str::to_string);
    let query = p_str(p, "query").unwrap_or("").to_string();

    let unfiltered: Vec<SessionInfo> = loaded.sessions.into_iter().filter(by_agent).collect();
    let unfiltered_count = unfiltered.len();
    let calendar_sessions: Option<Vec<SessionInfo>> = all_days.map(|l| l.sessions.into_iter().filter(by_agent).collect());

    // filter options come from every session before the query is applied
    let mut counts: BTreeMap<&str, BTreeMap<String, u64>> = BTreeMap::new();
    for s in &unfiltered {
        let mut vals: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        if let Some(a) = &s.agent_id {
            vals.entry("agent").or_default().insert(a.clone());
        }
        for r in &s.recs {
            vals.entry("channel").or_default().insert(r.source.clone());
            vals.entry("provider").or_default().insert(r.model.provider.clone());
            vals.entry("model").or_default().insert(r.model.model.clone());
        }
        for (k, set) in vals {
            for v in set {
                *counts.entry(k).or_default().entry(v).or_default() += 1;
            }
        }
    }
    for k in ["agent", "channel", "provider", "model", "tool"] {
        counts.entry(k).or_default();
    }

    let (matched, warnings) = if let Some(k) = &single_key {
        (unfiltered.into_iter().filter(|s| &s.key == k).collect::<Vec<_>>(), vec![])
    } else {
        filter_sessions(unfiltered, &query, crate::translate::prefers_turkish(ctx))
    };
    let selected: BTreeSet<String> = p_str_list(p, "selectedSessions").into_iter().collect();
    let scoped: Vec<&SessionInfo> = matched.iter().filter(|s| selected.is_empty() || selected.contains(&s.key)).collect();

    // ---- table page
    let mut roster: Vec<&SessionInfo> = matched.iter().collect();
    sort_sessions(&mut roster, p_str(p, "sort").unwrap_or("recent"), p_str(p, "sortDirection") == Some("asc"));
    let offset = p_u64(p, "offset").unwrap_or(0) as usize;
    let limit = p_u64(p, "limit").map(|l| l as usize).unwrap_or(PAGE_SIZE);
    let page: Vec<Value> = roster.iter().skip(offset).take(limit).map(|s| session_entry(s, cal)).collect();

    // ---- totals / aggregates over the scoped records
    let recs: Vec<&UsageRecord> = scoped.iter().flat_map(|s| s.recs.iter()).collect();
    let totals = tot_of(&recs);
    let aggregates = aggregates_of(&scoped, &recs, cal);

    // calendar: every day, scoped to the same sessions (the page keeps the chart steady while days are picked)
    let cal_owned: Vec<UsageRecord> = match &calendar_sessions {
        Some(all) => {
            let (m, _) = filter_sessions(all.iter().map(clone_info).collect(), &query, false);
            m.into_iter().filter(|s| selected.is_empty() || selected.contains(&s.key)).flat_map(|s| s.recs).collect()
        }
        None => vec![],
    };
    let cal_recs: Vec<&UsageRecord> = if calendar_sessions.is_some() { cal_owned.iter().collect() } else { recs.clone() };
    let mut aggregates = aggregates;
    if calendar_sessions.is_some() {
        let days = by_day(cal_recs.iter().copied(), cal);
        aggregates["costDaily"] = json!(days.iter().map(|(d, r)| tot_of(r).with_date(d)).collect::<Vec<_>>());
        aggregates["modelDaily"] = model_daily(&cal_recs, cal);
    }

    // ---- overview
    let mut hour_tokens = vec![0u64; 24];
    let mut weekday_tokens = vec![0u64; 7];
    let mut hourly_messages = vec![0u64; 24];
    let mut hourly_errors = vec![0u64; 24];
    for r in &recs {
        let t = r.input_tokens + r.output_tokens;
        hour_tokens[cal.hour(r.created_at)] += t;
        weekday_tokens[cal.weekday(r.created_at)] += t;
        hourly_messages[cal.hour(r.created_at)] += 1;
        if !r.ok {
            hourly_errors[cal.hour(r.created_at)] += 1;
        }
    }
    let mut duration_ms = 0u64;
    let mut duration_count = 0u64;
    for s in &scoped {
        let first = s.recs.iter().map(|r| r.created_at).min().unwrap_or(0);
        let last = s.recs.iter().map(|r| r.created_at).max().unwrap_or(0);
        if last > first {
            duration_ms += (last - first) as u64;
            duration_count += 1;
        }
    }
    let table_tokens: u64 = matched.iter().map(SessionInfo::tokens).sum();
    let table_errors: u64 = matched.iter().map(SessionInfo::errors).sum();
    let selected_rows: Vec<Value> = selected.iter().filter_map(|k| scoped.iter().find(|s| &s.key == k)).map(|s| session_entry(s, cal)).collect();
    let options = |k: &str| counts.get(k).map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    let overview = json!({
        "total": matched.len(),
        "unfilteredSessionCount": unfiltered_count,
        "selectedSessionCount": scoped.len(),
        "selectedRowCount": scoped.len(),
        "selectedUsageComplete": if selected.is_empty() { Value::Null } else { json!(selected_rows.len() == selected.len()) },
        "selectedRows": selected_rows,
        "tableSessionCount": matched.len(),
        "tableTotals": { "tokens": table_tokens, "cost": 0, "errors": table_errors },
        "offset": offset,
        "limit": limit,
        "queryWarnings": warnings,
        "hourTokens": hour_tokens,
        "weekdayTokens": weekday_tokens,
        "hasTimelineData": !recs.is_empty(),
        "durationMs": duration_ms,
        "durationCount": duration_count,
        "hourlyMessages": hourly_messages,
        "hourlyErrors": hourly_errors,
        "filterOptions": { "agent": options("agent"), "channel": options("channel"), "provider": options("provider"), "model": options("model"), "tool": options("tool") },
        "filterOptionCounts": {
            "agent": counts_json(&counts["agent"]), "channel": counts_json(&counts["channel"]), "provider": counts_json(&counts["provider"]),
            "model": counts_json(&counts["model"]), "tool": counts_json(&counts["tool"]),
        },
    });

    let compaction = ctx.deps.engine.compaction_report().and_then(|r| serde_json::to_value(r).ok());
    Ok(json!({
        "updatedAt": now(),
        "startDate": fmt_day(start_day),
        "endDate": fmt_day(end_day),
        "sessions": page,
        "totals": totals.json(),
        "aggregates": aggregates,
        "overview": overview,
        "compaction": compaction,
    }))
}

fn clone_info(s: &SessionInfo) -> SessionInfo {
    SessionInfo {
        key: s.key.clone(),
        label: s.label.clone(),
        session_id: s.session_id.clone(),
        agent_id: s.agent_id.clone(),
        channel: s.channel.clone(),
        updated_at: s.updated_at,
        recs: s.recs.clone(),
    }
}

fn model_daily(recs: &[&UsageRecord], cal: Cal) -> Value {
    let mut m: BTreeMap<(String, String, String), (u64, u64)> = BTreeMap::new();
    for r in recs {
        let e = m.entry((cal.day(r.created_at), r.model.provider.clone(), r.model.model.clone())).or_default();
        e.0 += r.input_tokens + r.output_tokens;
        e.1 += 1;
    }
    json!(m
        .into_iter()
        .map(|((date, provider, model), (tokens, count))| json!({ "date": date, "provider": provider, "model": model, "tokens": tokens, "cost": 0, "count": count }))
        .collect::<Vec<_>>())
}

fn aggregates_of(sessions: &[&SessionInfo], recs: &[&UsageRecord], cal: Cal) -> Value {
    let mut agents: BTreeMap<String, Tot> = BTreeMap::new();
    for s in sessions {
        if let Some(a) = &s.agent_id {
            let t = agents.entry(a.clone()).or_default();
            for r in &s.recs {
                t.add(r);
            }
        }
    }
    let mut channels: BTreeMap<String, Tot> = BTreeMap::new();
    for r in recs {
        channels.entry(r.source.clone()).or_default().add(r);
    }
    let sorted = |m: BTreeMap<String, Tot>, key: &'static str| -> Vec<Value> {
        let mut rows: Vec<_> = m.into_iter().collect();
        rows.sort_by(|a, b| b.1.total().cmp(&a.1.total()).then(a.0.cmp(&b.0)));
        rows.into_iter().map(|(k, t)| json!({ key: k, "totals": t.json() })).collect()
    };
    let days = by_day(recs.iter().copied(), cal);
    let longest = sessions
        .iter()
        .map(|s| s.recs.iter().map(|r| r.created_at).max().unwrap_or(0) - s.recs.iter().map(|r| r.created_at).min().unwrap_or(0))
        .max()
        .unwrap_or(0);
    let mut v = json!({
        "sessionCount": sessions.len(),
        "messages": message_counts(recs),
        "tools": { "totalCalls": 0, "uniqueTools": 0, "tools": [] },
        "byModel": model_usage(recs, true),
        "byProvider": model_usage(recs, false),
        "byAgent": sorted(agents, "agentId"),
        "byChannel": sorted(channels, "channel"),
        "byCreator": [],
        "costDaily": days.iter().map(|(d, r)| tot_of(r).with_date(d)).collect::<Vec<_>>(),
        "dailyLatency": days.iter().map(|(d, r)| with_date(latency_of(r), d)).collect::<Vec<_>>(),
        "modelDaily": model_daily(recs, cal),
        "daily": days.iter().map(|(d, r)| {
            let errors = r.iter().filter(|x| !x.ok).count();
            json!({ "date": d, "tokens": tot_of(r).total(), "cost": 0, "messages": r.len(), "toolCalls": 0, "errors": errors })
        }).collect::<Vec<_>>(),
    });
    if longest > 0 {
        v["longestSessionDurationMs"] = json!(longest);
    }
    let lat = latency_of(recs);
    if !lat.is_null() {
        v["latency"] = lat;
    }
    v
}

// ------------------------------------------------------------------ per-session detail

async fn session_records(ctx: &Arc<UiCtx>, p: &Value) -> Result<(Cal, Vec<UsageRecord>, Option<String>), RpcError> {
    let key = p_str(p, "key").ok_or_else(|| RpcError::invalid("key is required"))?.to_string();
    let loaded = load(ctx, p, true).await?;
    let cal = loaded.cal;
    let s = loaded.sessions.into_iter().find(|s| s.key == key);
    Ok(match s {
        Some(s) => (cal, s.recs, s.session_id),
        None => (cal, vec![], None),
    })
}

async fn timeseries(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (_, recs, sid) = session_records(ctx, p).await?;
    let mut cumulative = 0u64;
    let points: Vec<Value> = recs
        .iter()
        .map(|r| {
            let t = r.input_tokens + r.output_tokens;
            cumulative += t;
            json!({
                "timestamp": r.created_at, "input": r.input_tokens, "output": r.output_tokens, "cacheRead": 0, "cacheWrite": 0,
                "totalTokens": t, "cost": 0, "cumulativeTokens": cumulative, "cumulativeCost": 0,
                "durationMs": r.duration_ms, "ok": r.ok,
            })
        })
        .collect();
    Ok(json!({ "sessionId": sid, "points": points }))
}

async fn logs(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let (_, recs, _) = session_records(ctx, p).await?;
    let limit = p_u64(p, "limit").unwrap_or(1000).min(5000) as usize;
    let _ = p_bool(p, "includeContextWeight");
    let skip = recs.len().saturating_sub(limit);
    let logs: Vec<Value> = recs
        .iter()
        .skip(skip)
        .map(|r| {
            let mut content = format!(
                "{}/{} - {} in, {} out, {} ms{}",
                r.model.provider,
                r.model.model,
                r.input_tokens,
                r.output_tokens,
                r.duration_ms,
                r.ttft_ms.map(|t| format!(", first token {t} ms")).unwrap_or_default()
            );
            if let Some(e) = r.error.as_deref().filter(|_| !r.ok) {
                content.push_str(&format!("\nerror: {}", e.chars().take(400).collect::<String>()));
            }
            json!({ "timestamp": r.created_at, "role": if r.ok { "assistant" } else { "tool" }, "content": content, "tokens": r.input_tokens + r.output_tokens })
        })
        .collect();
    Ok(json!({ "logs": logs }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_are_parsed_and_bounded() {
        assert_eq!(parse_offset("UTC"), Some(0));
        assert_eq!(parse_offset("UTC+3"), Some(180));
        assert_eq!(parse_offset("UTC-5:30"), Some(-330));
        assert_eq!(parse_offset("UTC+14"), Some(840));
        for bad in ["UTC+99999999999999999", "UTC+15", "UTC+3:75", "UTC+-3", "GMT+1", "UTC3", "UTC+"] {
            assert_eq!(parse_offset(bad), None, "{bad}");
        }
    }

    #[test]
    fn days_round_trip_and_odd_years_are_refused() {
        let d = parse_day("2026-12-22").unwrap();
        assert_eq!(fmt_day(d), "2026-12-22");
        assert_eq!(fmt_day(parse_day("2000-01-01").unwrap()), "2000-01-01");
        assert_eq!(fmt_day(parse_day("2024-02-29").unwrap()), "2024-02-29");
        for bad in ["9223372036854775807-01-01", "0-01-01", "2026-13-01", "2026-01-32", "2026-01", "x-y-z", "2026-02-29", "2026-04-31"] {
            assert_eq!(parse_day(bad), None, "{bad}");
        }
    }

    #[test]
    fn fallback_labels_follow_the_ui_language() {
        assert_eq!(deleted_label(false), "Deleted session");
        assert_eq!(deleted_label(true), "Silinmiş oturum");
        assert_eq!(unattributed_label("telegram", false), "No session (telegram)");
        assert_eq!(unattributed_label("telegram", true), "Oturumsuz (telegram)");
    }

    #[test]
    fn query_terms() {
        let t = split_terms("provider:groq \"two words\" model:\"llama 3\"");
        assert_eq!(t.len(), 3);
        assert_eq!(t[0].key.as_deref(), Some("provider"));
        assert_eq!(t[1].value, "two words");
        assert_eq!(t[2].value, "llama 3");
        assert_eq!(parse_count("2k"), Some(2000.0));
        assert_eq!(parse_count("1.5m"), Some(1_500_000.0));
        assert_eq!(parse_count("nope"), None);
    }

    #[test]
    fn turkish_capitals_match_and_warnings_follow_the_language() {
        let session = |id: &str, model: &str| SessionInfo {
            key: id.into(),
            label: "İŞ planı".into(),
            session_id: None,
            agent_id: None,
            channel: "chat".into(),
            updated_at: 0,
            recs: vec![UsageRecord {
                id: id.into(),
                session_id: None,
                model: model.parse().unwrap(),
                input_tokens: 1,
                output_tokens: 1,
                cost_usd: 0.0,
                ttft_ms: None,
                duration_ms: 1,
                ok: true,
                error: None,
                source: "chat".into(),
                created_at: 0,
            }],
        };
        let all = || vec![session("a", "groq/openai/gpt-oss-20b"), session("b", "gemini/gemini-flash")];
        let found = |q: &str| filter_sessions(all(), q, false).0.into_iter().map(|s| s.key).collect::<Vec<_>>();
        assert_eq!(found("model:OPENAİ"), ["a"]);
        assert_eq!(found("PROVİDER:GEMİNİ"), ["b"]);
        assert_eq!(found("\"iş PLANI\"").len(), 2);

        let q = "foo:bar has:nonsense mintokens:abc provider:";
        assert_eq!(filter_sessions(all(), q, false).1, ["Unknown filter: foo", "Missing value for provider", "Unknown has:nonsense", "Invalid number for mintokens"]);
        assert_eq!(filter_sessions(all(), q, true).1, ["Bilinmeyen filtre: foo", "provider filtresinin değeri eksik", "Bilinmeyen değer: has:nonsense", "mintokens filtresinde geçersiz sayı"]);
    }
}
