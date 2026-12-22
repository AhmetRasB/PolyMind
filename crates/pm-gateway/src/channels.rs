//! Messaging channels: Telegram (long polling), Discord (gateway websocket),
//! Slack (Socket Mode) and generic webhook, with OpenClaw-style pairing.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use pm_types::*;
use serde_json::{json, Value};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message as WsMsg;

use crate::common::split_message;
use crate::routing::parse_single;
use crate::Gateway;

mod admin;
pub use admin::{ChannelTest, PairingInfo};

fn chrono_now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

const CH_PREFIX: &str = "gateway/channels/";
/// Per-channel polling state (`<prefix><channel id>/...`), e.g. the Telegram update offset.
const CH_STATE_PREFIX: &str = "gateway/channel_state/";
/// Above this many per-chat locks, idle ones are dropped (webhook callers can name any number of chats).
const MAX_IDLE_CHAT_LOCKS: usize = 256;

const HELP: &str = "Polymind agent. Send a message to chat.\n/new - start a fresh session\n/model <provider/model> - switch model (e.g. groq/llama-3.3-70b-versatile, polymind/auto, polymind/free)\n/model - show the current model";

pub(crate) struct AbortOnDrop(pub JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) struct Incoming<'a> {
    pub chat: &'a str,
    pub sender: &'a str,
    pub sender_name: Option<&'a str>,
    pub is_dm: bool,
    pub mentioned: bool,
    pub text: &'a str,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Reply {
    Ignore,
    Text(String),
}

pub(crate) struct ChanCtx {
    pub gw: Arc<Gateway>,
    pub id: String,
    cfg: Mutex<ChannelConfig>,
    connected: AtomicBool,
    error: Mutex<Option<String>>,
    handled: AtomicU64,
    /// Unix ms of the last answered message (0 = none).
    last_at: AtomicI64,
    pending: Mutex<Vec<(String, String)>>,
    /// When each pending pairing (by sender id) was created: requests expire after `PAIRING_TTL`.
    pending_since: Mutex<HashMap<String, Instant>>,
    /// Creation times of recent pairing requests (global attempt limit).
    pairing_attempts: Mutex<VecDeque<Instant>>,
    cancel: CancellationToken,
    task: Mutex<Option<JoinHandle<()>>>,
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// A pairing request is valid for 10 minutes.
pub(crate) const PAIRING_TTL: Duration = Duration::from_secs(600);
/// At most this many pending pairing requests per channel. New requests are refused when full; pending
/// (possibly legitimate) requests are never evicted to make room.
pub(crate) const MAX_PENDING_PAIRINGS: usize = 20;
/// At most this many new pairing requests per minute per channel (spam limit).
const MAX_PAIRINGS_PER_MINUTE: usize = 5;

fn pairing_code() -> String {
    let b = uuid::Uuid::new_v4().as_u128();
    format!("{:06}", (b % 1_000_000) as u32)
}

fn norm_id(s: &str) -> String {
    s.trim().trim_start_matches('@').to_lowercase()
}

#[derive(Default)]
struct DcState {
    session_id: Option<String>,
    resume_url: Option<String>,
    seq: Option<u64>,
    bot_id: String,
}

/// Remove every ASCII-case-insensitive occurrence of `needle`. ASCII-only folding keeps byte offsets identical
/// (full Unicode lowercasing can grow one char and shrink another, which would slice `hay` mid-char and panic).
fn replace_ci(hay: &str, needle: &str, with: &str) -> String {
    let (lh, ln) = (hay.to_ascii_lowercase(), needle.to_ascii_lowercase());
    if ln.is_empty() {
        return hay.to_string();
    }
    let mut out = String::new();
    let mut i = 0;
    while let Some(p) = lh[i..].find(&ln) {
        out.push_str(&hay[i..i + p]);
        out.push_str(with);
        i += p + ln.len();
    }
    out.push_str(&hay[i..]);
    out
}

/// Is `text` a Telegram bot command meant for this bot? `/cmd` and `/cmd@ourbot` are; `/cmd@otherbot` is not.
fn tg_command_for_us(text: &str, username: &str) -> bool {
    let Some(rest) = text.strip_prefix('/') else { return false };
    let cmd = rest.split(char::is_whitespace).next().unwrap_or("");
    match cmd.split_once('@') {
        Some((_, target)) => !username.is_empty() && target.eq_ignore_ascii_case(username),
        None => true,
    }
}

/// How a route target is written in chat commands (`/model`): the same syntax `parse_single` accepts.
fn target_label(t: &RouteTarget) -> String {
    match t {
        RouteTarget::Model { model, .. } => model.to_string(),
        RouteTarget::Auto { tags } if tags.iter().any(|t| t == "free") => "polymind/free".into(),
        RouteTarget::Auto { .. } => "polymind/auto".into(),
        RouteTarget::Preset { slug } => format!("@preset/{slug}"),
    }
}

impl ChanCtx {
    pub(crate) fn new(gw: Arc<Gateway>, cfg: ChannelConfig, pending: Vec<(String, String)>, handled: u64) -> Arc<Self> {
        Arc::new(Self {
            gw,
            id: cfg.id.clone(),
            cfg: Mutex::new(cfg),
            connected: AtomicBool::new(false),
            error: Mutex::new(None),
            handled: AtomicU64::new(handled),
            last_at: AtomicI64::new(0),
            pending_since: Mutex::new(pending.iter().map(|(s, _)| (s.clone(), Instant::now())).collect()),
            pairing_attempts: Mutex::new(VecDeque::new()),
            pending: Mutex::new(pending),
            cancel: CancellationToken::new(),
            task: Mutex::new(None),
            locks: Mutex::new(HashMap::new()),
        })
    }

    pub(crate) fn cfg(&self) -> ChannelConfig {
        self.cfg.lock().unwrap().clone()
    }
    pub(crate) fn kind(&self) -> ChannelKind {
        self.cfg.lock().unwrap().kind
    }
    pub(crate) fn enabled(&self) -> bool {
        self.cfg.lock().unwrap().enabled
    }
    fn setting(&self, k: &str) -> Option<String> {
        self.cfg.lock().unwrap().settings.get(k).cloned().filter(|s| !s.trim().is_empty())
    }
    fn set_error(&self, e: Option<String>) {
        *self.error.lock().unwrap() = e;
    }
    fn set_connected(&self, c: bool) {
        self.connected.store(c, Ordering::Relaxed);
        self.gw.events.emit(AgentEvent::Status { topic: "channel".into(), payload: json!({"id": self.id, "connected": c}) });
    }

