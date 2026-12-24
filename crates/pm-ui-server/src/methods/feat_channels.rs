//! Polymind "channels" screens: RPC adapter between the OpenClaw-protocol UI and the Polymind backend.
//!
//! `polymind.channels.*` drive the Polymind Channels page (Telegram, Discord, Slack, webhook accounts);
//! `channels.status`, `channels.pairing.*` and `channels.logout` answer the upstream names that other parts of the
//! app still call. Everything goes through the `pm-gateway` channel runtime (`UiDeps::gateway`) when the host
//! attached one: saving, enabling and disabling a channel starts and stops its runtime task, tokens live in the
//! secret store under `channel:<id>`.
//!
//! Without a gateway (demo server, tests) channels are only stored (same kv rows the gateway reads when it
//! starts), tokens stay in process memory and the connection test is a clearly marked simulation that never
//! touches the network.
//!
//! Secrets: a token travels once in `token` / `appToken`; responses carry only "set" and the last four characters.
//! The one exception is a freshly generated webhook secret, returned once by the save that created it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use pm_gateway::PairingInfo;
use pm_types::*;
use serde_json::{json, Map, Value};

use crate::convert::{parse_target, target_to_string};
use crate::ctx::UiCtx;
use crate::wire::*;

pub const METHODS: &[&str] = &[
    "polymind.channels.list",
    "polymind.channels.save",
    "polymind.channels.setEnabled",
    "polymind.channels.delete",
    "polymind.channels.test",
    "polymind.channels.pairing.list",
    "polymind.channels.pairing.approve",
    "polymind.channels.pairing.reject",
    // "channels.status" is advertised by the core list; this module answers it first.
    "channels.pairing.list",
    "channels.pairing.approve",
    "channels.pairing.dismiss",
    "channels.logout",
];

const EV_CHANGED: &str = "polymind.channels.changed";
const CH_PREFIX: &str = "gateway/channels/";
const MAX_ALLOW: usize = 200;
const PAIRING_PER_CHANNEL: u64 = 20;
const PAIRING_TTL_MS: u64 = 600_000;

pub async fn dispatch(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    let r = route(ctx, method, p).await?;
    // Errors (and the simulated test's detail) are read by the user: they follow the UI language.
    if !crate::translate::prefers_turkish(ctx) {
        return Some(r);
    }
    Some(match r {
        Err(mut e) => {
            e.message = tr_message(&e.message);
            Err(e)
        }
        // the simulated check and the runtime's fixed results; a platform's own error text stays as it came
        Ok(mut v) if method == "polymind.channels.test" => {
            if let Some(s) = v["detail"].as_str().map(tr_message) {
                v["detail"] = json!(s);
            }
            Ok(v)
        }
        ok => ok,
    })
}

async fn route(ctx: &Arc<UiCtx>, method: &str, p: &Value) -> Option<RpcResult> {
    Some(match method {
        "polymind.channels.list" => list(ctx).await,
        "polymind.channels.save" => save(ctx, p).await,
        "polymind.channels.setEnabled" => set_enabled(ctx, p).await,
        "polymind.channels.delete" => delete(ctx, p).await,
        "polymind.channels.test" => test(ctx, p).await,
        "polymind.channels.pairing.list" => pairing_list(ctx).await,
        "polymind.channels.pairing.approve" => pairing_resolve(ctx, p, true).await,
        "polymind.channels.pairing.reject" => pairing_resolve(ctx, p, false).await,
        "channels.status" => upstream_status(ctx).await,
        "channels.pairing.list" => upstream_pairing_list(ctx).await,
        "channels.pairing.approve" => upstream_pairing_resolve(ctx, p, true).await,
        "channels.pairing.dismiss" => upstream_pairing_resolve(ctx, p, false).await,
        "channels.logout" => upstream_logout(ctx, p).await,
        _ => return None,
    })
}

// ------------------------------------------------------------ Turkish messages

/// English message -> Turkish. `{}` stands for the one variable part.
const TR_MESSAGES: &[(&str, &str)] = &[
    ("Choose a channel type.", "Bir kanal türü seçin."),
    ("Unknown channel type: {}.", "Bilinmeyen kanal türü: {}."),
    ("The type of an existing channel cannot be changed.", "Var olan bir kanalın türü değiştirilemez."),
    ("The name must be 1 to 80 characters.", "Ad 1 ile 80 karakter arasında olmalı."),
    ("Give the channel a name.", "Kanala bir ad verin."),
    ("That agent does not exist.", "Bu ajan yok."),
    ("The model must look like provider/model, polymind/auto or polymind/free.", "Model sağlayıcı/model, polymind/auto ya da polymind/free biçiminde olmalı."),
    ("An allowed sender is not valid: at most 128 characters, without control or text-direction characters.", "İzinli gönderenlerden biri geçerli değil: en fazla 128 karakter olmalı, kontrol ya da yazı yönü karakteri içermemeli."),
    ("At most {} allowed senders.", "En fazla {} izinli gönderen eklenebilir."),
    ("The outgoing address must start with http:// or https:// and name a host.", "Giden adres http:// veya https:// ile başlamalı ve bir sunucu adı içermeli."),
    ("The outgoing address must not contain invisible or text-direction characters.", "Giden adres görünmeyen karakter ya da yazı yönü karakteri içermemeli."),
    ("{} must not be empty", "{} boş olmamalı"),
    ("The outgoing address must not contain a user name or password.", "Giden adres kullanıcı adı ya da parola içermemeli."),
    ("That model is not known to Polymind. Pick one from the list.", "Bu model Polymind'da tanımlı değil. Listeden bir model seçin."),
    ("The outgoing address must be on the public internet, not this computer or a private network.", "Giden adres bu bilgisayarda ya da özel bir ağda değil, genel internette olmalı."),
    ("The default destination is not valid: at most 128 characters, without control or text-direction characters.", "Varsayılan hedef geçerli değil: en fazla 128 karakter olmalı, kontrol ya da yazı yönü karakteri içermemeli."),
    ("That token is too long: at most 4096 characters.", "Bu anahtar çok uzun: en fazla 4096 karakter olabilir."),
    ("That app token is too long: at most 4096 characters.", "Bu uygulama anahtarı çok uzun: en fazla 4096 karakter olabilir."),
    ("That token is not valid: it must not contain spaces or line breaks.", "Bu anahtar geçerli değil: boşluk ya da satır sonu içermemeli."),
    ("That app token is not valid: it must not contain spaces or line breaks.", "Bu uygulama anahtarı geçerli değil: boşluk ya da satır sonu içermemeli."),
    ("{} must be text", "{} metin olmalı"),
    ("{} must be true or false", "{} true ya da false olmalı"),
    ("{} must be a list of texts", "{} bir metin listesi olmalı"),
    ("{} must be an object", "{} bir nesne olmalı"),
    ("A token is required before this channel can be turned on.", "Bu kanalı açmadan önce bir anahtar (token) girin."),
    ("Slack also needs the app-level token (xapp-...) for Socket Mode.", "Slack, Socket Mode için uygulama düzeyindeki anahtarı (xapp-...) da istiyor."),
    ("The channel was not saved.", "Kanal kaydedilemedi."),
    ("That channel no longer exists.", "Bu kanal artık yok."),
    ("id required", "Kimlik gerekli."),
    ("enabled required", "Açık/kapalı bilgisi gerekli."),
    ("channelId required", "Kanal kimliği gerekli."),
    ("code required", "Eşleştirme kodu gerekli."),
    ("accountId required", "Hesap kimliği gerekli."),
    ("requestId required", "İstek kimliği gerekli."),
    ("The channel runtime is not attached to this server, so there are no pairing requests.", "Kanal çalışma ortamı bu sunucuya bağlı değil; bu yüzden eşleştirme isteği yok."),
    ("This pairing request expired or was already handled.", "Bu eşleştirme isteğinin süresi doldu ya da zaten yanıtlandı."),
    ("Simulated check (demo server): the token is stored, nothing was sent to the platform.", "Simülasyon denemesi (demo sunucusu): anahtar kayıtlı, platforma hiçbir şey gönderilmedi."),
    ("No token is stored for this channel.", "Bu kanal için kayıtlı bir anahtar yok."),
    ("Slack also needs the app-level token (xapp-...) before it can connect.", "Slack bağlanabilmek için uygulama düzeyindeki anahtarı (xapp-...) da istiyor."),
    ("The name must not contain line breaks, control or text-direction characters.", "Ad satır sonu, kontrol ya da yazı yönü karakteri içermemeli."),
    ("The outgoing address has a hidden part. Type the whole address again.", "Giden adresin bir bölümü gizli. Adresin tamamını yeniden yazın."),
    ("not found: channel {}", "Bu kanal artık yok."),
    // results of a real connection test (pm-gateway)
    ("no token is stored for this channel", "Bu kanal için kayıtlı bir anahtar yok."),
    ("no webhook secret is stored yet; save the channel to generate one", "Henüz kayıtlı bir webhook gizli anahtarı yok; oluşturmak için kanalı kaydedin."),
    ("{} accepted the bot token.", "{} bot anahtarını kabul etti."),
    ("The bot token works, but the app-level token (xapp-...) for Socket Mode is missing.", "Bot anahtarı çalışıyor, ancak Socket Mode için uygulama düzeyindeki anahtar (xapp-...) eksik."),
    ("The webhook secret is stored. Nothing was sent.", "Webhook gizli anahtarı kayıtlı. Hiçbir şey gönderilmedi."),
];

fn tr_message(msg: &str) -> String {
    // "<Platform> is not available: <reason>" (a kind Polymind does not ship)
    if let Some(i) = KINDS.iter().find(|i| i.kind.is_none() && msg == format!("{} is not available: {}", i.label, i.reason)) {
        return format!("{} kullanılamıyor: Polymind'da bu platform için bir bağlayıcı yok.", i.label);
    }
    super::feat_automation::tr_lookup(TR_MESSAGES, msg).unwrap_or_else(|| msg.to_string())
}

// ------------------------------------------------------------------ kinds

struct KindInfo {
    id: &'static str,
    label: &'static str,
    kind: Option<ChannelKind>,
    /// Why a kind Polymind does not ship is unavailable.
    reason: &'static str,
}

