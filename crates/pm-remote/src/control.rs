//! `RemoteLink`: the product of this crate, an implementation of `pm_ui_server::RemoteControl`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use pm_remote_proto::{CloseReason, DeviceGrant, Frame, FrameType, Sid};
use pm_store::SqliteStore;
use pm_types::{now_ms, SecretStore};
use pm_ui_server::{
    codes, AuditRecord, PairMode, PairingOffer, PairingStatus, RemoteAuditEntry, RemoteControl, RemoteDevice, RemoteError, RemoteEvents, RemoteResult,
    RemoteSettings, RemoteSettingsPatch, RemoteStatus, SignInMethod, SignInPoll, SignInPrompt, SignInStart, SignInState, UiServer,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch};

use crate::api::{normalize_relay_url, ApiError};
use crate::core::*;
use crate::identity;

pub struct RemoteLink {
    inner: Arc<Inner>,
    bg: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl RemoteLink {
    /// Loads settings, phones and the sign-in state from the store and the keychain. No network, no socket: call
    /// [`RemoteLink::resume`] after the server is attached.
    pub async fn start(store: Arc<SqliteStore>, secrets: Arc<dyn SecretStore>) -> Arc<RemoteLink> {
        Self::start_with(store, secrets, LinkOptions::default()).await
    }

    pub async fn start_with(store: Arc<SqliteStore>, secrets: Arc<dyn SecretStore>, opts: LinkOptions) -> Arc<RemoteLink> {
        let (tx, mut rx) = mpsc::unbounded_channel::<AuditRecord>();
        let inner = Inner::load(store, secrets, opts, tx).await;
        inner.audit_prune().await;
        let mut bg = Vec::new();
        let weak = Arc::downgrade(&inner);
        bg.push(tokio::spawn(async move {
            while let Some(rec) = rx.recv().await {
                let Some(inner) = weak.upgrade() else { break };
                inner.audit_write(rec).await;
            }
        }));
        let weak = Arc::downgrade(&inner);
        bg.push(tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(3600));
            tick.tick().await;
            loop {
                tick.tick().await;
                let Some(inner) = weak.upgrade() else { break };
                inner.audit_prune().await;
            }
        }));
        Arc::new(RemoteLink { inner, bg: Mutex::new(bg) })
    }

    /// Lets the link serve phone sessions on `server` (kept weakly: the link never keeps the server alive).
    pub fn attach_server(&self, server: &Arc<UiServer>) {
        let weak = Arc::downgrade(server);
        let f: ServeFn = Arc::new(move |io, principal| match weak.upgrade() {
            Some(s) => Box::pin(s.serve_session(io, principal)),
            None => Box::pin(async {}),
        });
        *self.inner.serve.write().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    /// Starts the link if the user is signed in and switched remote access on. Does nothing (and opens no socket)
    /// otherwise.
    pub async fn resume(&self) {
        self.inner.reconcile().await;
    }

    /// Current settings (the shell reads close-to-tray and keep-awake from here).
    pub fn settings_snapshot(&self) -> RemoteSettings {
        self.inner.settings()
    }

    /// Fires whenever a setting changes.
    pub fn subscribe_settings(&self) -> watch::Receiver<RemoteSettings> {
        self.inner.settings_tx.subscribe()
    }

    /// Stops the link and every phone session.
    pub async fn shutdown(&self) {
        self.inner.stop_link().await;
        for h in self.bg.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            h.abort();
        }
    }
}

/// Marks a phone revoked on this computer, ends its sessions at once and logs it. Idempotent.
pub(crate) async fn revoke_local(inner: &Arc<Inner>, id: &str, _why: &str) {
    let now = now_ms();
    let Some(before) = inner.find_device(id) else { return };
    if before.revoked_ms.is_some() {
        return;
    }
    inner.update_device(id, |d| d.revoked_ms = Some(now)).await;
    inner.end_device_sessions(id, CloseReason::Revoked);
    inner.audit("revoked", Some((id, &before.name)));
    inner.emit("devices");
    inner.emit("status");
}

/// The activity rows for a grant change: the scope and the dangerous flag each get their own row.
pub(crate) fn grant_audit_events(scope_changed: bool, flag_changed: bool, dangerous_now: bool) -> Vec<&'static str> {
    let mut v = Vec::new();
    if scope_changed {
        v.push("scope_changed");
    }
    if flag_changed {
        v.push(if dangerous_now { "dangerous_allowed" } else { "dangerous_blocked" });
    }
    v
}

