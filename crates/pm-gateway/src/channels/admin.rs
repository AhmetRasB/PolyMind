//! Admin helpers for the channels screen: pairing details, rejecting a pairing, masked secret hints and
//! a connection test that talks to the platform API (only ever called when the user presses Test).

use std::sync::Arc;
use std::time::Instant;

use pm_types::*;
use serde_json::json;

use super::{chrono_now_ms, ChanCtx, PAIRING_TTL};
use crate::Gateway;

/// One pending pairing request.
#[derive(Debug, Clone, PartialEq)]
pub struct PairingInfo {
    pub sender: String,
    pub code: String,
    /// Unix ms the request was created.
    pub created_at: i64,
    /// Unix ms the request stops being valid.
    pub expires_at: i64,
}

/// Result of a connection test.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelTest {
    pub ok: bool,
    /// Human readable result (never contains a token).
    pub detail: String,
    /// Bot / workspace name the platform reported.
    pub identity: Option<String>,
}

fn last4(s: &str) -> String {
    let t = s.trim();
    let n = t.chars().count();
    t.chars().skip(n.saturating_sub(4)).collect()
}

impl ChanCtx {
    fn pairing_details(&self) -> Vec<PairingInfo> {
        self.prune_pending();
        let now = Instant::now();
        let now_ms = chrono_now_ms();
        let since = self.pending_since.lock().unwrap();
        let pending = self.pending.lock().unwrap();
        pending
            .iter()
            .map(|(sender, code)| {
                let age = since.get(sender).map(|t| now.duration_since(*t)).unwrap_or_default();
                let left = PAIRING_TTL.saturating_sub(age);
                PairingInfo {
                    sender: sender.clone(),
                    code: code.clone(),
                    created_at: now_ms - age.as_millis() as i64,
                    expires_at: now_ms + left.as_millis() as i64,
                }
            })
            .collect()
    }

    async fn run_test(&self) -> ChannelTest {
        let kind = self.kind();
        let Some(token) = self.secret("token").await else {
            return ChannelTest {
                ok: false,
                detail: if kind == ChannelKind::Webhook { "no webhook secret is stored yet; save the channel to generate one".into() } else { "no token is stored for this channel".into() },
                identity: None,
            };
        };
        match kind {
            ChannelKind::Telegram => match self.tg_call(&token, "getMe", &json!({}), std::time::Duration::from_secs(15)).await {
                Ok(v) => {
                    let name = v.get("username").and_then(|u| u.as_str()).map(|u| format!("@{u}"));
                    ChannelTest { ok: true, detail: "Telegram accepted the bot token.".into(), identity: name }
                }
                Err(e) => ChannelTest { ok: false, detail: e, identity: None },
            },
            ChannelKind::Discord => match self.dc_request(&token, "/users/@me", None).await {
                Ok(v) => {
                    let name = v.get("username").and_then(|u| u.as_str()).map(String::from);
                    ChannelTest { ok: true, detail: "Discord accepted the bot token.".into(), identity: name }
                }
                Err(e) => ChannelTest { ok: false, detail: e, identity: None },
            },
            ChannelKind::Slack => {
                let app = self.secret("app_token").await;
                match self.slack_api(&token, "auth.test", &json!({})).await {
                    Ok(v) => {
                        let who = v.get("team").and_then(|u| u.as_str()).map(String::from);
                        if app.is_none() {
                            ChannelTest { ok: false, detail: "The bot token works, but the app-level token (xapp-...) for Socket Mode is missing.".into(), identity: who }
                        } else {
                            ChannelTest { ok: true, detail: "Slack accepted the bot token.".into(), identity: who }
                        }
                    }
                    Err(e) => ChannelTest { ok: false, detail: e, identity: None },
                }
            }
            // A webhook has nothing to call out to: callers reach us. Nothing is sent.
            ChannelKind::Webhook => ChannelTest { ok: true, detail: "The webhook secret is stored. Nothing was sent.".into(), identity: None },
        }
    }
}

impl Gateway {
    fn channel_ctx(&self, id: &str) -> PmResult<Arc<ChanCtx>> {
        self.channels.lock().unwrap().get(id).cloned().ok_or_else(|| PmError::NotFound(format!("channel {id}")))
    }

    /// Pending pairing requests of a channel, with creation and expiry times.
    pub fn pairing_details(&self, channel_id: &str) -> Vec<PairingInfo> {
        self.channel_ctx(channel_id).map(|c| c.pairing_details()).unwrap_or_default()
    }

    /// Drop a pending pairing request without allowing the sender.
    pub async fn reject_pairing(&self, channel_id: &str, code: &str) -> PmResult<()> {
        let ctx = self.channel_ctx(channel_id)?;
        ctx.prune_pending();
        {
            let mut p = ctx.pending.lock().unwrap();
            let idx = p.iter().position(|(_, c)| c == code.trim()).ok_or_else(|| PmError::NotFound("pairing code".into()))?;
            p.remove(idx);
        }
        self.events.emit(AgentEvent::Status { topic: "channel".into(), payload: json!({"id": channel_id, "paired": false}) });
        Ok(())
    }

    /// Last four characters of the stored secrets (`token`, `app_token`); `None` = not set. Never the secret itself.
    pub async fn channel_secret_hints(&self, channel_id: &str) -> (Option<String>, Option<String>) {
        let scope = format!("channel:{channel_id}");
        let t = self.secrets.get(&scope, "token").await.filter(|s| !s.trim().is_empty()).map(|s| last4(&s));
        let a = self.secrets.get(&scope, "app_token").await.filter(|s| !s.trim().is_empty()).map(|s| last4(&s));
        (t, a)
    }

    /// Check the stored credentials against the platform (one real API call; nothing is posted to any chat).
    pub async fn test_channel(&self, channel_id: &str) -> PmResult<ChannelTest> {
        let ctx = self.channel_ctx(channel_id)?;
        Ok(ctx.run_test().await)
    }
}