const KINDS: &[KindInfo] = &[
    KindInfo { id: "telegram", label: "Telegram", kind: Some(ChannelKind::Telegram), reason: "" },
    KindInfo { id: "discord", label: "Discord", kind: Some(ChannelKind::Discord), reason: "" },
    KindInfo { id: "slack", label: "Slack", kind: Some(ChannelKind::Slack), reason: "" },
    KindInfo { id: "webhook", label: "Webhook", kind: Some(ChannelKind::Webhook), reason: "" },
    KindInfo { id: "whatsapp", label: "WhatsApp", kind: None, reason: "WhatsApp needs a linked phone session; Polymind has no WhatsApp connector." },
    KindInfo { id: "signal", label: "Signal", kind: None, reason: "Polymind has no Signal connector (it needs the signal-cli daemon)." },
    KindInfo { id: "imessage", label: "iMessage", kind: None, reason: "Polymind has no iMessage connector." },
    KindInfo { id: "matrix", label: "Matrix", kind: None, reason: "Polymind has no Matrix connector yet." },
    KindInfo { id: "msteams", label: "Microsoft Teams", kind: None, reason: "Polymind has no Microsoft Teams connector yet." },
];

fn kind_id(k: ChannelKind) -> &'static str {
    match k {
        ChannelKind::Telegram => "telegram",
        ChannelKind::Discord => "discord",
        ChannelKind::Slack => "slack",
        ChannelKind::Webhook => "webhook",
    }
}

fn kind_label(k: ChannelKind) -> &'static str {
    KINDS.iter().find(|i| i.kind == Some(k)).map(|i| i.label).unwrap_or("Channel")
}

fn parse_kind(s: &str) -> Result<ChannelKind, RpcError> {
    match KINDS.iter().find(|i| i.id == s) {
        Some(KindInfo { kind: Some(k), .. }) => Ok(*k),
        Some(i) => Err(RpcError::invalid(format!("{} is not available: {}", i.label, i.reason))),
        None => Err(RpcError::invalid(format!("Unknown channel type: {s}."))),
    }
}

/// The text form `parse_target` reads back ("polymind/free" keeps its tag).
fn model_string(t: &RouteTarget) -> String {
    match t {
        RouteTarget::Auto { tags } if tags.iter().any(|x| x == "free") => "polymind/free".into(),
        other => target_to_string(other),
    }
}

fn catalog() -> Value {
    Value::Array(
        KINDS
            .iter()
            .map(|i| {
                json!({
                    "id": i.id,
                    "label": i.label,
                    "available": i.kind.is_some(),
                    "reason": if i.kind.is_some() { Value::Null } else { json!(i.reason) },
                })
            })
            .collect(),
    )
}

// ------------------------------------------------------- demo / no-gateway

/// Set by demo hosts: channels are then only stored and tested by simulation, even when a gateway is attached,
/// so a demo never opens a connection to a chat platform.
pub const SIMULATE_ENV: &str = "POLYMIND_CHANNELS_SIMULATE";

/// The channel runtime, or `None` when the host did not attach one or asked for simulation.
fn runtime(ctx: &Arc<UiCtx>) -> Option<&Arc<pm_gateway::Gateway>> {
    if std::env::var_os(SIMULATE_ENV).is_some_and(|v| !v.is_empty() && v != "0") {
        return None;
    }
    ctx.deps.gateway.as_ref()
}

#[derive(Default)]
struct Detached {
    /// (channel id, label) -> secret. In memory only: the real secret store belongs to the channel runtime.
    secrets: HashMap<(String, String), String>,
}

fn detached() -> &'static Mutex<Detached> {
    static D: OnceLock<Mutex<Detached>> = OnceLock::new();
    D.get_or_init(Default::default)
}

fn dget(id: &str, label: &str) -> Option<String> {
    detached().lock().unwrap_or_else(|e| e.into_inner()).secrets.get(&(id.to_string(), label.to_string())).cloned().filter(|s| !s.trim().is_empty())
}

fn dset(id: &str, label: &str, v: &str) {
    detached().lock().unwrap_or_else(|e| e.into_inner()).secrets.insert((id.to_string(), label.to_string()), v.to_string());
}

fn ddel(id: &str) {
    detached().lock().unwrap_or_else(|e| e.into_inner()).secrets.retain(|(i, _), _| i != id);
}

fn last4(s: &str) -> String {
    let t = s.trim();
    let n = t.chars().count();
    t.chars().skip(n.saturating_sub(4)).collect()
}

// ------------------------------------------------------------------ rows

struct Row {
    cfg: ChannelConfig,
    connected: bool,
    error: Option<String>,
    handled: u64,
    last_at: Option<i64>,
    pairings: Vec<PairingInfo>,
    token_hint: Option<String>,
    app_hint: Option<String>,
}

async fn rows(ctx: &Arc<UiCtx>) -> Vec<Row> {
    if let Some(gw) = runtime(ctx) {
        let mut out = vec![];
        for st in gw.list_channels().await {
            let (token_hint, app_hint) = gw.channel_secret_hints(&st.config.id).await;
            let pairings = gw.pairing_details(&st.config.id);
            out.push(Row { cfg: st.config, connected: st.connected, error: st.error, handled: st.messages_handled, last_at: st.last_activity_at, pairings, token_hint, app_hint });
        }
        return out;
    }
    let mut out = vec![];
    for (_, v) in ctx.deps.store.kv_list(CH_PREFIX).await.unwrap_or_default() {
        if let Ok(cfg) = serde_json::from_value::<ChannelConfig>(v) {
            let token_hint = dget(&cfg.id, "token").map(|s| last4(&s));
            let app_hint = dget(&cfg.id, "app_token").map(|s| last4(&s));
            out.push(Row { cfg, connected: false, error: None, handled: 0, last_at: None, pairings: vec![], token_hint, app_hint });
        }
    }
    out.sort_by(|a, b| a.cfg.name.cmp(&b.cfg.name).then(a.cfg.id.cmp(&b.cfg.id)));
    out
}

async fn find_row(ctx: &Arc<UiCtx>, id: &str) -> Option<Row> {
    rows(ctx).await.into_iter().find(|r| r.cfg.id == id)
}

fn state_of(r: &Row, attached: bool) -> &'static str {
    if !r.cfg.enabled {
        "disabled"
    } else if !attached {
        "detached"
    } else if r.error.is_some() && !r.connected {
        "error"
    } else if r.connected {
        "running"
    } else {
        "connecting"
    }
}

fn row_json(ctx: &Arc<UiCtx>, r: &Row, base: Option<&str>) -> Value {
    let attached = runtime(ctx).is_some();
    let mut settings = Map::new();
    for k in ["default_to", "url"] {
        if let Some(v) = r.cfg.settings.get(k).filter(|v| !v.trim().is_empty()) {
            settings.insert(k.into(), json!(if k == "url" { mask_address(v) } else { v.clone() }));
        }
    }
    let webhook_path = (r.cfg.kind == ChannelKind::Webhook).then(|| format!("/channels/webhook/{}", r.cfg.id));
    json!({
        "id": r.cfg.id,
        "kind": kind_id(r.cfg.kind),
        "kindLabel": kind_label(r.cfg.kind),
        "name": r.cfg.name,
        "enabled": r.cfg.enabled,
        "state": state_of(r, attached),
        "connected": r.connected,
        "error": r.error,
        "agentProfileId": r.cfg.agent_profile_id,
        "model": r.cfg.target.as_ref().map(model_string),
        "allowFrom": r.cfg.allow_from,
        "requireMention": r.cfg.require_mention,
        "settings": settings,
        "tokenSet": r.token_hint.is_some(),
        "tokenHint": r.token_hint,
        "appTokenSet": r.app_hint.is_some(),
        "appTokenHint": r.app_hint,
        "messagesHandled": r.handled,
        "lastActivityAt": r.last_at,
        "pendingPairings": r.pairings.len(),
        "webhookPath": webhook_path,
        "webhookUrl": webhook_path.as_ref().zip(base).map(|(p, b)| format!("{b}{p}")),
    })
}

async fn gateway_base(ctx: &Arc<UiCtx>) -> (Option<String>, bool) {
    match runtime(ctx) {
        Some(gw) => {
            let st = gw.status().await;
            // Not running: still offer the address it will have once started (from the saved host and port).
            let planned = if st.running { st.url } else { let c = gw.config().await; Some(format!("http://{}:{}", url_host(&c.host), c.port)) };
            (planned, st.running)
        }
        None => (None, false),
    }
}

/// A host as it goes into a URL: an IPv6 address needs brackets ("[::1]").
fn url_host(h: &str) -> String {
    let h = h.trim();
    if h.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{h}]")
    } else {
        h.to_string()
    }
}

fn changed(ctx: &Arc<UiCtx>, id: &str) {
    ctx.emit_event(EV_CHANGED, json!({ "id": id, "ts": now() }));
}

// ------------------------------------------------------------------ list

async fn list(ctx: &Arc<UiCtx>) -> RpcResult {
    let rows = rows(ctx).await;
    let (base, api_running) = gateway_base(ctx).await;
    let agents: Vec<Value> = ctx
        .load_agents()
        .await
        .into_iter()
        .map(|a| json!({ "id": a.id, "handle": a.handle, "name": a.name, "model": target_to_string(&a.target) }))
        .collect();
    let channels: Vec<Value> = rows.iter().map(|r| row_json(ctx, r, base.as_deref())).collect();
    let pending: usize = rows.iter().map(|r| r.pairings.len()).sum();
    Ok(json!({
        "runtime": if runtime(ctx).is_some() { "attached" } else { "detached" },
        "apiServerRunning": api_running,
        "kinds": catalog(),
        "channels": channels,
        "agents": agents,
        "pendingPairings": pending,
        "limits": { "pendingPerChannel": PAIRING_PER_CHANNEL, "ttlMs": PAIRING_TTL_MS },
        "ts": now(),
    }))
}

// ------------------------------------------------------------------ save

struct SaveArgs {
    cfg: ChannelConfig,
    token: Option<String>,
    app_token: Option<String>,
    rotate: bool,
}

const MAX_SECRET: usize = 4096;