/// How often looking at the phone list may ask the relay for phones removed there.
const REVOKE_SYNC_EVERY: Duration = Duration::from_secs(60);

/// True (and the clock restarts) when the link is up and the last comparison with the relay is old enough.
fn should_sync_revocations(inner: &Inner) -> bool {
    if lk(&inner.link).state != pm_ui_server::LinkState::Connected || !lk(&inner.acct).signed_in {
        return false;
    }
    let mut at = lk(&inner.revoke_sync_at);
    if at.is_some_and(|t| t.elapsed() < REVOKE_SYNC_EVERY) {
        return false;
    }
    *at = Some(std::time::Instant::now());
    true
}

/// The sign-in request id from a relay answer; without one the dialog could never poll.
fn request_id_of(v: &Value) -> RemoteResult<String> {
    match v["request_id"].as_str().filter(|s| !s.is_empty()) {
        Some(id) => Ok(id.to_string()),
        None => Err(RemoteError::new(codes::RELAY_ERROR, "the relay answered without a sign-in request id")),
    }
}

fn email_ok(e: &str) -> bool {
    let e = e.trim();
    e.len() <= 254 && e.len() >= 3 && e.contains('@') && !e.contains(char::is_whitespace)
}

impl RemoteLink {
    async fn finish_sign_in(&self, session: &Value, kind: SignInKind) -> RemoteResult<()> {
        let inner = &self.inner;
        let account_id = session["account_id"].as_str().unwrap_or_default().to_string();
        if account_id.is_empty() {
            return Err(RemoteError::new(codes::RELAY_ERROR, "the relay answered without an account"));
        }
        // A different account cannot reach the phones paired to the old one: start clean (new keys, no phones).
        // `K_ACCOUNT_ID` is gone after a sign-out, so the owner of the local phones is remembered separately.
        let previous = inner.kv_get(K_LAST_ACCOUNT).or_else(|| inner.kv_get(K_ACCOUNT_ID));
        if previous.as_deref().is_some_and(|p| p != account_id) {
            inner.stop_link().await;
            *inner.devices.write().unwrap_or_else(|e| e.into_inner()) = Vec::new();
            let _ = inner.store.remote_devices_clear().await;
            identity::wipe(inner.secrets.as_ref()).await;
            *inner.identity.lock().await = None;
            inner.kv_del(K_DESKTOP_ID).await;
            // revocations still owed to the old account cannot be sent with the new one
            inner.kv_del(K_PENDING_REVOKES).await;
            lk(&inner.push_last).clear();
            inner.emit("devices");
        }
        inner.adopt_session(session).await?;
        let token = lk(&inner.acct).access.as_ref().map(|a| a.0.clone()).unwrap_or_default();
        let label = match inner.api().get("/v1/account", Some(&token)).await {
            Ok(v) => match v["email"].as_str().filter(|e| !e.is_empty()) {
                Some(e) => e.to_string(),
                None => "GitHub account".to_string(),
            },
            Err(_) => String::new(),
        };
        let provider = match kind {
            SignInKind::Github => "github",
            SignInKind::Email => "email",
        };
        {
            let mut a = lk(&inner.acct);
            a.signed_in = true;
            a.account_id = Some(account_id.clone());
            a.label = label.clone();
            a.provider = provider.to_string();
        }
        inner.kv_put(K_ACCOUNT_ID, &account_id).await;
        inner.kv_put(K_LAST_ACCOUNT, &account_id).await;
        inner.kv_put(K_ACCOUNT_LABEL, &label).await;
        inner.kv_put(K_ACCOUNT_PROVIDER, provider).await;
        inner.emit("status");
        inner.reconcile().await;
        Ok(())
    }

    fn poll_from_error(&self, request_id: &str, e: &ApiError) -> RemoteResult<SignInPoll> {
        let mk = |status, error: Option<&str>| Ok(SignInPoll { status, interval_secs: None, error: error.map(|s| s.to_string()) });
        match e {
            ApiError::Net(_) => Err(map_api_error(e)),
            ApiError::Relay { code, details, .. } => {
                let done = |s| {
                    lk(&self.inner.signins).remove(request_id);
                    s
                };
                match code.as_str() {
                    "AUTH_DENIED" => mk(done(SignInState::Denied), None),
                    "AUTH_EXPIRED" => mk(done(SignInState::Expired), None),
                    "TERMS_REQUIRED" => mk(done(SignInState::TermsRequired), None),
                    "RATE_LIMITED" => Ok(SignInPoll { status: SignInState::SlowDown, interval_secs: Some(details["retry_after"].as_u64().unwrap_or(5).clamp(1, 60)), error: None }),
                    other => mk(done(SignInState::Failed), Some(other)),
                }
            }
        }
    }
}