    /// Drop pairing requests older than `PAIRING_TTL`.
    pub(crate) fn prune_pending(&self) {
        self.prune_pending_at(Instant::now());
    }

    pub(crate) fn prune_pending_at(&self, now: Instant) {
        let mut since = self.pending_since.lock().unwrap();
        let mut p = self.pending.lock().unwrap();
        p.retain(|(sender, _)| match since.get(sender) {
            Some(t) => now.duration_since(*t) < PAIRING_TTL,
            None => {
                since.insert(sender.clone(), now);
                true
            }
        });
        since.retain(|s, _| p.iter().any(|(ps, _)| ps == s));
    }

    #[cfg(test)]
    pub(crate) fn pending_len(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    #[cfg(test)]
    pub(crate) fn code_of(&self, sender: &str) -> Option<String> {
        self.pending.lock().unwrap().iter().find(|(s, _)| s == sender).map(|(_, c)| c.clone())
    }

    pub(crate) async fn hook_secret(&self) -> Option<String> {
        if self.kind() != ChannelKind::Webhook {
            return None;
        }
        self.secret("token").await
    }

    pub(crate) fn status(&self) -> ChannelStatus {
        self.prune_pending();
        let cfg = self.cfg();
        let connected = if cfg.kind == ChannelKind::Webhook { cfg.enabled } else { self.connected.load(Ordering::Relaxed) };
        ChannelStatus {
            config: cfg,
            connected,
            error: self.error.lock().unwrap().clone(),
            messages_handled: self.handled.load(Ordering::Relaxed),
            last_activity_at: Some(self.last_at.load(Ordering::Relaxed)).filter(|t| *t > 0),
            pending_pairings: self.pending.lock().unwrap().clone(),
        }
    }

    pub(crate) fn pending_snapshot(&self) -> (Vec<(String, String)>, u64) {
        (self.pending.lock().unwrap().clone(), self.handled.load(Ordering::Relaxed))
    }

    pub(crate) fn stop(&self) {
        self.cancel.cancel();
        if let Some(t) = self.task.lock().unwrap().take() {
            t.abort();
        }
        self.connected.store(false, Ordering::Relaxed);
    }

    pub(crate) fn start(self: &Arc<Self>) {
        let cfg = self.cfg();
        if !cfg.enabled {
            return;
        }
        let me = self.clone();
        let handle = match cfg.kind {
            ChannelKind::Telegram => tokio::spawn(async move { me.run_telegram().await }),
            ChannelKind::Discord => tokio::spawn(async move { me.run_discord().await }),
            ChannelKind::Slack => tokio::spawn(async move { me.run_slack().await }),
            ChannelKind::Webhook => return,
        };
        *self.task.lock().unwrap() = Some(handle);
    }

    async fn secret(&self, label: &str) -> Option<String> {
        self.gw.secrets.get(&format!("channel:{}", self.id), label).await.filter(|s| !s.trim().is_empty())
    }

    /// Sleep unless cancelled. Returns false when cancelled.
    async fn nap(&self, d: Duration) -> bool {
        tokio::select! {
            _ = self.cancel.cancelled() => false,
            _ = tokio::time::sleep(d) => true,
        }
    }

    // --------------------------------------------------- core logic ----

    fn is_allowed(&self, sender: &str, name: Option<&str>) -> bool {
        let cfg = self.cfg.lock().unwrap();
        let s = norm_id(sender);
        let n = name.map(norm_id);
        cfg.allow_from.iter().any(|a| {
            let a = norm_id(a);
            a == "*" || a == s || n.as_deref() == Some(a.as_str())
        })
    }

    /// The pairing code for `sender`, creating a request when none is pending. `None` = refused (too many
    /// pending requests, or too many new requests in the last minute). Pending requests are never evicted.
    pub(crate) fn pairing_for(&self, sender: &str) -> Option<String> {
        self.pairing_for_at(sender, Instant::now())
    }

    pub(crate) fn pairing_for_at(&self, sender: &str, now: Instant) -> Option<String> {
        self.prune_pending_at(now);
        let mut p = self.pending.lock().unwrap();
        if let Some((_, c)) = p.iter().find(|(s, _)| s == sender) {
            return Some(c.clone());
        }
        if p.len() >= MAX_PENDING_PAIRINGS {
            return None;
        }
        {
            let mut a = self.pairing_attempts.lock().unwrap();
            while a.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60)) {
                a.pop_front();
            }
            if a.len() >= MAX_PAIRINGS_PER_MINUTE {
                return None;
            }
            a.push_back(now);
        }
        // codes are unique among pending requests so approving a code is never ambiguous
        let mut code = pairing_code();
        while p.iter().any(|(_, c)| *c == code) {
            code = pairing_code();
        }
        p.push((sender.to_string(), code.clone()));
        drop(p);
        self.pending_since.lock().unwrap().insert(sender.to_string(), now);
        self.gw.events.emit(AgentEvent::Status { topic: "channel".into(), payload: json!({"id": self.id, "pairing": true}) });
        Some(code)
    }

    fn lock_for(&self, chat: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut m = self.locks.lock().unwrap();
        if m.len() > MAX_IDLE_CHAT_LOCKS {
            // only the map holds an idle lock; a lock someone holds or waits on has more references
            m.retain(|_, l| Arc::strong_count(l) > 1);
        }
        m.entry(chat.to_string()).or_default().clone()
    }

    fn session_key(&self, chat: &str) -> String {
        format!("gateway/channel_sessions/{}/{}", self.id, chat)
    }
    fn model_key(&self, chat: &str) -> String {
        format!("gateway/channel_models/{}/{}", self.id, chat)
    }