fn secret_word(k: &str) -> &'static str {
    if k == "app_token" || k == "appToken" {
        "app token"
    } else {
        "token"
    }
}

/// Whether nothing of `s` can be seen: only spaces, invisible characters and accents without a letter.
pub(super) fn nothing_to_see(s: &str) -> bool {
    pm_remote_proto::names::clean_name(s, usize::MAX).is_none()
}

/// Whether a text of several lines (a description) holds a character nobody can see or that turns the text around.
/// Line breaks and tabs are fine there.
pub(super) fn hidden_in_text(s: &str) -> bool {
    s.split(['\n', '\r', '\t']).any(pm_remote_proto::names::has_hidden)
}

fn clean_secret(p: &Value, k: &str) -> Result<Option<String>, RpcError> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Ok(None)
            } else if t.chars().count() > MAX_SECRET {
                Err(RpcError::invalid(format!("That {} is too long: at most {MAX_SECRET} characters.", secret_word(k))))
            } else if t.chars().any(|c| c.is_whitespace() || pm_remote_proto::names::is_hidden_char(c)) {
                let what = secret_word(k);
                Err(RpcError::invalid(format!("That {what} is not valid: it must not contain spaces or line breaks.")))
            } else {
                Ok(Some(t.to_string()))
            }
        }
        Some(_) => Err(wrong_type(k, "text")),
    }
}

pub(super) fn http_url(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    let host = l.split_once("://").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or("")).unwrap_or("");
    (l.starts_with("http://") || l.starts_with("https://")) && !host.is_empty() && !l.contains(char::is_whitespace) && s.len() <= 2048
}

/// Whether an address carries a user name or password (`https://user:pw@host/`): it would be stored and shown in plain
/// text, so it is refused when saved.
pub(super) fn url_has_login(s: &str) -> bool {
    reqwest::Url::parse(s).is_ok_and(|u| !u.username().is_empty() || u.password().is_some())
}

/// Stands for a secret part of an address that is shown or sent back.
pub(super) const ADDRESS_MASK: &str = "••••••";
pub(super) const ADDRESS_MASKED_CODE: &str = "address_masked";
/// Code of an address with characters nobody can see (the UI words it, as on the Accounts page).
pub(super) const ADDRESS_HIDDEN_CODE: &str = "url_hidden_chars";

/// `%74oken` -> `token`, also when it was escaped more than once. For looking at a part of an address, never for sending.
fn unescape(s: &str) -> String {
    let mut cur = s.to_string();
    for _ in 0..3 {
        let b = cur.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let hex = |at: usize| b.get(at).and_then(|c| char::from(*c).to_digit(16));
            match (b[i], hex(i + 1), hex(i + 2)) {
                (b'%', Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                }
                (c, ..) => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        let next = String::from_utf8_lossy(&out).into_owned();
        if next == cur {
            break;
        }
        cur = next;
    }
    cur
}

/// A part of an address as its receiver reads it, for looking only: unescaped, without hidden characters (`to<U+200B>ken`)
/// and with full-width letters and signs as the plain ones.
fn readable(s: &str) -> String {
    unescape(s)
        .chars()
        .filter(|c| !pm_remote_proto::names::is_hidden_char(*c))
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            c => c,
        })
        .collect()
}

/// `name` of a `name=value` pair in an address whose value is a secret (`?token=...`, a signature). Case and accents do
/// not matter, and all four Turkish i letters are one: a plain `to_lowercase` makes two characters of `İ`, so `ŞİFRE`
/// was not found.
fn secret_query_name(name: &str) -> bool {
    let n = super::sessions::fold_with(&readable(name), true).0;
    // a Greek or Cyrillic letter among Latin ones is there to look like another name
    let mixed = n.chars().any(|c| c.is_ascii_alphabetic()) && n.chars().any(|c| matches!(c, '\u{370}'..='\u{52F}'));
    [
        "key", "token", "secret", "pass", "pwd", "auth", "signature", "credential", "jwt", "bearer", "access", "session", "cookie", "ticket", "parola", "sifre", "anahtar", "kimlik", "gizli",
        "imza", "jeton",
    ]
    .iter()
    .any(|w| n.contains(w))
        || mixed
        || matches!(n.as_str(), "sig" | "code" | "pat" | "sas" | "hmac" | "sid" | "otp" | "pin" | "hash" | "tok" | "pw")
        // too short to say what they are: many services use them for a token or a key
        || matches!(n.as_str(), "t" | "k" | "w" | "s")
}

/// `name` of a setting that says who somebody is: `name:password` in its value is a login.
fn login_name(name: &str) -> bool {
    let n = super::sessions::fold_with(&readable(name), true).0;
    ["user", "usr", "login", "kullanici"].iter().any(|w| n.contains(w))
}

/// Whether `s` is `name:password`.
fn is_login(s: &str) -> bool {
    s.split_once(':').is_some_and(|(name, password)| !name.trim().is_empty() && !password.trim().is_empty())
}

/// Whether a text holds a login of an address, also without a scheme: `//user:password@host`, `user:password@host`,
/// `//token@host`.
fn holds_login(text: &str) -> bool {
    text.match_indices('@').any(|(at, _)| {
        let before = &text[..at];
        match before.rfind("//") {
            Some(i) => at > i + 2,
            None => is_login(before),
        }
    })
}

/// A path segment after which the secret comes: `(hook word, word for a key)`.
fn opens_secret(segment: &str) -> (bool, bool) {
    let word = super::sessions::fold_with(&readable(segment), true).0;
    let hook = word.contains("hook") || word.contains("trigger") || matches!(word.as_str(), "services" | "catch" | "incoming" | "inbound" | "invoke");
    let key = matches!(
        word.as_str(),
        "key" | "keys" | "apikey" | "api-key" | "api_key" | "token" | "tokens" | "secret" | "secrets" | "sifre" | "parola" | "anahtar" | "gizli" | "imza" | "jeton"
    );
    (hook, key)
}

/// Whether a name for a secret stands before its value in a list (`token,abc`, `token|abc`, `token;abc`). One letter is
/// not enough here: `s,m,l` are sizes.
fn holds_listed_secret(text: &str) -> bool {
    let items: Vec<&str> = text.split([',', '|', ';']).map(str::trim).collect();
    items.windows(2).any(|w| w[0].chars().count() > 1 && !w[0].contains([':', '=']) && !w[1].is_empty() && secret_query_name(w[0]))
}

/// Whether a text holds a named secret of its own: `token:abc`, `{"token":"abc"}`, `["token","abc"]`, `Bearer abc`,
/// `<token>abc</token>`, `token,abc`, `/token/abc`, `user=name:abc`, also escaped.
fn holds_named_secret(s: &str) -> bool {
    let text = readable(s);
    let edge = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '+' | '[' | ']');
    let ends_name = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '+' | '{' | '}' | '[' | ']' | '(' | ')' | ',' | ';' | '&' | '?' | '/' | ':' | '=' | '<' | '>');
    let named = text.char_indices().filter(|(_, c)| matches!(c, ':' | '=')).any(|(i, _)| {
        let name = text[..i].trim_end_matches(edge).rsplit(ends_name).next().unwrap_or("");
        let value = text[i + 1..].trim_matches(edge);
        let first = value.split(['"', '\'', ',', ';', '&', '{', '}', '[', ']']).next().unwrap_or("");
        !value.is_empty() && (secret_query_name(name) || (login_name(name) && is_login(first)))
    });
    // a list has no signs between a name and its value
    let listed = || text.trim_start().starts_with('[') && text.split(ends_name).any(secret_query_name);
    let scheme = || text.to_ascii_lowercase().split_once("bearer").is_some_and(|(_, v)| v.starts_with(|c: char| c.is_whitespace() || c == '+') && !v.trim_matches(edge).is_empty());
    let tagged = || {
        text.split('<').skip(1).any(|tag| {
            let name = tag.split(|c: char| c.is_whitespace() || matches!(c, '>' | '/')).next().unwrap_or("");
            tag.split_once('>').is_some_and(|(_, v)| !v.trim().is_empty()) && secret_query_name(name)
        })
    };
    let in_path = || {
        let parts: Vec<&str> = text.split(['/', '\\']).collect();
        (1..parts.len()).any(|i| parts[i..].iter().any(|p| !p.is_empty()) && opens_secret(parts[i - 1]) != (false, false))
    };
    named || listed() || scheme() || tagged() || in_path() || holds_listed_secret(&text)
}

/// Whether a value under a harmless name reads like a key: a long run of letters and digits, not words or a date.
fn looks_random(v: &str) -> bool {
    v.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_')).any(|run| {
        let run: Vec<char> = run.chars().filter(|c| c.is_alphanumeric()).collect();
        let digit = run.iter().any(char::is_ascii_digit);
        let letter = run.iter().any(|c| c.is_alphabetic());
        let capitals = run.iter().skip(1).filter(|c| c.is_uppercase()).count();
        run.len() >= 32 || (run.len() >= 16 && letter && (digit || capitals >= 3))
    })
}

/// Whether a part of an address without a name has to be hidden.
fn hides_secret(part: &str) -> bool {
    looks_random(part) || looks_random(&readable(part)) || holds_named_secret(part) || holds_login(&readable(part))
}

/// One `name=value` setting of an address (or a part without `=`) as it is shown. A value that holds more settings
/// (`a=1;token=x`) is read on.
fn mask_param(piece: &str) -> String {
    let Some((name, value)) = piece.split_once('=').filter(|(_, v)| !v.is_empty()) else {
        return if hides_secret(piece) { ADDRESS_MASK.to_string() } else { piece.to_string() };
    };
    if hides_secret(name) {
        return ADDRESS_MASK.to_string();
    }
    let plain = unescape(value);
    // another address, or settings packed into the value, can carry a login or a key of its own
    let packed = plain.contains("://") || (plain != value && plain.contains('='));
    // `;` and `?` start another setting, but inside a JSON value they are part of a text
    let structured = readable(value).trim_start().starts_with(['{', '[']);
    let next = value.find([';', '?']).filter(|_| !structured);
    let login = holds_login(&readable(value)) || (login_name(name) && is_login(&readable(value)));
    if secret_query_name(name) || packed || login || holds_listed_secret(&readable(value)) || looks_random(value) || hides_secret(&value[..next.unwrap_or(value.len())]) {
        return format!("{name}={ADDRESS_MASK}");
    }
    match next {
        Some(i) => format!("{name}={}{}", &value[..=i], mask_param(&value[i + 1..])),
        None => piece.to_string(),
    }
}