#[async_trait]
impl RemoteControl for RemoteLink {
    fn bind(&self, events: RemoteEvents) {
        *self.inner.events.write().unwrap_or_else(|e| e.into_inner()) = Some(events);
    }

    async fn status(&self) -> RemoteStatus {
        self.inner.status()
    }

    // ------------------------------------------------------------------ account

    async fn sign_in_start(&self, req: SignInStart) -> RemoteResult<SignInPrompt> {
        let inner = &self.inner;
        if lk(&inner.acct).signed_in {
            return Err(RemoteError::new(codes::BAD_REQUEST, "already signed in; sign out first"));
        }
        let api = inner.api();
        let mut body = json!({});
        if req.accept_terms {
            let v = api.get("/v1/auth/terms", None).await.map_err(|e| map_api_error(&e))?;
            body["terms_version"] = v["current_version"].clone();
        }
        match req.method {
            SignInMethod::Github => {
                let v = api.post("/v1/auth/github/start", None, &body).await.map_err(|e| map_api_error(&e))?;
                let request_id = request_id_of(&v)?;
                lk(&inner.signins).insert(request_id.clone(), SignInKind::Github);
                Ok(SignInPrompt {
                    request_id,
                    method: SignInMethod::Github,
                    user_code: v["user_code"].as_str().map(|s| s.to_string()),
                    verification_uri: v["verification_uri"].as_str().map(|s| s.to_string()),
                    expires_in_secs: v["expires_in"].as_u64().unwrap_or(900),
                    interval_secs: v["interval"].as_u64().unwrap_or(5),
                    message: None,
                })
            }
            SignInMethod::Email => {
                let email = req.email.unwrap_or_default();
                if !email_ok(&email) {
                    return Err(RemoteError::new(codes::BAD_REQUEST, "enter a valid e-mail address"));
                }
                body["email"] = json!(email.trim());
                let v = api.post("/v1/auth/email/start", None, &body).await.map_err(|e| map_api_error(&e))?;
                let request_id = request_id_of(&v)?;
                lk(&inner.signins).insert(request_id.clone(), SignInKind::Email);
                Ok(SignInPrompt {
                    request_id,
                    method: SignInMethod::Email,
                    user_code: None,
                    verification_uri: None,
                    expires_in_secs: v["expires_in"].as_u64().unwrap_or(600),
                    interval_secs: v["interval"].as_u64().unwrap_or(2),
                    message: v["message"].as_str().map(|s| s.to_string()),
                })
            }
        }
    }

    async fn sign_in_verify(&self, request_id: &str, code: &str) -> RemoteResult<()> {
        if !matches!(lk(&self.inner.signins).get(request_id), Some(SignInKind::Email)) {
            return Err(RemoteError::new(codes::BAD_REQUEST, "unknown sign-in request"));
        }
        // Codes are often pasted with a space or a line break around them.
        let code = code.trim();
        if code.is_empty() || code.len() > 64 {
            return Err(RemoteError::new(codes::BAD_REQUEST, "enter the code from the e-mail"));
        }
        match self.inner.api().post("/v1/auth/email/verify", None, &json!({ "request_id": request_id, "code": code })).await {
            Ok(_) => Ok(()),
            // A new account that did not accept the terms: the relay already failed the request, the next poll says
            // `terms_required` (the dialog then starts again with `acceptTerms`).
            Err(ApiError::Relay { code, .. }) if code == "TERMS_REQUIRED" => Ok(()),
            Err(e) => Err(map_api_error(&e)),
        }
    }