    /// Run the agent for `(channel, chat)` using its persistent session.
    pub(crate) async fn run_chat(&self, chat: &str, text: &str) -> PmResult<(String, String)> {
        let lock = self.lock_for(chat);
        let _g = lock.lock().await;
        let sid = self.gw.store.kv_get(&self.session_key(chat)).await?.and_then(|v| v.as_str().map(String::from));
        let override_model = self.gw.store.kv_get(&self.model_key(chat)).await?.and_then(|v| v.as_str().map(String::from));
        let cfg = self.cfg();
        let target = override_model.as_deref().and_then(parse_single).or(cfg.target.clone());
        let (sid, reply) = self.gw.runner.run(text, target, cfg.agent_profile_id.as_deref(), None, sid).await?;
        // a channel deleted while the agent was running must not get its session row back (its saved config row
        // is removed before its sessions are, and survives an edit of the channel)
        if self.gw.store.kv_get(&format!("{CH_PREFIX}{}", self.id)).await?.is_some() {
            self.gw.store.kv_set(&self.session_key(chat), &json!(sid)).await?;
        }
        self.handled.fetch_add(1, Ordering::Relaxed);
        self.last_at.store(chrono_now_ms(), Ordering::Relaxed);
        Ok((sid, reply))
    }

    pub(crate) async fn handle(&self, inc: Incoming<'_>) -> Reply {
        let cfg = self.cfg();
        if !inc.is_dm && cfg.require_mention && !inc.mentioned {
            return Reply::Ignore;
        }
        if !self.is_allowed(inc.sender, inc.sender_name) {
            if inc.is_dm {
                let Some(code) = self.pairing_for(inc.sender) else {
                    return Reply::Text("Polymind: too many pairing requests right now. Please try again in a few minutes.".into());
                };
                return Reply::Text(format!(
                    "Polymind: access not configured for this chat.\nYour sender id: {}\nPairing code: {}\nAsk the owner to approve this code in Polymind (Channels > pending pairings).",
                    inc.sender, code
                ));
            }
            return Reply::Ignore;
        }
        let text = inc.text.trim();
        if text.is_empty() {
            return Reply::Ignore;
        }
        if let Some(rest) = text.strip_prefix('/') {
            let (cmd, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let cmd = cmd.split('@').next().unwrap_or("").to_lowercase();
            let args = args.trim();
            match cmd.as_str() {
                "new" | "reset" => {
                    // wait for a reply still running in this chat, or it would save its session back afterwards
                    let lock = self.lock_for(inc.chat);
                    let _g = lock.lock().await;
                    let _ = self.gw.store.kv_delete(&self.session_key(inc.chat)).await;
                    return Reply::Text("Started a new session.".into());
                }
                "model" => {
                    if args.is_empty() {
                        let cur = self.gw.store.kv_get(&self.model_key(inc.chat)).await.ok().flatten().and_then(|v| v.as_str().map(String::from));
                        let shown = cur.or_else(|| cfg.target.as_ref().map(target_label)).unwrap_or_else(|| "polymind/auto".into());
                        return Reply::Text(format!("Current model: {shown}"));
                    }
                    if args == "default" || args == "reset" {
                        let _ = self.gw.store.kv_delete(&self.model_key(inc.chat)).await;
                        return Reply::Text("Model reset to the channel default.".into());
                    }
                    return match parse_single(args) {
                        Some(_) => {
                            let _ = self.gw.store.kv_set(&self.model_key(inc.chat), &json!(args)).await;
                            Reply::Text(format!("Model set to {args}."))
                        }
                        None => Reply::Text("Use provider/model, polymind/auto, polymind/free or @preset/<slug>.".into()),
                    };
                }
                "start" | "help" => return Reply::Text(HELP.into()),
                _ => {}
            }
        }
        match self.run_chat(inc.chat, text).await {
            Ok((_, reply)) if reply.trim().is_empty() => Reply::Ignore,
            Ok((_, reply)) => Reply::Text(reply),
            Err(e) => Reply::Text(format!("Error: {e}")),
        }
    }

    /// Send a plain message to a destination on this channel.
    pub(crate) async fn send_text(&self, to: Option<&str>, text: &str) -> PmResult<()> {
        let cfg = self.cfg();
        let to = to.map(String::from).or_else(|| self.setting("default_to"));
        match cfg.kind {
            ChannelKind::Telegram => {
                let to = to.ok_or_else(|| PmError::Invalid("no destination chat (set default_to)".into()))?;
                let token = self.secret("token").await.ok_or_else(|| PmError::Invalid("missing bot token".into()))?;
                let chat = to.parse::<i64>().map(Value::from).unwrap_or(json!(to));
                self.tg_send(&token, &chat, text).await.map_err(PmError::Other)
            }
            ChannelKind::Discord => {
                let to = to.ok_or_else(|| PmError::Invalid("no destination channel (set default_to)".into()))?;
                let token = self.secret("token").await.ok_or_else(|| PmError::Invalid("missing bot token".into()))?;
                self.dc_send(&token, &to, text, None).await.map_err(PmError::Other)
            }
            ChannelKind::Slack => {
                let to = to.ok_or_else(|| PmError::Invalid("no destination channel (set default_to)".into()))?;
                let token = self.secret("token").await.ok_or_else(|| PmError::Invalid("missing bot token".into()))?;
                self.slack_post(&token, &to, text, None).await.map_err(PmError::Other)
            }
            ChannelKind::Webhook => {
                let url = self.setting("url").ok_or_else(|| PmError::Invalid("webhook channel has no outgoing `url` setting".into()))?;
                let resp = self
                    .gw
                    .http
                    .post(url)
                    .timeout(Duration::from_secs(20))
                    .json(&json!({"text": text, "channel": cfg.name}))
                    .send()
                    .await
                    .map_err(|e| PmError::other(e.without_url()))?;
                if !resp.status().is_success() {
                    return Err(PmError::Other(format!("webhook returned {}", resp.status())));
                }
                Ok(())
            }
        }
    }

    // ------------------------------------------------------ Telegram ----

    fn tg_base(&self) -> String {
        self.setting("api_base").unwrap_or_else(|| "https://api.telegram.org".into()).trim_end_matches('/').to_string()
    }

    async fn tg_call(&self, token: &str, method: &str, body: &Value, timeout: Duration) -> Result<Value, String> {
        let url = format!("{}/bot{}/{}", self.tg_base(), token, method);
        let resp = self.gw.http.post(url).timeout(timeout).json(body).send().await.map_err(|e| e.without_url().to_string())?;
        let status = resp.status();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        if v.get("ok").and_then(|o| o.as_bool()) == Some(true) {
            Ok(v.get("result").cloned().unwrap_or(Value::Null))
        } else {
            let desc = v.get("description").and_then(|d| d.as_str()).unwrap_or("request failed");
            Err(format!("telegram {method} {}: {desc}", status.as_u16()))
        }
    }

    async fn tg_send(&self, token: &str, chat_id: &Value, text: &str) -> Result<(), String> {
        for part in split_message(text, 4096) {
            let md = self
                .tg_call(token, "sendMessage", &json!({"chat_id": chat_id, "text": part, "parse_mode": "Markdown"}), Duration::from_secs(20))
                .await;
            if md.is_err() {
                self.tg_call(token, "sendMessage", &json!({"chat_id": chat_id, "text": part}), Duration::from_secs(20)).await?;
            }
        }
        Ok(())
    }

    async fn run_telegram(self: Arc<Self>) {
        let mut backoff = 1u64;
        loop {
            if self.cancel.is_cancelled() {
                break;
            }
            match self.telegram_poll(&mut backoff).await {
                Ok(()) => break,
                Err(e) => {
                    self.set_connected(false);
                    self.set_error(Some(e));
                    if !self.nap(Duration::from_secs(backoff)).await {
                        break;
                    }
                    backoff = (backoff * 2).min(60);
                }
            }
        }
    }

    async fn telegram_poll(self: &Arc<Self>, backoff: &mut u64) -> Result<(), String> {
        let token = self.secret("token").await.ok_or("missing bot token")?;
        let me = self.tg_call(&token, "getMe", &json!({}), Duration::from_secs(20)).await?;
        let username = me.get("username").and_then(|u| u.as_str()).unwrap_or("").to_lowercase();
        let bot_id = me.get("id").and_then(|u| u.as_i64()).unwrap_or(0);
        self.set_error(None);
        self.set_connected(true);
        // Resume after the last update we already took. Starting at 0 again (after a network error, an edit of the
        // channel or an app restart) would make Telegram resend the last batch and the agent answer it twice.
        let state_key = self.tg_offset_key();
        let mut offset: i64 = match self.gw.store.kv_get(&state_key).await {
            Ok(Some(v)) if v.get("botId").and_then(|b| b.as_i64()) == Some(bot_id) => v.get("offset").and_then(|o| o.as_i64()).unwrap_or(0),
            _ => 0, // none saved, or saved for another bot token (update ids are per bot)
        };
        loop {
            let body = json!({"offset": offset, "timeout": 30, "allowed_updates": ["message"]});
            let updates = tokio::select! {
                _ = self.cancel.cancelled() => return Ok(()),
                r = self.tg_call(&token, "getUpdates", &body, Duration::from_secs(45)) => r?,
            };
            *backoff = 1;
            let before = offset;
            for u in updates.as_array().cloned().unwrap_or_default() {
                if let Some(id) = u.get("update_id").and_then(|i| i.as_i64()) {
                    offset = offset.max(id + 1);
                }
                let Some(msg) = u.get("message").cloned() else { continue };
                let me2 = self.clone();
                let token = token.clone();
                let username = username.clone();
                tokio::spawn(async move { me2.tg_handle(&token, &username, bot_id, msg).await });
            }
            if offset != before {
                let _ = self.gw.store.kv_set(&state_key, &json!({"botId": bot_id, "offset": offset})).await;
            }
        }
    }

    fn tg_offset_key(&self) -> String {
        format!("{CH_STATE_PREFIX}{}/telegram_offset", self.id)
    }

    async fn tg_handle(self: &Arc<Self>, token: &str, username: &str, bot_id: i64, msg: Value) {
        let Some(text) = msg.get("text").and_then(|t| t.as_str()) else { return };
        let chat_id = msg.pointer("/chat/id").cloned().unwrap_or(Value::Null);
        let is_dm = msg.pointer("/chat/type").and_then(|t| t.as_str()) == Some("private");
        let sender = msg.pointer("/from/id").and_then(|i| i.as_i64()).map(|i| i.to_string()).unwrap_or_default();
        let sender_name = msg.pointer("/from/username").and_then(|n| n.as_str()).map(String::from);
        let lower = text.to_ascii_lowercase();
        let at = format!("@{username}");
        let replied_to_bot = msg.pointer("/reply_to_message/from/id").and_then(|i| i.as_i64()) == Some(bot_id);
        let mentioned = (!username.is_empty() && lower.contains(&at)) || replied_to_bot || tg_command_for_us(text, username);
        if text.starts_with('/') && !tg_command_for_us(text, username) {
            return; // "/cmd@otherbot" in a group is addressed to another bot
        }
        let clean = if username.is_empty() { text.to_string() } else { replace_ci(text, &at, "").trim().to_string() };
        let typing = {
            let (me, token, cid) = (self.clone(), token.to_string(), chat_id.clone());
            AbortOnDrop(tokio::spawn(async move {
                loop {
                    let _ = me.tg_call(&token, "sendChatAction", &json!({"chat_id": cid, "action": "typing"}), Duration::from_secs(10)).await;
                    tokio::time::sleep(Duration::from_secs(4)).await;
                }
            }))
        };
        let chat_key = chat_id.to_string();
        let reply = self
            .handle(Incoming { chat: &chat_key, sender: &sender, sender_name: sender_name.as_deref(), is_dm, mentioned, text: &clean })
            .await;
        drop(typing);
        if let Reply::Text(t) = reply {
            if let Err(e) = self.tg_send(token, &chat_id, &t).await {
                self.set_error(Some(e));
            }
        }
    }

    // ------------------------------------------------------- Discord ----

    fn dc_base(&self) -> String {
        self.setting("api_base").unwrap_or_else(|| "https://discord.com/api/v10".into()).trim_end_matches('/').to_string()
    }

    async fn dc_request(&self, token: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let url = format!("{}{}", self.dc_base(), path);
        for attempt in 0..2 {
            let rb = match body {
                Some(b) => self.gw.http.post(&url).json(b),
                None => self.gw.http.get(&url),
            };
            let resp = rb
                .header("Authorization", format!("Bot {token}"))
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .map_err(|e| e.without_url().to_string())?;
            let status = resp.status();
            if status.as_u16() == 429 && attempt == 0 {
                let v: Value = resp.json().await.unwrap_or(Value::Null);
                let wait = v.get("retry_after").and_then(|r| r.as_f64()).unwrap_or(1.0).clamp(0.1, 10.0);
                tokio::time::sleep(Duration::from_millis((wait * 1000.0) as u64)).await;
                continue;
            }
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            if status.is_success() {
                return Ok(v);
            }
            return Err(format!("discord {path} {}: {}", status.as_u16(), v.get("message").and_then(|m| m.as_str()).unwrap_or("request failed")));
        }
        Err("discord rate limited".into())
    }

    async fn dc_send(&self, token: &str, channel: &str, text: &str, reply_to: Option<&str>) -> Result<(), String> {
        for (i, part) in split_message(text, 2000).into_iter().enumerate() {
            let mut body = json!({"content": part, "allowed_mentions": {"parse": []}});
            if let (0, Some(r)) = (i, reply_to) {
                body["message_reference"] = json!({"message_id": r, "fail_if_not_exists": false});
            }
            self.dc_request(token, &format!("/channels/{channel}/messages"), Some(&body)).await?;
        }
        Ok(())
    }

    async fn run_discord(self: Arc<Self>) {
        let mut backoff = 1u64;
        let mut st = DcState::default();
        loop {
            if self.cancel.is_cancelled() {
                break;
            }
            match self.discord_connect(&mut st, &mut backoff).await {
                Ok(()) => {
                    if self.cancel.is_cancelled() {
                        break;
                    }
                    self.set_connected(false);
                    if !self.nap(Duration::from_secs(1)).await {
                        break;
                    }
                }
                Err(e) => {
                    self.set_connected(false);
                    self.set_error(Some(e));
                    if !self.nap(Duration::from_secs(backoff)).await {
                        break;
                    }
                    backoff = (backoff * 2).min(60);
                }
            }
        }
    }

    async fn discord_connect(self: &Arc<Self>, st: &mut DcState, backoff: &mut u64) -> Result<(), String> {
        let token = self.secret("token").await.ok_or("missing bot token")?;
        let base_url = match (&st.session_id, &st.resume_url) {
            (Some(_), Some(u)) => u.clone(),
            _ => {
                st.session_id = None;
                st.seq = None;
                let v = self.dc_request(&token, "/gateway/bot", None).await?;
                v.get("url").and_then(|u| u.as_str()).unwrap_or("wss://gateway.discord.gg").to_string()
            }
        };
        let url = format!("{}/?v=10&encoding=json", base_url.trim_end_matches('/'));
        let (ws, _) = tokio::time::timeout(Duration::from_secs(20), tokio_tungstenite::connect_async(url))
            .await
            .map_err(|_| "gateway connect timeout".to_string())?
            .map_err(|e| format!("gateway connect: {e}"))?;
        let (mut tx, mut rx) = ws.split();

        // Hello
        let hello = tokio::time::timeout(Duration::from_secs(20), rx.next())
            .await
            .map_err(|_| "no hello from gateway".to_string())?
            .ok_or("gateway closed")?
            .map_err(|e| e.to_string())?;
        let hello: Value = match hello {
            WsMsg::Text(t) => serde_json::from_str(t.as_str()).map_err(|e| e.to_string())?,
            _ => return Err("unexpected first frame".into()),
        };
        let interval = hello.pointer("/d/heartbeat_interval").and_then(|i| i.as_u64()).unwrap_or(41250).max(1000);
        let intents: u64 = (1 << 9) | (1 << 12) | (1 << 15); // GUILD_MESSAGES | DIRECT_MESSAGES | MESSAGE_CONTENT
        let first = match (&st.session_id, st.seq) {
            (Some(sid), Some(seq)) => json!({"op": 6, "d": {"token": token, "session_id": sid, "seq": seq}}),
            _ => json!({"op": 2, "d": {"token": token, "intents": intents,
                "properties": {"os": std::env::consts::OS, "browser": "polymind", "device": "polymind"}}}),
        };
        tx.send(WsMsg::text(first.to_string())).await.map_err(|e| e.to_string())?;

        let mut hb = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_millis(interval / 2), Duration::from_millis(interval));
        let mut acked = true;
        loop {
            tokio::select! {
                _ = self.cancel.cancelled() => {
                    let _ = tx.send(WsMsg::Close(None)).await;
                    return Ok(());
                }
                _ = hb.tick() => {
                    if !acked { return Err("heartbeat not acknowledged".into()); }
                    acked = false;
                    tx.send(WsMsg::text(json!({"op":1,"d":st.seq}).to_string())).await.map_err(|e| e.to_string())?;
                }
                frame = rx.next() => {
                    let frame = match frame { None => return Err("gateway connection closed".into()), Some(Err(e)) => return Err(e.to_string()), Some(Ok(f)) => f };
                    match frame {
                        WsMsg::Text(t) => {
                            let v: Value = match serde_json::from_str(t.as_str()) { Ok(v) => v, Err(_) => continue };
                            if let Some(s) = v.get("s").and_then(|s| s.as_u64()) { st.seq = Some(s); }
                            match v.get("op").and_then(|o| o.as_u64()).unwrap_or(99) {
                                0 => match v.get("t").and_then(|t| t.as_str()).unwrap_or("") {
                                    "READY" => {
                                        st.session_id = v.pointer("/d/session_id").and_then(|s| s.as_str()).map(String::from);
                                        st.resume_url = v.pointer("/d/resume_gateway_url").and_then(|s| s.as_str()).map(String::from);
                                        st.bot_id = v.pointer("/d/user/id").and_then(|s| s.as_str()).unwrap_or("").to_string();
                                        self.set_error(None);
                                        self.set_connected(true);
                                        *backoff = 1;
                                    }
                                    "RESUMED" => { self.set_error(None); self.set_connected(true); *backoff = 1; }
                                    "MESSAGE_CREATE" => {
                                        if let Some(d) = v.get("d").cloned() {
                                            let me = self.clone();
                                            let (bot_id, token) = (st.bot_id.clone(), token.clone());
                                            tokio::spawn(async move { me.dc_handle(&token, &bot_id, d).await });
                                        }
                                    }
                                    _ => {}
                                },
                                1 => { tx.send(WsMsg::text(json!({"op":1,"d":st.seq}).to_string())).await.map_err(|e| e.to_string())?; }
                                7 => return Ok(()),
                                9 => {
                                    if v.get("d").and_then(|d| d.as_bool()) != Some(true) { st.session_id = None; st.seq = None; st.resume_url = None; }
                                    tokio::time::sleep(Duration::from_secs(2)).await;
                                    return Ok(());
                                }
                                11 => acked = true,
                                _ => {}
                            }
                        }
                        WsMsg::Ping(p) => { let _ = tx.send(WsMsg::Pong(p)).await; }
                        WsMsg::Close(f) => {
                            let code = f.as_ref().map(|f| u16::from(f.code)).unwrap_or(0);
                            return match code {
                                4004 => Err("Discord rejected the bot token (4004)".into()),
                                4013 | 4014 => Err("Discord rejected the intents: enable MESSAGE CONTENT INTENT for the bot in the developer portal".into()),
                                _ => { if matches!(code, 4007 | 4009) { st.session_id = None; st.seq = None; } Err(format!("gateway closed ({code})")) }
                            };
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    async fn dc_handle(self: &Arc<Self>, token: &str, bot_id: &str, d: Value) {
        if d.pointer("/author/bot").and_then(|b| b.as_bool()).unwrap_or(false) {
            return;
        }
        let author = d.pointer("/author/id").and_then(|s| s.as_str()).unwrap_or("");
        if author.is_empty() || author == bot_id {
            return;
        }
        let channel = d.get("channel_id").and_then(|s| s.as_str()).unwrap_or("").to_string();
        let msg_id = d.get("id").and_then(|s| s.as_str()).unwrap_or("").to_string();
        let content = d.get("content").and_then(|s| s.as_str()).unwrap_or("");
        let is_dm = d.get("guild_id").map(|g| g.is_null()).unwrap_or(true);
        let mentioned = d.get("mentions").and_then(|m| m.as_array()).map(|a| a.iter().any(|u| u.get("id").and_then(|i| i.as_str()) == Some(bot_id))).unwrap_or(false)
            || d.pointer("/referenced_message/author/id").and_then(|i| i.as_str()) == Some(bot_id);
        let clean = content.replace(&format!("<@{bot_id}>"), "").replace(&format!("<@!{bot_id}>"), "").trim().to_string();
        let name = d.pointer("/author/username").and_then(|s| s.as_str());
        let typing = {
            let (me, token, ch) = (self.clone(), token.to_string(), channel.clone());
            AbortOnDrop(tokio::spawn(async move {
                loop {
                    let _ = me.dc_request(&token, &format!("/channels/{ch}/typing"), Some(&json!({}))).await;
                    tokio::time::sleep(Duration::from_secs(8)).await;
                }
            }))
        };
        let reply = self.handle(Incoming { chat: &channel, sender: author, sender_name: name, is_dm, mentioned, text: &clean }).await;
        drop(typing);
        if let Reply::Text(t) = reply {
            if let Err(e) = self.dc_send(token, &channel, &t, if is_dm { None } else { Some(&msg_id) }).await {
                self.set_error(Some(e));
            }
        }
    }

    // --------------------------------------------------------- Slack ----

    fn slack_base(&self) -> String {
        self.setting("api_base").unwrap_or_else(|| "https://slack.com/api".into()).trim_end_matches('/').to_string()
    }

    async fn slack_api(&self, token: &str, method: &str, body: &Value) -> Result<Value, String> {
        let resp = self
            .gw
            .http
            .post(format!("{}/{}", self.slack_base(), method))
            .bearer_auth(token)
            .timeout(Duration::from_secs(20))
            .json(body)
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let v: Value = resp.json().await.map_err(|e| e.without_url().to_string())?;
        if v.get("ok").and_then(|o| o.as_bool()) == Some(true) {
            Ok(v)
        } else {
            Err(format!("slack {method}: {}", v.get("error").and_then(|e| e.as_str()).unwrap_or("request failed")))
        }
    }

    async fn slack_post(&self, token: &str, channel: &str, text: &str, thread: Option<&str>) -> Result<(), String> {
        for part in split_message(text, 3500) {
            let mut body = json!({"channel": channel, "text": part});
            if let Some(t) = thread {
                body["thread_ts"] = json!(t);
            }
            self.slack_api(token, "chat.postMessage", &body).await?;
        }
        Ok(())
    }

    async fn run_slack(self: Arc<Self>) {
        let mut backoff = 1u64;
        loop {
            if self.cancel.is_cancelled() {
                break;
            }
            match self.slack_connect(&mut backoff).await {
                Ok(()) => {
                    if self.cancel.is_cancelled() {
                        break;
                    }
                    self.set_connected(false);
                    if !self.nap(Duration::from_secs(1)).await {
                        break;
                    }
                }
                Err(e) => {
                    self.set_connected(false);
                    self.set_error(Some(e));
                    if !self.nap(Duration::from_secs(backoff)).await {
                        break;
                    }
                    backoff = (backoff * 2).min(60);
                }
            }
        }
    }

    async fn slack_connect(self: &Arc<Self>, backoff: &mut u64) -> Result<(), String> {
        let bot = self.secret("token").await.ok_or("missing bot token (xoxb-...)")?;
        let app = self.secret("app_token").await.ok_or("missing app-level token (xapp-...) for Socket Mode")?;
        let auth = self.slack_api(&bot, "auth.test", &json!({})).await?;
        let bot_user = auth.get("user_id").and_then(|u| u.as_str()).unwrap_or("").to_string();
        let open = self.slack_api(&app, "apps.connections.open", &json!({})).await?;
        let url = open.get("url").and_then(|u| u.as_str()).ok_or("no socket url")?.to_string();
        let (ws, _) = tokio::time::timeout(Duration::from_secs(20), tokio_tungstenite::connect_async(url))
            .await
            .map_err(|_| "socket connect timeout".to_string())?
            .map_err(|e| format!("socket connect: {e}"))?;
        let (mut tx, mut rx) = ws.split();
        let mut seen: VecDeque<String> = VecDeque::new();
        loop {
            let frame = tokio::select! {
                _ = self.cancel.cancelled() => { let _ = tx.send(WsMsg::Close(None)).await; return Ok(()); }
                f = tokio::time::timeout(Duration::from_secs(120), rx.next()) => match f {
                    Err(_) => return Err("socket idle timeout".into()),
                    Ok(None) => return Err("socket closed".into()),
                    Ok(Some(Err(e))) => return Err(e.to_string()),
                    Ok(Some(Ok(f))) => f,
                },
            };
            match frame {
                WsMsg::Ping(p) => {
                    let _ = tx.send(WsMsg::Pong(p)).await;
                }
                WsMsg::Close(_) => return Ok(()),
                WsMsg::Text(t) => {
                    let v: Value = match serde_json::from_str(t.as_str()) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if let Some(eid) = v.get("envelope_id").and_then(|e| e.as_str()) {
                        tx.send(WsMsg::text(json!({"envelope_id": eid}).to_string())).await.map_err(|e| e.to_string())?;
                    }
                    match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                        "hello" => {
                            self.set_error(None);
                            self.set_connected(true);
                            *backoff = 1;
                        }
                        "disconnect" => return Ok(()),
                        "events_api" => {
                            let Some(ev) = v.pointer("/payload/event").cloned() else { continue };
                            let key = format!(
                                "{}:{}",
                                ev.get("channel").and_then(|c| c.as_str()).unwrap_or(""),
                                ev.get("ts").and_then(|c| c.as_str()).unwrap_or("")
                            );
                            if seen.contains(&key) {
                                continue;
                            }
                            seen.push_back(key);
                            if seen.len() > 200 {
                                seen.pop_front();
                            }
                            let me = self.clone();
                            let (bot, bot_user) = (bot.clone(), bot_user.clone());
                            tokio::spawn(async move { me.slack_handle(&bot, &bot_user, ev).await });
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    async fn slack_handle(self: &Arc<Self>, bot: &str, bot_user: &str, ev: Value) {
        let etype = ev.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if !matches!(etype, "message" | "app_mention") || ev.get("subtype").is_some() || ev.get("bot_id").is_some() {
            return;
        }
        let user = ev.get("user").and_then(|u| u.as_str()).unwrap_or("");
        if user.is_empty() || user == bot_user {
            return;
        }
        let text = ev.get("text").and_then(|t| t.as_str()).unwrap_or("");
        let channel = ev.get("channel").and_then(|c| c.as_str()).unwrap_or("").to_string();
        let is_dm = ev.get("channel_type").and_then(|c| c.as_str()).map(|c| c == "im").unwrap_or(false);
        let tag = format!("<@{bot_user}>");
        let has_tag = text.contains(&tag);
        // channel messages that mention the bot arrive twice (message + app_mention): use app_mention only
        if etype == "message" && !is_dm && has_tag {
            return;
        }
        let mentioned = etype == "app_mention" || has_tag;
        let ts = ev.get("ts").and_then(|t| t.as_str()).unwrap_or("").to_string();
        let thread = ev.get("thread_ts").and_then(|t| t.as_str()).map(String::from).unwrap_or(ts);
        let chat = if is_dm { channel.clone() } else { format!("{channel}/{thread}") };
        let clean = text.replace(&tag, "").trim().to_string();
        let reply = self.handle(Incoming { chat: &chat, sender: user, sender_name: None, is_dm, mentioned, text: &clean }).await;
        if let Reply::Text(t) = reply {
            if let Err(e) = self.slack_post(bot, &channel, &t, if is_dm { None } else { Some(&thread) }).await {
                self.set_error(Some(e));
            }
        }
    }
}

// ------------------------------------------------------ Gateway impl ----

impl Gateway {
    pub(crate) async fn load_channels(self: &Arc<Self>) -> PmResult<()> {
        let rows = self.store.kv_list(CH_PREFIX).await?;
        for (_, v) in rows {
            if let Ok(cfg) = serde_json::from_value::<ChannelConfig>(v) {
                let ctx = ChanCtx::new(self.clone(), cfg, vec![], 0);
                ctx.start();
                self.channels.lock().unwrap().insert(ctx.id.clone(), ctx);
            }
        }
        Ok(())
    }

    pub(crate) async fn save_channel_impl(self: &Arc<Self>, mut cfg: ChannelConfig, secret: Option<String>) -> PmResult<ChannelStatus> {
        if cfg.name.trim().is_empty() {
            return Err(PmError::Invalid("channel name is required".into()));
        }
        if cfg.id.trim().is_empty() {
            cfg.id = new_id();
        }
        if cfg.id.contains('/') {
            return Err(PmError::Invalid("channel id must not contain '/'".into()));
        }
        if let Some(s) = secret.as_ref().filter(|s| !s.trim().is_empty()) {
            self.secrets.set(&format!("channel:{}", cfg.id), "token", s.trim()).await.map_err(PmError::Other)?;
        }
        // Webhook channels authenticate callers with a per-channel secret (`X-Polymind-Hook-Secret`). Without one
        // (or with `settings.rotate_secret = "true"`) a random secret is generated and returned ONCE in the
        // returned status (`config.settings.generated_secret`); it is never persisted in the channel config.
        let rotate = cfg.settings.remove("rotate_secret").map(|v| v.eq_ignore_ascii_case("true")).unwrap_or(false);
        cfg.settings.remove("generated_secret");
        let mut generated: Option<String> = None;
        if cfg.kind == ChannelKind::Webhook {
            let supplied = secret.as_ref().is_some_and(|s| !s.trim().is_empty());
            let exists = self.secrets.get(&format!("channel:{}", cfg.id), "token").await.is_some_and(|s| !s.trim().is_empty());
            if !supplied && (rotate || !exists) {
                let s = format!("pmh_{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
                self.secrets.set(&format!("channel:{}", cfg.id), "token", &s).await.map_err(PmError::Other)?;
                generated = Some(s);
            }
        }
        // Slack's app-level token may be passed as a setting for convenience; it is moved to the secret store.
        if let Some(app) = cfg.settings.remove("app_token").filter(|s| !s.trim().is_empty()) {
            self.secrets.set(&format!("channel:{}", cfg.id), "app_token", app.trim()).await.map_err(PmError::Other)?;
        }
        self.store.kv_set(&format!("{CH_PREFIX}{}", cfg.id), &serde_json::to_value(&cfg)?).await?;
        let old = self.channels.lock().unwrap().remove(&cfg.id);
        let (pending, handled) = match &old {
            Some(o) => {
                o.stop();
                o.pending_snapshot()
            }
            None => (vec![], 0),
        };
        let ctx = ChanCtx::new(self.clone(), cfg, pending, handled);
        if let Some(o) = &old {
            ctx.last_at.store(o.last_at.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        ctx.start();
        let mut status = ctx.status();
        if let Some(g) = generated {
            status.config.settings.insert("generated_secret".into(), g);
        }
        self.channels.lock().unwrap().insert(ctx.id.clone(), ctx);
        Ok(status)
    }

    pub(crate) async fn delete_channel_impl(&self, id: &str) -> PmResult<()> {
        let old = self.channels.lock().unwrap().remove(id);
        if let Some(o) = old {
            o.stop();
        }
        self.store.kv_delete(&format!("{CH_PREFIX}{id}")).await?;
        for (k, _) in self.store.kv_list(&format!("gateway/channel_sessions/{id}/")).await.unwrap_or_default() {
            let _ = self.store.kv_delete(&k).await;
        }
        for (k, _) in self.store.kv_list(&format!("gateway/channel_models/{id}/")).await.unwrap_or_default() {
            let _ = self.store.kv_delete(&k).await;
        }
        for (k, _) in self.store.kv_list(&format!("{CH_STATE_PREFIX}{id}/")).await.unwrap_or_default() {
            let _ = self.store.kv_delete(&k).await;
        }
        let _ = self.secrets.delete(&format!("channel:{id}"), "token").await;
        let _ = self.secrets.delete(&format!("channel:{id}"), "app_token").await;
        Ok(())
    }

    pub(crate) async fn approve_pairing_impl(&self, channel_id: &str, code: &str) -> PmResult<()> {
        let ctx = self
            .channels
            .lock()
            .unwrap()
            .get(channel_id)
            .cloned()
            .ok_or_else(|| PmError::NotFound(format!("channel {channel_id}")))?;
        let code = code.trim();
        ctx.prune_pending(); // expired requests cannot be approved
        let sender = {
            let mut p = ctx.pending.lock().unwrap();
            let idx = p.iter().position(|(_, c)| c == code).ok_or_else(|| PmError::NotFound("pairing code".into()))?;
            p.remove(idx).0
        };
        let cfg = {
            let mut c = ctx.cfg.lock().unwrap();
            if !c.allow_from.contains(&sender) {
                c.allow_from.push(sender);
            }
            c.clone()
        };
        self.store.kv_set(&format!("{CH_PREFIX}{channel_id}"), &serde_json::to_value(&cfg)?).await?;
        self.events.emit(AgentEvent::Status { topic: "channel".into(), payload: json!({"id": channel_id, "paired": true}) });
        Ok(())
    }

    pub(crate) async fn send_to_channel(&self, channel_id: &str, to: Option<&str>, text: &str) -> PmResult<()> {
        let ctx = self
            .channels
            .lock()
            .unwrap()
            .get(channel_id)
            .cloned()
            .ok_or_else(|| PmError::NotFound(format!("channel {channel_id}")))?;
        ctx.send_text(to, text).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_case_insensitive() {
        assert_eq!(replace_ci("Hi @MyBot do it @mybot", "@mybot", ""), "Hi  do it ");
    }

    #[test]
    fn replace_case_insensitive_survives_unicode_folding() {
        // 'İ' lowercases to 3 bytes and 'Ω' (ohm sign) to 2: full Unicode folding would misalign offsets.
        let hay = "İΩ @MyBot ğü @mybot";
        assert_eq!(replace_ci(hay, "@mybot", ""), "İΩ  ğü ");
        assert_eq!(replace_ci("İİ x ΩΩΩ", "@mybot", ""), "İİ x ΩΩΩ");
        assert_eq!(replace_ci("abc", "", "z"), "abc");
    }

    #[test]
    fn telegram_commands_addressed_to_other_bots_are_not_ours() {
        assert!(tg_command_for_us("/help", "mybot"));
        assert!(tg_command_for_us("/model@MyBot groq/x", "mybot"));
        assert!(!tg_command_for_us("/start@otherbot", "mybot"));
        assert!(!tg_command_for_us("hello", "mybot"));
        assert!(!tg_command_for_us("/x@mybot", ""));
    }

    #[test]
    fn model_labels_use_command_syntax() {
        assert_eq!(target_label(&RouteTarget::Auto { tags: vec![] }), "polymind/auto");
        assert_eq!(target_label(&RouteTarget::Auto { tags: vec!["free".into()] }), "polymind/free");
        assert_eq!(target_label(&RouteTarget::Preset { slug: "c".into() }), "@preset/c");
        let m = parse_single("groq/llama").unwrap();
        assert_eq!(parse_single(&target_label(&m)), Some(m));
    }

    #[tokio::test]
    async fn idle_chat_locks_are_dropped() {
        use crate::tests_support::*;
        let gw = Gateway::new(
            FakeRouter::new(vec![]),
            Arc::new(MemStore::default()),
            Arc::new(MemSecrets::default()),
            EventSink::noop(),
            Arc::new(EchoRunner::default()),
        );
        let cfg = ChannelConfig {
            id: "c".into(),
            kind: ChannelKind::Webhook,
            name: "c".into(),
            enabled: true,
            agent_profile_id: None,
            target: None,
            allow_from: vec![],
            require_mention: false,
            settings: Default::default(),
        };
        let ctx = ChanCtx::new(gw, cfg, vec![], 0);
        let held = ctx.lock_for("busy");
        for i in 0..1000 {
            drop(ctx.lock_for(&format!("chat-{i}")));
        }
        let n = ctx.locks.lock().unwrap().len();
        assert!(n <= MAX_IDLE_CHAT_LOCKS + 1, "{n}");
        // a lock still in use is never dropped: the same chat gets the same lock
        assert!(Arc::ptr_eq(&held, &ctx.lock_for("busy")));
    }

    #[test]
    fn pairing_code_shape() {
        let c = pairing_code();
        assert_eq!(c.len(), 6);
        assert!(c.chars().all(|ch| ch.is_ascii_digit()));
    }
}