/// Whether a path segment is made of words (`api`, `v1`, `prod-orders`), so that it can be shown.
fn plain_segment(seg: &str) -> bool {
    seg.chars().count() <= 40
        && seg.chars().filter(char::is_ascii_digit).count() <= 2
        && seg.split(|c: char| !c.is_alphanumeric()).all(|w| w.chars().count() <= 15 && !w.chars().skip(1).any(char::is_uppercase))
}

/// The path of an address as it is shown. Most webhook services put the secret there (`/services/T../B../<secret>`,
/// `/api/webhooks/<id>/<token>`): all that follows a hook word or the word for a key is hidden, and elsewhere every segment that is not words.
/// A plain word behind any other word (`/rooms/abc`) is shown: hiding it would hide the whole of every address.
fn mask_path(path: &str) -> String {
    let mut out = String::new();
    let (mut after_hook, mut after_key) = (false, false);
    for part in path.split_inclusive(['/', '\\']) {
        let seg = part.trim_end_matches(['/', '\\']);
        if !seg.is_empty() {
            let (head, params) = seg.split_once(';').map_or((seg, None), |(h, p)| (h, Some(p)));
            if after_hook || after_key || !plain_segment(head) || looks_random(&readable(head)) {
                out.push_str(ADDRESS_MASK);
            } else {
                out.push_str(&mask_param(head));
            }
            for p in params.into_iter().flat_map(|p| p.split(';')) {
                out.push(';');
                out.push_str(&mask_param(p));
            }
            let (hook, key) = opens_secret(head);
            after_hook |= hook;
            after_key |= key;
        }
        out.push_str(&part[seg.len()..]);
    }
    out
}

/// The settings after `?` or `#` as they are shown. A page address of its own (`#/token/<secret>?a=1`) is read as a path.
fn mask_settings(settings: &str) -> String {
    let params = |s: &str| s.split('&').map(mask_param).collect::<Vec<_>>().join("&");
    let first = settings.split(['=', '&', '?']).next().unwrap_or("");
    if !first.contains(['/', '\\']) {
        return params(settings);
    }
    match settings.split_once('?') {
        Some((path, query)) => format!("{}?{}", mask_path(path), params(query)),
        None => mask_path(settings),
    }
}

/// Services that give every user a host name of their own, and that name is all a caller needs to know.
const KEY_HOSTS: &[&str] = &[".m.pipedream.net", ".x.pipedream.net", ".webhook.site", ".requestcatcher.com"];

/// The host of an address as it is shown: a part in front of the domain that is or looks like a key is hidden. The last
/// two parts are always shown: they are the public name of the receiver, and the user has to see where the results go.
/// A short key of letters only under a service that is not in `KEY_HOSTS` is shown: it looks like any other host name.
fn mask_host(host: &str) -> String {
    if host.starts_with('[') {
        return host.to_string();
    }
    let read = readable(host).to_ascii_lowercase();
    let name = read.split(':').next().unwrap_or("").trim_end_matches('.');
    // how many parts at the end belong to the service
    let service = KEY_HOSTS.iter().find(|k| name.ends_with(*k)).map(|k| k.matches('.').count());
    let labels: Vec<&str> = host.split('.').collect();
    let port_or_dot = usize::from(labels.last().is_some_and(|l| l.is_empty() || l.starts_with(':')));
    let count = labels.len() - port_or_dot;
    let shown = |(i, label): (usize, &&str)| {
        let from_end = count.saturating_sub(i);
        let hide = !label.is_empty() && from_end > service.unwrap_or(2) && (service.is_some() || key_label(&readable(label)));
        if hide { ADDRESS_MASK.to_string() } else { label.to_string() }
    };
    labels.iter().enumerate().map(shown).collect::<Vec<_>>().join(".")
}

/// Whether a part of a host name reads like a key: a run of 10 or more letters and digits with at least two digits
/// between or before letters (`production2024` is a word and a year). `xn--` is a name in another script.
fn key_label(label: &str) -> bool {
    !label.to_ascii_lowercase().starts_with("xn--")
        && (looks_random(label)
            || label.split(|c: char| !c.is_alphanumeric()).any(|run| {
                let word = run.trim_end_matches(|c: char| c.is_ascii_digit());
                run.chars().count() >= 10 && word.chars().filter(char::is_ascii_digit).count() >= 2
            }))
}

/// An address as it is shown: a login (`user:password@`), a key in the host name, the parts of the path that can be a key and the values of
/// secret settings (in the query, after `;` or `#`) are masked. When in doubt a part is hidden: the form keeps the
/// stored address as long as nobody edits it.
pub(super) fn mask_address(url: &str) -> String {
    let (scheme, rest) = url.find("://").map_or(("", url), |i| url.split_at(i + 3));
    let (host, tail) = rest.split_at(rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len()));
    let mut out = scheme.to_string();
    match host.rfind('@') {
        Some(at) => out.push_str(&format!("{ADDRESS_MASK}@{}", mask_host(&host[at + 1..]))),
        None => out.push_str(&mask_host(host)),
    }
    let (before, fragment) = tail.split_once('#').map_or((tail, None), |(b, f)| (b, Some(f)));
    let (path, query) = before.split_once('?').map_or((before, None), |(p, q)| (p, Some(q)));
    out.push_str(&mask_path(path));
    for (sign, settings) in [('?', query), ('#', fragment)] {
        let Some(settings) = settings else { continue };
        out.push(sign);
        out.push_str(&mask_settings(settings));
    }
    out
}

/// The address a form sent: the masked form of the stored one (nobody edited it) means the stored one.
pub(super) fn unmask_address<'a>(typed: &'a str, stored: Option<&'a str>) -> &'a str {
    stored.filter(|s| typed.contains(ADDRESS_MASK) && mask_address(s) == typed).unwrap_or(typed)
}

/// Whether an outgoing address points into this computer or a private network: loopback, private, link-local (cloud
/// metadata services live at 169.254.169.254), carrier-grade NAT, unique-local IPv6, unspecified, multicast, reserved,
/// and names that only a local network or a test knows (`localhost`, `*.local`, `*.internal`, `*.home`, `*.test`, `fritz.box`). Read with the same parser the sender uses, so
/// `http://2852039166/` and `http://0xa9fea9fe/` count as 169.254.169.254. An IPv6 address that carries an IPv4 one
/// (mapped, compatible, translated, NAT64, 6to4) counts as that one. An address that does not parse counts as private
/// (refused). A public name that leads to a private address (`127.0.0.1.nip.io`) is found when the result is sent:
/// saving asks no name server.
pub(super) fn private_network_url(s: &str) -> bool {
    use std::net::IpAddr;
    let Ok(u) = reqwest::Url::parse(s) else { return true };
    let Some(host) = u.host_str() else { return true };
    let host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => private_v4(ip),
        Ok(IpAddr::V6(ip)) => private_v6(ip),
        Err(_) => {
            host == "localhost"
                // the name of a home router; other names in `.box` are public
                || host == "fritz.box"
                || LOCAL_NAMES.iter().any(|suf| host.ends_with(suf))
                || !host.contains('.')
        }
    }
}

/// Endings of names that may lead into a local network: reserved for local use or tests, or never given out because so many
/// routers and company networks use them (RFC 2606, 6761, 6762 appendix G, 7686, 9476). `.invalid` and `.example` are not
/// here: they are reserved so that they never resolve, which makes them the safe names for tests.
const LOCAL_NAMES: &[&str] = &[
    ".localhost", ".localdomain", ".local", ".internal", ".intranet", ".private", ".lan", ".home", ".home.arpa", ".corp", ".mail", ".test", ".onion", ".alt",
    ".localnet", ".workgroup", ".svc", ".fritz.box",
];

fn private_v4(ip: std::net::Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() || ip.is_documentation()
        || o[0] == 0
        || o[0] >= 240
        || (o[0] == 100 && (o[1] & 0xC0) == 64)
        || (o[0] == 198 && (o[1] & 0xFE) == 18)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        // the old 6to4 relays
        || (o[0] == 192 && o[1] == 88 && o[2] == 99)
}

fn private_v6(ip: std::net::Ipv6Addr) -> bool {
    let s = ip.segments();
    let v4 = |a: u16, b: u16| private_v4(std::net::Ipv4Addr::from((u32::from(a) << 16) | u32::from(b)));
    match s {
        // ::a.b.c.d (also :: and ::1), ::ffff:a.b.c.d, ::ffff:0:a.b.c.d, 64:ff9b::a.b.c.d
        [0, 0, 0, 0, 0, 0, a, b] | [0, 0, 0, 0, 0, 0xFFFF, a, b] | [0, 0, 0, 0, 0xFFFF, 0, a, b] | [0x64, 0xFF9B, 0, 0, 0, 0, a, b] => v4(a, b),
        // 6to4
        [0x2002, a, b, ..] => v4(a, b),
        // Teredo and the other special ranges of 2001::/23, both documentation ranges
        [0x2001, 0..=0x1FF, ..] | [0x2001, 0xDB8, ..] | [0x3FFF, 0..=0xFFF, ..] => true,
        // public addresses are all in 2000::/3: this leaves out unique-local, link-local, site-local, multicast, discard,
        // the NAT64 of the own network, segment routing (5f00::/16) and what nobody was given yet
        [first, ..] => (first & 0xE000) != 0x2000,
    }
}

/// A channel's model must be one Polymind knows: a provider/model from a listing or the catalog, or a saved preset.
async fn check_target_known(ctx: &Arc<UiCtx>, t: &RouteTarget) -> Result<(), RpcError> {
    super::polymind_accounts::check_target_known(ctx, t, "model")
        .await
        .map_err(|_| RpcError::invalid("That model is not known to Polymind. Pick one from the list.").with_detail_code("unknown_model"))
}