    async fn sign_in_poll(&self, request_id: &str) -> RemoteResult<SignInPoll> {
        let kind = match lk(&self.inner.signins).get(request_id) {
            Some(SignInKind::Github) => SignInKind::Github,
            Some(SignInKind::Email) => SignInKind::Email,
            None => return Err(RemoteError::new(codes::BAD_REQUEST, "unknown sign-in request")),
        };
        match self.inner.api().post("/v1/auth/poll", None, &json!({ "request_id": request_id })).await {
            Ok(v) => match v["status"].as_str().unwrap_or("") {
                "pending" => Ok(SignInPoll { status: SignInState::Pending, interval_secs: v["interval"].as_u64(), error: None }),
                "slow_down" => Ok(SignInPoll { status: SignInState::SlowDown, interval_secs: v["interval"].as_u64(), error: None }),
                "approved" => {
                    lk(&self.inner.signins).remove(request_id);
                    self.finish_sign_in(&v["session"], kind).await?;
                    Ok(SignInPoll { status: SignInState::Approved, interval_secs: None, error: None })
                }
                _ => Ok(SignInPoll { status: SignInState::Failed, interval_secs: None, error: Some("BAD_ANSWER".into()) }),
            },
            Err(e) => self.poll_from_error(request_id, &e),
        }
    }

    async fn sign_in_cancel(&self, request_id: &str) -> RemoteResult<()> {
        lk(&self.inner.signins).remove(request_id);
        Ok(())
    }

    async fn sign_out(&self) -> RemoteResult<()> {
        let inner = &self.inner;
        if lk(&inner.acct).signed_in {
            // Revoke the token family at the relay (best effort: a failure must not keep the user signed in).
            if let Ok(tok) = inner.access_token(false).await {
                let _ = tokio::time::timeout(Duration::from_secs(5), inner.api().post("/v1/auth/logout", Some(&tok), &json!({}))).await;
            }
        }
        inner.local_sign_out().await;
        inner.emit("status");
        Ok(())
    }

    async fn accept_terms(&self) -> RemoteResult<()> {
        let inner = &self.inner;
        let v = inner.authed(reqwest::Method::GET, "/v1/auth/terms", None).await?;
        let current = v["current_version"].as_str().unwrap_or_default().to_string();
        inner.authed(reqwest::Method::POST, "/v1/auth/terms", Some(json!({ "version": current }))).await?;
        {
            let mut a = lk(&inner.acct);
            a.terms_required = false;
            a.terms_version = Some(current.clone());
        }
        inner.kv_put(K_TERMS_VERSION, &current).await;
        inner.reconcile().await;
        inner.emit("status");
        Ok(())
    }

    async fn account_export(&self) -> RemoteResult<Value> {
        self.inner.authed(reqwest::Method::GET, "/v1/account/export", None).await
    }

    async fn account_delete(&self) -> RemoteResult<()> {
        self.inner.authed(reqwest::Method::DELETE, "/v1/account", None).await?;
        self.inner.wipe_all().await;
        self.inner.emit("status");
        Ok(())
    }

    // ------------------------------------------------------------------ settings

    async fn settings(&self) -> RemoteResult<RemoteSettings> {
        Ok(self.inner.settings())
    }

    async fn update_settings(&self, patch: RemoteSettingsPatch) -> RemoteResult<RemoteSettings> {
        let inner = &self.inner;
        // Read, change and save under one lock: two quick patches (two switches flipped in a row) must not undo each other.
        let settings_guard = inner.settings_lock.lock().await;
        let mut s = inner.settings();
        let (signed_in, terms_required) = {
            let a = lk(&inner.acct);
            (a.signed_in, a.terms_required)
        };
        let mut renamed = false;
        if let Some(n) = patch.device_name {
            s.device_name = crate::pairing::valid_name(&n).ok_or_else(|| RemoteError::new(codes::BAD_REQUEST, "the name must be 1 to 64 printable characters"))?;
            renamed = true;
        }
        if let Some(u) = patch.relay_url {
            let u = normalize_relay_url(&u).map_err(|m| RemoteError::new(codes::BAD_REQUEST, m))?;
            if u != s.relay_url && signed_in {
                return Err(RemoteError::new(codes::BAD_REQUEST, "sign out before changing the relay address"));
            }
            s.relay_url = u;
        }
        if let Some(b) = patch.close_to_tray {
            s.close_to_tray = b;
        }
        if let Some(b) = patch.keep_awake {
            s.keep_awake = b;
        }
        if let Some(e) = patch.enabled {
            if e && !signed_in {
                return Err(RemoteError::new(codes::NOT_SIGNED_IN, "sign in before turning remote access on"));
            }
            if e && terms_required {
                return Err(RemoteError::new(codes::TERMS_REQUIRED, "accept the terms first"));
            }
            s.enabled = e;
        }
        inner.save_settings(&s).await;
        drop(settings_guard);
        inner.reconcile().await;
        if renamed && signed_in && s.enabled {
            if let Some(id) = lk(&inner.acct).desktop_device_id.clone() {
                let inner = inner.clone();
                let name = s.device_name.clone();
                tokio::spawn(async move {
                    let _ = inner.authed(reqwest::Method::PATCH, &format!("/v1/devices/{id}"), Some(json!({ "name": name }))).await;
                });
            }
        }
        inner.emit("settings");
        inner.emit("status");
        Ok(s)
    }