/// Warnings for a saved channel the page shows next to it (not errors): a subscription CLI model on a bot that anyone
/// can write to spends the owner's own subscription on strangers.
async fn save_warnings(ctx: &Arc<UiCtx>, cfg: &ChannelConfig) -> Vec<&'static str> {
    let mut v = vec![];
    // A webhook has no allow list to fill: its callers prove themselves with the channel's secret, so the warning
    // would ask for something the user cannot do (the page hides it there too).
    if cfg.kind == ChannelKind::Webhook {
        return v;
    }
    if let Some(RouteTarget::Model { model, .. }) = &cfg.target {
        let subscription = ctx.deps.router.list_providers().await.iter().any(|s| s.config.id == model.provider && s.config.tier == ProviderTier::Subscription);
        if subscription && cfg.allow_from.is_empty() {
            v.push("subscription_model_public");
        }
    }
    v
}

/// Code of a channel id that is blank.
const BLANK_ID: &str = "CHANNEL_ID_REQUIRED";

/// Code of a setting that has the wrong type (the UI words it).
pub(super) const WRONG_TYPE: &str = "wrong_type";

/// An id that is there but blank is refused: it is a mistake of the caller, and reading it as "not given" does something
/// else than was asked (a new channel instead of a change, every run of a project instead of one).
pub(super) fn blank(k: &str, code: &str) -> RpcError {
    RpcError::invalid(format!("{k} must not be empty")).with_detail_code(code)
}

/// A setting of the wrong type is refused. It used to be ignored, or to count as "clear this": `allowFrom: "ali"` emptied
/// the allowed senders and answered ok.
pub(super) fn wrong_type(k: &str, wanted: &str) -> RpcError {
    RpcError::invalid(format!("{k} must be {wanted}")).with_detail_code(WRONG_TYPE)
}

fn check_types(p: &Value) -> Result<(), RpcError> {
    for k in ["id", "kind", "name", "agentProfileId", "model"] {
        if p.get(k).is_some_and(|v| !v.is_null() && !v.is_string()) {
            return Err(wrong_type(k, "text"));
        }
    }
    if p.get("id").and_then(Value::as_str).is_some_and(|id| id.trim().is_empty()) {
        return Err(blank("id", BLANK_ID));
    }
    for k in ["enabled", "requireMention", "rotateSecret"] {
        if p.get(k).is_some_and(|v| !v.is_null() && !v.is_boolean()) {
            return Err(wrong_type(k, "true or false"));
        }
    }
    // null too: an empty list has to be said, it decides who may write to the agent
    if p.get("allowFrom").is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Value::is_string))) {
        return Err(wrong_type("allowFrom", "a list of texts"));
    }
    match p.get("settings") {
        None | Some(Value::Null) => {}
        Some(Value::Object(s)) => {
            if let Some(k) = ["default_to", "url"].into_iter().find(|k| s.get(*k).is_some_and(|v| !v.is_null() && !v.is_string())) {
                return Err(wrong_type(&format!("settings.{k}"), "text"));
            }
        }
        Some(_) => return Err(wrong_type("settings", "an object")),
    }
    Ok(())
}

async fn build_cfg(ctx: &Arc<UiCtx>, p: &Value, existing: Option<&Row>) -> Result<SaveArgs, RpcError> {
    let mut cfg = match existing {
        Some(r) => r.cfg.clone(),
        None => {
            let kind = parse_kind(p_str(p, "kind").ok_or_else(|| RpcError::invalid("Choose a channel type."))?)?;
            ChannelConfig { id: String::new(), kind, name: String::new(), enabled: true, agent_profile_id: None, target: None, allow_from: vec![], require_mention: true, settings: Default::default() }
        }
    };
    if let (Some(r), Some(k)) = (existing, p_str(p, "kind")) {
        if parse_kind(k)? != r.cfg.kind {
            return Err(RpcError::invalid("The type of an existing channel cannot be changed."));
        }
    }
    if let Some(n) = p.get("name").and_then(Value::as_str) {
        let n = n.trim();
        if n.is_empty() || n.chars().count() > 80 {
            return Err(RpcError::invalid("The name must be 1 to 80 characters."));
        }
        if pm_remote_proto::names::has_hidden(n) || nothing_to_see(n) {
            return Err(RpcError::invalid("The name must not contain line breaks, control or text-direction characters.").with_detail_code(super::users::HIDDEN_CHARS_CODE));
        }
        cfg.name = n.to_string();
    }
    if cfg.name.trim().is_empty() {
        return Err(RpcError::invalid("Give the channel a name."));
    }
    if let Some(b) = p_bool(p, "enabled") {
        cfg.enabled = b;
    }
    if let Some(b) = p_bool(p, "requireMention") {
        cfg.require_mention = b;
    }
    if p_has(p, "agentProfileId") {
        let a = p_str(p, "agentProfileId").unwrap_or("").trim();
        if a.is_empty() {
            cfg.agent_profile_id = None;
        } else {
            if !ctx.load_agents().await.iter().any(|x| x.id == a) {
                return Err(RpcError::invalid("That agent does not exist."));
            }
            cfg.agent_profile_id = Some(a.to_string());
        }
    }
    if p_has(p, "model") {
        let m = p_str(p, "model").unwrap_or("").trim();
        cfg.target = if m.is_empty() { None } else { Some(parse_target(m).ok_or_else(|| RpcError::invalid("The model must look like provider/model, polymind/auto or polymind/free."))?) };
        if let Some(t) = &cfg.target {
            check_target_known(ctx, t).await?;
        }
    }
    if p_has(p, "allowFrom") {
        let mut list: Vec<String> = vec![];
        for s in p_str_list(p, "allowFrom") {
            let s = s.trim().to_string();
            let norm = |x: &str| x.trim().trim_start_matches('@').to_lowercase();
            if s.is_empty() || list.iter().any(|x| norm(x) == norm(&s)) {
                continue;
            }
            if s.chars().count() > 128 || pm_remote_proto::names::has_hidden(&s) || nothing_to_see(&s) {
                return Err(RpcError::invalid("An allowed sender is not valid: at most 128 characters, without control or text-direction characters."));
            }
            // checked while reading, so a huge list is refused before the duplicate check gets slow
            if list.len() >= MAX_ALLOW {
                return Err(RpcError::invalid(format!("At most {MAX_ALLOW} allowed senders.")));
            }
            list.push(s);
        }
        cfg.allow_from = list;
    }
    if let Some(Value::Object(s)) = p.get("settings") {
        for k in ["default_to", "url"] {
            if let Some(v) = s.get(k) {
                let v = v.as_str().unwrap_or("").trim();
                if v.is_empty() {
                    cfg.settings.remove(k);
                } else {
                    let v = if k == "url" { unmask_address(v, cfg.settings.get(k).map(String::as_str)) } else { v }.to_string();
                    let v = v.as_str();
                    if k == "url" && v.contains(ADDRESS_MASK) {
                        return Err(RpcError::invalid("The outgoing address has a hidden part. Type the whole address again.").with_detail_code(ADDRESS_MASKED_CODE));
                    }
                    // an address an earlier version saved must not block the other changes of the form
                    if k == "url" && v.chars().any(pm_remote_proto::names::is_hidden_char) && cfg.settings.get(k).map(String::as_str) != Some(v) {
                        return Err(RpcError::invalid("The outgoing address must not contain invisible or text-direction characters.").with_detail_code(ADDRESS_HIDDEN_CODE));
                    }
                    if k == "url" && !http_url(v) {
                        return Err(RpcError::invalid("The outgoing address must start with http:// or https:// and name a host."));
                    }
                    if k == "url" && url_has_login(v) {
                        return Err(RpcError::invalid("The outgoing address must not contain a user name or password."));
                    }
                    if k == "url" && private_network_url(v) {
                        return Err(RpcError::invalid("The outgoing address must be on the public internet, not this computer or a private network.").with_detail_code("private_network_url"));
                    }
                    if k == "default_to" && (v.chars().count() > 128 || pm_remote_proto::names::has_hidden(v) || nothing_to_see(v)) {
                        return Err(RpcError::invalid("The default destination is not valid: at most 128 characters, without control or text-direction characters."));
                    }
                    cfg.settings.insert(k.into(), v.to_string());
                }
            }
        }
    }
    // Test hooks and one-shot flags are never taken from the UI.
    cfg.settings.remove("generated_secret");
    cfg.settings.remove("rotate_secret");
    cfg.settings.remove("app_token");
    let token = clean_secret(p, "token")?;
    let app_token = clean_secret(p, "appToken")?;
    let rotate = p_bool(p, "rotateSecret").unwrap_or(false);
    if cfg.enabled && cfg.kind != ChannelKind::Webhook {
        let has_token = token.is_some() || existing.is_some_and(|r| r.token_hint.is_some());
        if !has_token {
            return Err(RpcError::invalid("A token is required before this channel can be turned on."));
        }
        if cfg.kind == ChannelKind::Slack && !(app_token.is_some() || existing.is_some_and(|r| r.app_hint.is_some())) {
            return Err(RpcError::invalid("Slack also needs the app-level token (xapp-...) for Socket Mode."));
        }
    }
    Ok(SaveArgs { cfg, token, app_token, rotate })
}

/// Persist the channel (starting or stopping its runtime). Returns the stored row and a webhook secret that was
/// generated by this call.
async fn persist(ctx: &Arc<UiCtx>, mut a: SaveArgs) -> Result<(Row, Option<String>), RpcError> {
    if a.cfg.id.trim().is_empty() {
        a.cfg.id = new_id();
    }
    let id = a.cfg.id.clone();
    let mut generated: Option<String> = None;
    if let Some(gw) = runtime(ctx) {
        let mut cfg = a.cfg.clone();
        if let Some(app) = &a.app_token {
            cfg.settings.insert("app_token".into(), app.clone());
        }
        if a.rotate {
            cfg.settings.insert("rotate_secret".into(), "true".into());
        }
        let mut st = gw.save_channel(cfg, a.token.clone()).await.map_err(|e| RpcError::invalid(e.to_string()))?;
        generated = st.config.settings.remove("generated_secret");
    } else {
        if let Some(t) = &a.token {
            dset(&id, "token", t);
        }
        if let Some(t) = &a.app_token {
            dset(&id, "app_token", t);
        }
        if a.cfg.kind == ChannelKind::Webhook && a.token.is_none() && (a.rotate || dget(&id, "token").is_none()) {
            let s = format!("pmh_{}{}", new_id().replace('-', ""), new_id().replace('-', ""));
            dset(&id, "token", &s);
            generated = Some(s);
        }
        let v = serde_json::to_value(&a.cfg).map_err(|e| RpcError::invalid(e.to_string()))?;
        ctx.deps.store.kv_set(&format!("{CH_PREFIX}{id}"), &v).await.map_err(|e| RpcError::invalid(e.to_string()))?;
    }
    changed(ctx, &id);
    let row = find_row(ctx, &id).await.ok_or_else(|| RpcError::invalid("The channel was not saved."))?;
    Ok((row, generated))
}

/// Held while a channel is saved, switched or deleted. Each change reads the stored channel and writes all of it back:
/// without the lock two windows overwrite each other, and a channel deleted in one comes back from the other.
static WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn save(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    // before the id is read: an id that is not text must not make a new channel
    check_types(p)?;
    let _writing = WRITES.lock().await;
    let existing = match p_str(p, "id").map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => Some(find_row(ctx, id).await.ok_or_else(|| RpcError::invalid("That channel no longer exists."))?),
        None => None,
    };
    // From the check of the model to the save: a provider deleted now is gone before the check, or its delete names this
    // channel (S2-252).
    let config = ctx.config_lock.lock().await;
    let args = build_cfg(ctx, p, existing.as_ref()).await?;
    let warnings = save_warnings(ctx, &args.cfg).await;
    let (row, generated) = persist(ctx, args).await?;
    drop(config);
    let (base, _) = gateway_base(ctx).await;
    Ok(json!({ "channel": row_json(ctx, &row, base.as_deref()), "generatedSecret": generated, "created": existing.is_none(), "warnings": warnings }))
}

async fn set_enabled(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    let enabled = p_bool(p, "enabled").ok_or_else(|| RpcError::invalid("enabled required").with_detail_code(WRONG_TYPE))?;
    let _writing = WRITES.lock().await;
    let existing = find_row(ctx, id).await.ok_or_else(|| RpcError::invalid("That channel no longer exists."))?;
    let args = build_cfg(ctx, &json!({ "enabled": enabled }), Some(&existing)).await?;
    let (row, _) = persist(ctx, args).await?;
    let (base, _) = gateway_base(ctx).await;
    Ok(json!({ "channel": row_json(ctx, &row, base.as_deref()) }))
}

async fn delete(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    let _writing = WRITES.lock().await;
    if find_row(ctx, id).await.is_none() {
        return Err(RpcError::invalid("That channel no longer exists."));
    }
    if let Some(gw) = runtime(ctx) {
        gw.delete_channel(id).await.map_err(|e| RpcError::invalid(e.to_string()))?;
    } else {
        ctx.deps.store.kv_delete(&format!("{CH_PREFIX}{id}")).await.map_err(|e| RpcError::invalid(e.to_string()))?;
        ddel(id);
    }
    changed(ctx, id);
    Ok(json!({ "ok": true, "id": id }))
}

// ------------------------------------------------------------------ test

async fn test(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "id").ok_or_else(|| RpcError::invalid("id required"))?;
    let row = find_row(ctx, id).await.ok_or_else(|| RpcError::invalid("That channel no longer exists."))?;
    let t0 = std::time::Instant::now();
    if let Some(gw) = runtime(ctx) {
        let r = gw.test_channel(id).await.map_err(|e| RpcError::invalid(e.to_string()))?;
        return Ok(json!({ "ok": r.ok, "detail": r.detail, "identity": r.identity, "simulated": false, "ms": t0.elapsed().as_millis() as u64, "testedAt": now() }));
    }
    // No channel runtime: a simulation that never touches the network.
    let slack_app_missing = row.cfg.kind == ChannelKind::Slack && row.app_hint.is_none();
    let ok = (row.token_hint.is_some() && !slack_app_missing) || row.cfg.kind == ChannelKind::Webhook;
    let detail = if ok {
        "Simulated check (demo server): the token is stored, nothing was sent to the platform."
    } else if row.token_hint.is_some() {
        "Slack also needs the app-level token (xapp-...) before it can connect."
    } else {
        "No token is stored for this channel."
    };
    Ok(json!({ "ok": ok, "detail": detail, "identity": Value::Null, "simulated": true, "ms": 0, "testedAt": now() }))
}

// --------------------------------------------------------------- pairing

fn iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rem / 3600, rem % 3600 / 60, rem % 60, ms.rem_euclid(1000))
}

fn pairing_rows(rows: &[Row]) -> Vec<Value> {
    let mut v = vec![];
    for r in rows {
        for q in &r.pairings {
            v.push(json!({
                "channelId": r.cfg.id,
                "channelName": r.cfg.name,
                "kind": kind_id(r.cfg.kind),
                "kindLabel": kind_label(r.cfg.kind),
                "sender": q.sender,
                "code": q.code,
                "createdAt": q.created_at,
                "expiresAt": q.expires_at,
            }));
        }
    }
    v.sort_by_key(|x| std::cmp::Reverse(x["createdAt"].as_i64().unwrap_or(0)));
    v
}

async fn pairing_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let rows = rows(ctx).await;
    Ok(json!({
        "runtime": if runtime(ctx).is_some() { "attached" } else { "detached" },
        "requests": pairing_rows(&rows),
        "limits": { "pendingPerChannel": PAIRING_PER_CHANNEL, "ttlMs": PAIRING_TTL_MS },
    }))
}

async fn resolve_pairing(ctx: &Arc<UiCtx>, channel_id: &str, code: &str, approve: bool) -> Result<(), RpcError> {
    let gw = runtime(ctx).ok_or_else(|| RpcError::unavailable("The channel runtime is not attached to this server, so there are no pairing requests."))?;
    let r = if approve { gw.approve_pairing(channel_id, code).await } else { gw.reject_pairing(channel_id, code).await };
    r.map_err(|e| match e {
        PmError::NotFound(_) => RpcError::invalid("This pairing request expired or was already handled."),
        e => RpcError::invalid(e.to_string()),
    })?;
    changed(ctx, channel_id);
    Ok(())
}

async fn pairing_resolve(ctx: &Arc<UiCtx>, p: &Value, approve: bool) -> RpcResult {
    let channel = p_str(p, "channelId").ok_or_else(|| RpcError::invalid("channelId required"))?;
    let code = p_str(p, "code").ok_or_else(|| RpcError::invalid("code required"))?;
    let code = code.trim();
    let sender = find_row(ctx, channel).await.and_then(|r| r.pairings.iter().find(|q| q.code == code).map(|q| q.sender.clone()));
    resolve_pairing(ctx, channel, code, approve).await?;
    Ok(json!({ "ok": true, "sender": sender, "approved": approve }))
}

// ------------------------------------------------- upstream-shaped methods

async fn upstream_status(ctx: &Arc<UiCtx>) -> RpcResult {
    let rows = rows(ctx).await;
    let attached = runtime(ctx).is_some();
    let mut order: Vec<String> = vec![];
    let mut labels = Map::new();
    let mut channels = Map::new();
    let mut accounts = Map::new();
    let mut defaults = Map::new();
    for k in KINDS.iter().filter(|k| k.kind.is_some()) {
        let mine: Vec<&Row> = rows.iter().filter(|r| kind_id(r.cfg.kind) == k.id).collect();
        if mine.is_empty() {
            continue;
        }
        order.push(k.id.into());
        labels.insert(k.id.into(), json!(k.label));
        let running = attached && mine.iter().any(|r| r.cfg.enabled && r.connected);
        channels.insert(k.id.into(), json!({ "configured": true, "running": running, "connected": running }));
        defaults.insert(k.id.into(), json!(mine[0].cfg.id));
        let list: Vec<Value> = mine
            .iter()
            .map(|r| {
                json!({
                    "accountId": r.cfg.id,
                    "name": r.cfg.name,
                    "enabled": r.cfg.enabled,
                    "configured": true,
                    "running": attached && r.cfg.enabled && r.connected,
                    "connected": attached && r.cfg.enabled && r.connected,
                    "lastError": r.error,
                    "lastInboundAt": r.last_at,
                    "allowFrom": r.cfg.allow_from,
                })
            })
            .collect();
        accounts.insert(k.id.into(), Value::Array(list));
    }
    Ok(json!({
        "ts": now(),
        "channelOrder": order,
        "channelLabels": labels,
        "channels": channels,
        "channelAccounts": accounts,
        "channelDefaultAccountId": defaults,
    }))
}

async fn upstream_pairing_list(ctx: &Arc<UiCtx>) -> RpcResult {
    let rows = rows(ctx).await;
    let accounts: Vec<Value> = rows
        .iter()
        .map(|r| json!({ "channel": kind_id(r.cfg.kind), "channelLabel": kind_label(r.cfg.kind), "accountId": r.cfg.id, "accountLabel": r.cfg.name, "notifySupported": false }))
        .collect();
    let mut requests = vec![];
    for r in &rows {
        for q in &r.pairings {
            requests.push(json!({
                "requestId": q.code,
                "channel": kind_id(r.cfg.kind),
                "channelLabel": kind_label(r.cfg.kind),
                "accountId": r.cfg.id,
                "accountLabel": r.cfg.name,
                "senderId": q.sender,
                "senderLabel": q.sender,
                "createdAt": iso(q.created_at),
                "lastSeenAt": iso(q.created_at),
                "expiresAt": iso(q.expires_at),
                "notifySupported": false,
            }));
        }
    }
    Ok(json!({
        "accounts": accounts,
        "requests": requests,
        "commandOwnerConfigured": true,
        "limits": { "pendingPerAccount": PAIRING_PER_CHANNEL, "ttlMs": PAIRING_TTL_MS },
    }))
}