    // ------------------------------------------------------------------ devices

    async fn list_devices(&self) -> RemoteResult<Vec<RemoteDevice>> {
        // A phone that removed itself on the relay (its own settings page) had no session to tell us: look at the relay's
        // list now and then while somebody is looking at ours. Runs in the background; the answer below is the local one.
        if should_sync_revocations(&self.inner) {
            let inner = self.inner.clone();
            tokio::spawn(async move { crate::link::sync_revoked_from_relay(&inner).await });
        }
        let g = self.inner.devices.read().unwrap_or_else(|e| e.into_inner());
        Ok(g.iter().filter(|d| d.revoked_ms.is_none()).map(|d| self.inner.dev_to_public(d)).collect())
    }

    async fn revoke_device(&self, id: &str) -> RemoteResult<()> {
        let inner = &self.inner;
        let Some(dev) = inner.find_device(id) else { return Err(RemoteError::new(codes::DEVICE_NOT_FOUND, "no such phone")) };
        // Local first: the live session closes at once and the key is refused from now on, relay or no relay.
        revoke_local(inner, id, "revoked").await;
        if lk(&inner.acct).signed_in {
            match tokio::time::timeout(Duration::from_secs(10), inner.authed(reqwest::Method::DELETE, &format!("/v1/devices/{}", dev.id), None)).await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) if e.code == codes::DEVICE_NOT_FOUND => {}
                _ => {
                    // Retried after the next connect.
                    let mut list: Vec<String> = inner.kv_get(K_PENDING_REVOKES).unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
                    if !list.contains(&dev.id) {
                        list.push(dev.id.clone());
                    }
                    inner.kv_put(K_PENDING_REVOKES, &list.join(",")).await;
                }
            }
        }
        Ok(())
    }

    async fn set_device_grant(&self, id: &str, grant: DeviceGrant) -> RemoteResult<RemoteDevice> {
        let inner = &self.inner;
        let Some(before) = inner.find_device(id).filter(|d| d.revoked_ms.is_none()) else {
            return Err(RemoteError::new(codes::DEVICE_NOT_FOUND, "no such phone"));
        };
        let scope_changed = before.scope != grant.scope;
        let flag_changed = before.approve_dangerous != grant.approve_dangerous;
        let Some(d) = inner.update_device(id, |d| {
            d.scope = grant.scope;
            d.approve_dangerous = grant.approve_dangerous;
        })
        .await
        else {
            return Err(RemoteError::new(codes::DEVICE_NOT_FOUND, "no such phone"));
        };
        // The dangerous flag is logged on its own: "access level changed" alone would hide that a phone may now approve
        // dangerous actions without the computer.
        for event in grant_audit_events(scope_changed, flag_changed, grant.approve_dangerous) {
            inner.audit(event, Some((&d.id, &d.name)));
        }
        inner.emit("devices");
        Ok(inner.dev_to_public(&d))
    }

    async fn rename_device(&self, id: &str, name: &str) -> RemoteResult<RemoteDevice> {
        let inner = &self.inner;
        let name = crate::pairing::valid_name(name).ok_or_else(|| RemoteError::new(codes::BAD_REQUEST, "the name must be 1 to 64 printable characters"))?;
        if inner.find_device(id).is_none_or(|d| d.revoked_ms.is_some()) {
            return Err(RemoteError::new(codes::DEVICE_NOT_FOUND, "no such phone"));
        }
        let n2 = name.clone();
        let Some(d) = inner.update_device(id, move |d| d.name = n2).await else { return Err(RemoteError::new(codes::DEVICE_NOT_FOUND, "no such phone")) };
        if lk(&inner.acct).signed_in && inner.settings().enabled {
            let inner2 = inner.clone();
            let (id, name) = (id.to_string(), name);
            tokio::spawn(async move {
                let _ = inner2.authed(reqwest::Method::PATCH, &format!("/v1/devices/{id}"), Some(json!({ "name": name }))).await;
            });
        }
        inner.emit("devices");
        Ok(inner.dev_to_public(&d))
    }

    // ------------------------------------------------------------------ pairing

    async fn pairing_start(&self, mode: PairMode) -> RemoteResult<PairingOffer> {
        crate::pairing::start(&self.inner, mode).await
    }

    async fn pairing_status(&self, pair_id: &str) -> RemoteResult<PairingStatus> {
        crate::pairing::status(&self.inner, pair_id)
    }

    async fn pairing_approve(&self, pair_id: &str, grant: DeviceGrant, name: Option<String>) -> RemoteResult<RemoteDevice> {
        crate::pairing::approve(&self.inner, pair_id, grant, name).await
    }

    async fn pairing_deny(&self, pair_id: &str) -> RemoteResult<()> {
        crate::pairing::deny(&self.inner, pair_id).await
    }

    async fn pairing_cancel(&self, pair_id: &str) -> RemoteResult<()> {
        crate::pairing::cancel(&self.inner, Some(pair_id)).await
    }

    // ------------------------------------------------------------------ audit

    async fn audit_list(&self, limit: usize, before: Option<i64>) -> RemoteResult<Vec<RemoteAuditEntry>> {
        let rows = self.inner.store.remote_audit_list(limit.clamp(1, 200), before).await.map_err(|e| RemoteError::new(codes::UNAVAILABLE, e.to_string()))?;
        Ok(rows
            .into_iter()
            .map(|r| RemoteAuditEntry { id: r.id, ts_ms: r.ts_ms, device_id: r.device_id, device_name: r.device_name, event: r.event, method: r.method, approval_id: r.approval_id })
            .collect())
    }

    // ------------------------------------------------------------------ hooks

    fn record_audit(&self, rec: AuditRecord) {
        let _ = self.inner.audit_tx.send(rec);
    }

    fn notify(&self, kind: &str) {
        if kind != "approval" {
            return;
        }
        let inner = &self.inner;
        let Some(out) = lk(&inner.conn_out).clone() else { return };
        let targets: Vec<String> = inner
            .devices
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|d| d.revoked_ms.is_none() && d.scope >= pm_remote_proto::Scope::Approve)
            .map(|d| d.id.clone())
            .collect();
        for id in targets {
            {
                let mut last = lk(&inner.push_last);
                if last.get(&id).is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
                    continue;
                }
                last.insert(id.clone(), std::time::Instant::now());
            }
            // Content free: the relay turns it into a fixed-text push when the phone has no live session.
            let payload = json!({ "phone_device_id": id, "kind": kind }).to_string().into_bytes();
            out.try_send(&Frame::new(FrameType::PushHint, Sid::ZERO, payload));
        }
    }

    fn device_revoked(&self, device_id: &str) -> bool {
        // Revoked here, or no longer known at all (account switched or deleted): never serve another request.
        let g = self.inner.devices.read().unwrap_or_else(|e| e.into_inner());
        !g.iter().any(|d| d.id == device_id && d.revoked_ms.is_none())
    }

    fn live_grant(&self, device_id: &str) -> Option<DeviceGrant> {
        // A phone that is revoked or no longer known (account switched, account deleted) gets the lowest grant, never the
        // one its session started with: its session is being closed, and a request that slips in before the close must not
        // run with the old rights.
        let g = self.inner.devices.read().unwrap_or_else(|e| e.into_inner());
        Some(match g.iter().find(|d| d.id == device_id && d.revoked_ms.is_none()) {
            Some(d) => d.grant(),
            None => DeviceGrant::new(pm_remote_proto::Scope::Read, false),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dangerous_flag_is_logged_on_its_own() {
        assert!(grant_audit_events(false, false, false).is_empty());
        assert_eq!(grant_audit_events(true, false, false), vec!["scope_changed"]);
        assert_eq!(grant_audit_events(false, true, true), vec!["dangerous_allowed"]);
        assert_eq!(grant_audit_events(true, true, false), vec!["scope_changed", "dangerous_blocked"]);
    }
}