async fn upstream_pairing_resolve(ctx: &Arc<UiCtx>, p: &Value, approve: bool) -> RpcResult {
    let account = p_str(p, "accountId").ok_or_else(|| RpcError::invalid("accountId required"))?;
    let code = p_str(p, "requestId").ok_or_else(|| RpcError::invalid("requestId required"))?;
    let code = code.trim();
    let sender = find_row(ctx, account).await.and_then(|r| r.pairings.iter().find(|q| q.code == code).map(|q| q.sender.clone())).unwrap_or_default();
    resolve_pairing(ctx, account, code, approve).await?;
    if approve {
        Ok(json!({ "requestId": code, "senderId": sender, "notification": "not-requested", "commandOwnerBootstrap": "not-requested", "identityLink": "not-requested" }))
    } else {
        Ok(json!({ "requestId": code, "senderId": sender }))
    }
}

/// "Log out" of a channel = turn it off (its token stays in the secret store so it can be turned on again).
async fn upstream_logout(ctx: &Arc<UiCtx>, p: &Value) -> RpcResult {
    let id = p_str(p, "accountId").filter(|s| !s.is_empty()).ok_or_else(|| RpcError::invalid("accountId required"))?;
    let r = set_enabled(ctx, &json!({ "id": id, "enabled": false })).await?;
    Ok(json!({ "channel": p_str(p, "channel").unwrap_or(""), "accountId": id, "cleared": true, "loggedOut": true, "channelRow": r["channel"] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_is_utc_rfc3339() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_766_275_200_123), "2025-12-21T00:00:00.123Z");
    }

    #[test]
    fn unsupported_kinds_say_why() {
        assert!(parse_kind("telegram").is_ok());
        let e = parse_kind("whatsapp").unwrap_err();
        assert!(e.message.contains("not available"), "{}", e.message);
        assert!(parse_kind("nope").is_err());
    }

    #[test]
    fn token_hint_never_shows_more_than_four() {
        assert_eq!(last4("123456:ABCDEFGH"), "EFGH");
        assert_eq!(last4("ab"), "ab");
    }

    #[test]
    fn urls_must_be_http() {
        assert!(http_url("https://example.com/hook"));
        assert!(!http_url("file:///etc/passwd"));
        assert!(!http_url("javascript:alert(1)"));
        assert!(!http_url("https://"), "an address needs a host");
        assert!(!http_url("http:///path"));
        assert!(http_url("HTTP://example.com"));
        assert!(url_has_login("https://user:pw@example.com/") && url_has_login("https://user@example.com/"));
        assert!(!url_has_login("https://example.com/a@b"));
    }

    #[test]
    fn private_network_addresses_are_refused() {
        for bad in [
            "http://169.254.169.254/latest/meta-data",
            "http://2852039166/",
            "http://0xa9fea9fe/",
            "http://127.0.0.1:8080/hook",
            "http://localhost/hook",
            "http://api.localhost/",
            "http://10.0.0.5/",
            "http://192.168.1.10/",
            "http://172.16.0.1/",
            "http://100.64.0.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fe80::1]/",
            "http://[fd00::1]/",
            "http://[::ffff:169.254.169.254]/",
            "http://printer.local/",
            "http://metadata.google.internal/",
            "http://intranet/",
            "http://user@10.1.1.1/",
            // IPv4 addresses inside IPv6 ones, and the other private ranges
            "http://[::127.0.0.1]/",
            "http://[::a9fe:a9fe]/",
            "http://[::ffff:0:10.0.0.1]/",
            "http://[64:ff9b::a9fe:a9fe]/",
            "http://[64:ff9b::7f00:1]/",
            "http://[64:ff9b:1::1]/",
            "http://[2002:7f00:1::]/",
            "http://[2002:a9fe:a9fe::1]/",
            "http://[2001:0:4136:e378:8000:63bf:3fff:fdd2]/",
            "http://[2001:db8::1]/",
            "http://[fec0::1]/",
            "http://[ff02::1]/",
            "http://[::]/",
            "http://240.0.0.1/",
            "http://192.88.99.1/",
            "http://[5f00::1]/",
            "http://[3fff::1]/",
            "http://[2001:2::1]/",
            "http://[2001:20::1]/",
            "http://[100::1]/",
            "http://[4000::1]/",
            // names that only a local network or a test knows
            "http://foo.localdomain/",
            "http://x.home/",
            "http://router.corp/",
            "http://a.test/",
            "http://A.TEST./",
            "http://nas.home.arpa/",
            "http://wiki.intranet/",
            "http://fritz.box/",
            "http://FRITZ.BOX./hook",
            "http://nas.fritz.box/",
            "http://nas.localnet/",
            "http://pc.workgroup/",
            "http://api.default.svc/",
        ] {
            assert!(private_network_url(bad), "{bad}");
        }
        for ok in ["https://example.com/hook", "https://hooks.example.org:8443/in", "http://93.184.215.14/", "https://[2606:4700::1111]/", "https://[64:ff9b::5db8:d70e]/", "https://[2002:5db8:d70e::1]/", "https://[2001:4860:4860::8888]/", "https://192.88.98.1/", "https://test.example.com/", "https://home.example.org/", "https://hooks.box/", "https://notfritz.box/", "https://svc.example.com/", "https://example.invalid/hook", "https://hooks.example/"] {
            assert!(!private_network_url(ok), "{ok}");
        }
    }

    #[test]
    fn turkish_errors() {
        assert_eq!(tr_message("That channel no longer exists."), "Bu kanal artık yok.");
        assert_eq!(tr_message("At most 200 allowed senders."), "En fazla 200 izinli gönderen eklenebilir.");
        assert_eq!(tr_message("Unknown channel type: fax."), "Bilinmeyen kanal türü: fax.");
        assert_eq!(tr_message("That token is too long: at most 4096 characters."), "Bu anahtar çok uzun: en fazla 4096 karakter olabilir.");
        let e = parse_kind("whatsapp").unwrap_err();
        assert!(tr_message(&e.message).starts_with("WhatsApp kullanılamıyor"), "{}", tr_message(&e.message));
        assert_eq!(tr_message("gateway exploded"), "gateway exploded");
        assert!(tr_message("The outgoing address must be on the public internet, not this computer or a private network.").starts_with("Giden adres"));
        // fixed results of a real connection test
        assert_eq!(tr_message("Telegram accepted the bot token."), "Telegram bot anahtarını kabul etti.");
        assert_eq!(tr_message("no token is stored for this channel"), "Bu kanal için kayıtlı bir anahtar yok.");
        assert_eq!(tr_message("not found: channel 1234"), "Bu kanal artık yok.");
        assert!(tr_message("The bot token works, but the app-level token (xapp-...) for Socket Mode is missing.").starts_with("Bot anahtarı çalışıyor"));
    }

    #[test]
    fn a_name_of_marks_or_blanks_has_nothing_to_see() {
        for s in ["", "  ", "\u{301}\u{302}", "\u{200D}", "\u{2800}", "\u{3164}"] {
            assert!(nothing_to_see(s), "{s:?}");
        }
        for s in ["👩\u{200D}💻", "مرحبا", "שלום", "Çağrı İş", "e\u{301}"] {
            assert!(!nothing_to_see(s) && !pm_remote_proto::names::has_hidden(s), "{s} must be allowed");
        }
    }

    #[test]
    fn secrets_in_an_address_are_masked_and_come_back() {
        let url = "https://hooks.example.org/in?room=5&access_token=abc%20d&sig=9";
        let shown = mask_address(url);
        assert_eq!(shown, format!("https://hooks.example.org/in?room=5&access_token={ADDRESS_MASK}&sig={ADDRESS_MASK}"));
        assert_eq!(unmask_address(&shown, Some(url)), url);
        assert_eq!(unmask_address(&shown, None), shown);
        let edited = shown.replace("room=5", "room=6");
        assert_eq!(unmask_address(&edited, Some(url)), edited, "an edited address is not the stored one");
        assert_eq!(mask_address("https://me:p@ss@example.org/a@b"), format!("https://{ADDRESS_MASK}@example.org/a@b"));
        for plain in ["https://example.org/a@b?room=1", "https://example.org", "https://example.org/?token="] {
            assert_eq!(mask_address(plain), plain);
        }
    }

    #[test]
    fn a_secret_in_any_part_of_an_address_is_masked() {
        let m = ADDRESS_MASK;
        // built from pieces: nothing here may look like a real key
        let random = ["a1B2c3", "D4e5F6", "g7H8i9"].concat();
        for (url, shown) in [
            // the usual place of webhook services: the path
            (format!("https://hooks.example.com/services/T/B/{random}"), format!("https://hooks.example.com/services/{m}/{m}/{m}")),
            (format!("https://chat.example.com/api/webhooks/123/{random}"), format!("https://chat.example.com/api/webhooks/{m}/{m}")),
            ("https://flow.example.com/hooks/catch/55/abc/".into(), format!("https://flow.example.com/hooks/{m}/{m}/{m}/")),
            ("https://example.com/trigger/new-order/with/key/abc".into(), format!("https://example.com/trigger/{m}/{m}/{m}/{m}")),
            (format!("https://example.com/{random}"), format!("https://example.com/{m}")),
            (format!("https://example.com\\{random}"), format!("https://example.com\\{m}")),
            // other names, escaped names, other separators
            ("https://example.com/in?jwt=abc&bearer=def&access=ghi&room=5".into(), format!("https://example.com/in?jwt={m}&bearer={m}&access={m}&room=5")),
            ("https://example.com/in?%74oken=abc&%2574oken=abc".into(), format!("https://example.com/in?%74oken={m}&%2574oken={m}")),
            ("https://example.com/in;token=abc?a=1;token=abc".into(), format!("https://example.com/in;token={m}?a=1;token={m}")),
            ("https://example.com/in#token=abc".into(), format!("https://example.com/in#token={m}")),
            // a slash or a semicolon does not end the secret
            ("https://example.com/in?token=ab/cd;ef".into(), format!("https://example.com/in?token={m}")),
            // a key under a harmless name or none, and an address inside the address
            (format!("https://example.com/in?x={random}&{random}"), format!("https://example.com/in?x={m}&{m}")),
            ("https://example.com/in?next=https://u:pw@h.example/".into(), format!("https://example.com/in?next={m}")),
            ("https://example.com/in?next=https%3A%2F%2Fh.example%3Ftoken%3Dabc".into(), format!("https://example.com/in?next={m}")),
        ] {
            assert_eq!(mask_address(&url), shown, "{url}");
            assert_eq!(mask_address(&shown), shown, "masking twice changes nothing");
            assert_eq!(unmask_address(&shown, Some(&url)), url);
        }
        for plain in ["https://example.com/api/v1/prod-orders?room=5&lang=tr", "https://example.com/in?since=2026-01-02T03:04:05Z", "https://example.com/api/hook", "https://example.com/a//b/#top"] {
            assert_eq!(mask_address(plain), plain);
        }
    }

    /// QA13 B 3: names in Turkish capitals, JSON and colon forms, hidden characters.
    #[test]
    fn a_secret_is_masked_however_its_name_is_written() {
        let m = ADDRESS_MASK;
        for (tail, shown) in [
            // every way to type the Turkish letters, also escaped or as a letter and its accent
            ("?ŞİFRE=abc", format!("?ŞİFRE={m}")),
            ("?ŞIFRE=abc&şifre=abc&sifre=abc&SİFRE=abc", format!("?ŞIFRE={m}&şifre={m}&sifre={m}&SİFRE={m}")),
            ("?%C5%9E%C4%B0FRE=abc", format!("?%C5%9E%C4%B0FRE={m}")),
            ("?S\u{327}I\u{307}FRE=abc", format!("?S\u{327}I\u{307}FRE={m}")),
            ("?KİMLİK=abc&APİ_KEY=abc&PAROLA=abc", format!("?KİMLİK={m}&APİ_KEY={m}&PAROLA={m}")),
            ("/şifre/abc", format!("/şifre/{m}")),
            ("/token/x/abc", format!("/token/{m}/{m}")),
            // hidden, full-width and look-alike letters
            ("?to\u{200B}ken=abc", format!("?to\u{200B}ken={m}")),
            ("?to%E2%80%8Bken=abc", format!("?to%E2%80%8Bken={m}")),
            ("?ｔｏｋｅｎ=abc", format!("?ｔｏｋｅｎ={m}")),
            ("?apik\u{435}y=abc", format!("?apik\u{435}y={m}")),
            // JSON and colon forms
            (r#"?q={"token":"abc"}"#, format!("?q={m}")),
            (r#"?q={"a":"x;y","ŞİFRE" : "a?b;c"}"#, format!("?q={m}")),
            (r#"?q={"auth":{"v":"abc"}}"#, format!("?q={m}")),
            (r#"?q={\"token\":\"abc\"}"#, format!("?q={m}")),
            (r#"?q=["token","abc"]"#, format!("?q={m}")),
            ("?q=%7B%22token%22%3A%22abc%22%7D", format!("?q={m}")),
            ("?q=token:abc&room=5", format!("?q={m}&room=5")),
            ("?q=a:1,token:abc", format!("?q={m}")),
            ("?q=token%3Aabc", format!("?q={m}")),
            ("?q=token=abc", format!("?q={m}")),
            ("?h=Bearer%20abc", format!("?h={m}")),
            ("?token:abc", format!("?{m}")),
            ("?token:abc=1", format!("?{m}")),
            ("#token:abc", format!("#{m}")),
            ("/key:abc/in", format!("/{m}/in")),
            ("/in;token:abc", format!("/in;{m}")),
        ] {
            let url = format!("https://example.com{tail}");
            let want = format!("https://example.com{shown}");
            assert_eq!(mask_address(&url), want, "{url}");
            assert_eq!(mask_address(&want), want, "masking twice changes nothing");
            assert_eq!(unmask_address(&want, Some(&url)), url);
        }
        // a hidden character does not break a key into harmless pieces
        let split = ["https://example.com/in?x=a1B2c3", "\u{200B}", "D4e5F6", "\u{200B}", "g7H8i9"].concat();
        assert_eq!(mask_address(&split), format!("https://example.com/in?x={m}"));
        for plain in [
            "https://example.com/in?at=03:04:05&range=1:5",
            r#"https://example.com/in?q={"room":5,"lang":"tr"}"#,
            "https://example.com/in?ids=[1,2]&ŞEHİR=İzmir",
            "https://example.com/oda:5/liste?q=dil:tr",
            "https://example.com/in?город=5&q=forbearer",
        ] {
            assert_eq!(mask_address(plain), plain);
        }
    }

    /// S2-234: short names, more path words, Turkish names, page addresses after `#`, logins without a scheme, and secrets
    /// inside a value.
    #[test]
    fn a_short_secret_is_masked_wherever_it_stands() {
        let m = ADDRESS_MASK;
        // 11 characters: too short to be found by its look
        let s = ["abc", "defgh", "ijk"].concat();
        for (tail, shown) in [
            (format!("?t={s}&k={s}&w={s}&s={s}&room=5"), format!("?t={m}&k={m}&w={m}&s={m}&room=5")),
            (format!("/trigger/{s}"), format!("/trigger/{m}")),
            (format!("/api/triggers/{s}/run"), format!("/api/triggers/{m}/{m}")),
            (format!("/incoming/{s}"), format!("/incoming/{m}")),
            (format!("?gizli={s}&imza={s}&İMZA={s}&GİZLİ_KOD={s}"), format!("?gizli={m}&imza={m}&İMZA={m}&GİZLİ_KOD={m}")),
            (format!("/gizli/{s}"), format!("/gizli/{m}")),
            // after the `#`
            (format!("#/token/{s}"), format!("#/token/{m}")),
            (format!("#!/app/token/{s}?room=5&t={s}"), format!("#!/app/token/{m}?room=5&t={m}")),
            (format!("#/token/{s}=="), format!("#/token/{m}")),
            (format!("#/token/{s}&room=5"), format!("#/token/{m}")),
            (format!("?/token/{s}"), format!("?/token/{m}")),
            // a login without a scheme
            (format!("?cb=//u:{s}@h"), format!("?cb={m}")),
            (format!("?cb=//{s}@h"), format!("?cb={m}")),
            (format!("?cb=u:{s}@h"), format!("?cb={m}")),
            (format!("?cb=%2F%2Fu%3A{s}%40h"), format!("?cb={m}")),
            (format!("?//u:{s}@h"), format!("?//{m}")),
            (format!("?user=name:{s}&KULLANICI=ad:{s}"), format!("?user={m}&KULLANICI={m}")),
            (format!("?user=name%3A{s}"), format!("?user={m}")),
            (format!(r#"?q={{"user":"name:{s}"}}"#), format!("?q={m}")),
            // inside a value
            (format!("?q=<token>{s}</token>"), format!("?q={m}")),
            (format!("?q=%3Ca%3E%3Cimza%20v%3E{s}%3C/imza%3E%3C/a%3E"), format!("?q={m}")),
            (format!("?p=token,{s}"), format!("?p={m}")),
            (format!("?p=token|{s}"), format!("?p={m}")),
            (format!("?p=token;{s}"), format!("?p={m}")),
            (format!("?p=a%2Ctoken%2C{s}"), format!("?p={m}")),
            (format!("?p=/token/{s}"), format!("?p={m}")),
        ] {
            let url = format!("https://example.com{tail}");
            let want = format!("https://example.com{shown}");
            assert_eq!(mask_address(&url), want, "{url}");
            assert_eq!(mask_address(&want), want, "masking twice changes nothing");
            assert_eq!(unmask_address(&want, Some(&url)), url);
        }
        for plain in [
            "https://example.com/in?user=ali&size=s,m,l&day=2026/01/02",
            r#"https://example.com/in?q={"user":"ali","room":5}"#,
            "https://example.com/in?q=<b>5</b>&range=a|b",
            "https://example.com/in#/rooms/5?lang=tr",
            "https://example.com/in?to=ali@example.com",
            "https://example.com/api/trigger",
        ] {
            assert_eq!(mask_address(plain), plain);
        }
    }

    #[test]
    fn a_key_in_the_host_name_is_masked() {
        let m = ADDRESS_MASK;
        let key = ["eoa1b2", "c3d4e5"].concat();
        for (url, shown) in [
            (format!("https://{key}.m.pipedream.net/in?room=5"), format!("https://{m}.m.pipedream.net/in?room=5")),
            ("https://word.M.Pipedream.net.:8443".into(), format!("https://{m}.M.Pipedream.net.:8443")),
            (format!("https://{key}.example.com:8443/"), format!("https://{m}.example.com:8443/")),
            (format!("https://hooks.{key}.eu.example.com/"), format!("https://hooks.{m}.eu.example.com/")),
            (format!("https://u:p@{key}.example.com/"), format!("https://{m}@{m}.example.com/")),
        ] {
            assert_eq!(mask_address(&url), shown, "{url}");
            assert_eq!(mask_address(&shown), shown, "masking twice changes nothing");
            assert_eq!(unmask_address(&shown, Some(&url)), url);
        }
        // the domain itself is public and says who gets the results
        for plain in [
            format!("https://{key}.com/"),
            "https://production2024.example.com/".into(),
            "https://eu-west-1.hooks.example.com/".into(),
            "https://xn--80ak6aa92e.example.com/".into(),
            "http://93.184.215.14:8080/".into(),
            "https://[2606:4700::1111]:8443/".into(),
            "https://m.pipedream.net/".into(),
        ] {
            assert_eq!(mask_address(&plain), plain);
        }
    }

    #[test]
    fn an_over_long_token_says_it_is_too_long() {
        let long = "a".repeat(5000);
        let e = clean_secret(&json!({ "token": long }), "token").unwrap_err();
        assert!(e.message.contains("too long"), "{}", e.message);
        let e = clean_secret(&json!({ "appToken": "a b" }), "appToken").unwrap_err();
        assert!(e.message.contains("app token") && e.message.contains("spaces"), "{}", e.message);
        let e = clean_secret(&json!({ "token": "ab\u{202E}cd" }), "token").unwrap_err();
        assert!(e.message.contains("not valid"), "{}", e.message);
        assert_eq!(clean_secret(&json!({ "token": "a".repeat(4096) }), "token").unwrap().map(|s| s.len()), Some(4096));
        assert_eq!(clean_secret(&json!({ "token": "  " }), "token").unwrap(), None);
    }

    #[test]
    fn planned_webhook_address_brackets_ipv6() {
        assert_eq!(url_host("127.0.0.1"), "127.0.0.1");
        assert_eq!(url_host("::1"), "[::1]");
        assert_eq!(url_host("localhost"), "localhost");
    }
}
