//! [`FakeRemote`]: a scripted [`RemoteControl`] for tests and `ui_dev --demo`. No network, no keychain.
//! See docs/REMOTE_CONTRACTS.md section 3.6 for the script.

use std::sync::Mutex;

use pm_remote_proto::{DeviceGrant, Scope};
use serde_json::{json, Value};

use crate::remote::*;
use crate::wire::now;

struct State {
    signed_in: bool,
    enabled: bool,
    settings: RemoteSettings,
    devices: Vec<RemoteDevice>,
    audit: Vec<RemoteAuditEntry>,
    next_audit_id: i64,
    sign_in_polls: u32,
    sign_in_request: Option<String>,
    offer: Option<(PairingOffer, u32, PairingState)>,
    revoked: Vec<String>,
    events: Option<RemoteEvents>,
    notified: u32,
}

/// Scripted remote-access service.
pub struct FakeRemote {
    s: Mutex<State>,
}

fn device(id: &str, name: &str, scope: Scope, approve_dangerous: bool, online: bool) -> RemoteDevice {
    let t = now();
    RemoteDevice { id: id.into(), name: name.into(), scope, approve_dangerous, created_ms: t - 9 * 86_400_000, last_seen_ms: Some(if online { t - 5_000 } else { t - 3 * 3_600_000 }), online }
}

impl FakeRemote {
    /// Signed in, link connected, two phones, a few audit rows.
    pub fn new() -> Self {
        let t = now();
        let mut st = State {
            signed_in: true,
            enabled: true,
            settings: RemoteSettings { enabled: true, device_name: "Demo computer".into(), relay_url: "https://polymind-relay.agotasoft.com".into(), close_to_tray: true, keep_awake: false },
            devices: vec![
                device("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1", "Pixel 8", Scope::Chat, false, true),
                device("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2", "iPhone 15", Scope::Approve, false, false),
            ],
            audit: Vec::new(),
            next_audit_id: 1,
            sign_in_polls: 0,
            sign_in_request: None,
            offer: None,
            revoked: Vec::new(),
            events: None,
            notified: 0,
        };
        for (ago, dev, name, ev, method, approval) in [
            (9 * 86_400_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1"), Some("Pixel 8"), "paired", None, None),
            (3 * 86_400_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2"), Some("iPhone 15"), "paired", None, None),
            (7_200_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2"), Some("iPhone 15"), "connected", None, None),
            (7_100_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2"), Some("iPhone 15"), "approval_resolved_remote", None, Some("demo-approval-1")),
            (3_700_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2"), Some("iPhone 15"), "disconnected", None, None),
            (60_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1"), Some("Pixel 8"), "connected", None, None),
            (30_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1"), Some("Pixel 8"), "method_denied", Some("polymind.ide.file.write"), None),
        ] {
            let id = st.next_audit_id;
            st.next_audit_id += 1;
            st.audit.push(RemoteAuditEntry { id, ts_ms: t - ago, device_id: dev.map(String::from), device_name: name.map(String::from), event: ev.into(), method: method.map(String::from), approval_id: approval.map(String::from) });
        }
        Self { s: Mutex::new(st) }
    }

    /// Starts signed out (and switched off): the sign-in script runs first.
    pub fn signed_out() -> Self {
        let f = Self::new();
        {
            let mut s = f.st();
            s.signed_in = false;
            s.enabled = false;
            s.settings.enabled = false;
            s.devices.clear();
            s.audit.clear();
        }
        f
    }

    fn st(&self) -> std::sync::MutexGuard<'_, State> {
        self.s.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self, what: &str) {
        let ev = self.st().events.clone();
        if let Some(e) = ev {
            e.changed(what);
        }
    }

    /// Audit event names reported through `record_audit`, oldest first (for tests).
    pub fn audit_events(&self) -> Vec<String> {
        self.st().audit.iter().map(|a| a.event.clone()).collect()
    }

    /// Audit rows reported through `record_audit` or seeded (for tests).
    pub fn audit_rows(&self) -> Vec<RemoteAuditEntry> {
        self.st().audit.clone()
    }

    /// How many push hints the gateway asked for.
    pub fn notified(&self) -> u32 {
        self.st().notified
    }

    /// Ids of devices revoked through the trait.
    pub fn revoked_ids(&self) -> Vec<String> {
        self.st().revoked.clone()
    }
}

impl Default for FakeRemote {
    fn default() -> Self {
        Self::new()
    }
}

fn not_signed_in() -> RemoteError {
    RemoteError::new(codes::NOT_SIGNED_IN, "sign in first")
}

#[async_trait::async_trait]
impl RemoteControl for FakeRemote {
    fn bind(&self, events: RemoteEvents) {
        self.st().events = Some(events);
    }

    async fn status(&self) -> RemoteStatus {
        let s = self.st();
        RemoteStatus {
            available: true,
            signed_in: s.signed_in,
            account: s.signed_in.then(|| RemoteAccount { label: "demo@example.com".into(), provider: "github".into() }),
            enabled: s.enabled,
            link: if s.signed_in && s.enabled { LinkState::Connected } else { LinkState::Off },
            link_error: None,
            last_connected_ms: (s.signed_in && s.enabled).then(now),
            relay_url: s.settings.relay_url.clone(),
            device_name: s.settings.device_name.clone(),
            desktop_device_id: s.signed_in.then(|| "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string()),
            terms_required: false,
            terms_version: Some("2026-12".into()),
            phones_online: s.devices.iter().filter(|d| d.online).count() as u32,
            phones_total: s.devices.len() as u32,
        }
    }

    async fn sign_in_start(&self, req: SignInStart) -> RemoteResult<SignInPrompt> {
        {
            let mut s = self.st();
            s.sign_in_polls = 0;
            s.sign_in_request = Some("demo-signin-1".into());
        }
        Ok(match req.method {
            SignInMethod::Github => SignInPrompt {
                request_id: "demo-signin-1".into(),
                method: SignInMethod::Github,
                user_code: Some("WDJB-MJHT".into()),
                verification_uri: Some("https://github.com/login/device".into()),
                expires_in_secs: 900,
                interval_secs: 1,
                message: None,
            },
            SignInMethod::Email => {
                let email = req.email.filter(|e| e.contains('@')).ok_or_else(|| RemoteError::new(codes::BAD_REQUEST, "a valid email is required"))?;
                SignInPrompt { request_id: "demo-signin-1".into(), method: SignInMethod::Email, user_code: None, verification_uri: None, expires_in_secs: 600, interval_secs: 1, message: Some(format!("We sent a code to {email}")) }
            }
        })
    }

    async fn sign_in_verify(&self, request_id: &str, code: &str) -> RemoteResult<()> {
        if self.st().sign_in_request.as_deref() != Some(request_id) {
            return Err(RemoteError::new(codes::BAD_REQUEST, "unknown sign-in request"));
        }
        if code.chars().filter(char::is_ascii_digit).count() != 8 {
            return Err(RemoteError::new(codes::BAD_REQUEST, "the code has 8 digits"));
        }
        Ok(())
    }

    async fn sign_in_poll(&self, request_id: &str) -> RemoteResult<SignInPoll> {
        let done = {
            let mut s = self.st();
            if s.sign_in_request.as_deref() != Some(request_id) {
                return Err(RemoteError::new(codes::BAD_REQUEST, "unknown sign-in request"));
            }
            s.sign_in_polls += 1;
            if s.sign_in_polls > 2 {
                s.signed_in = true;
                s.enabled = true;
                s.settings.enabled = true;
                s.sign_in_request = None;
                true
            } else {
                false
            }
        };
        if done {
            self.changed("status");
            Ok(SignInPoll { status: SignInState::Approved, interval_secs: None, error: None })
        } else {
            Ok(SignInPoll { status: SignInState::Pending, interval_secs: Some(1), error: None })
        }
    }

    async fn sign_in_cancel(&self, _request_id: &str) -> RemoteResult<()> {
        self.st().sign_in_request = None;
        Ok(())
    }

    async fn sign_out(&self) -> RemoteResult<()> {
        {
            let mut s = self.st();
            s.signed_in = false;
            s.enabled = false;
            s.settings.enabled = false;
        }
        Ok(())
    }

    async fn accept_terms(&self) -> RemoteResult<()> {
        if !self.st().signed_in {
            return Err(not_signed_in());
        }
        Ok(())
    }

    async fn account_export(&self) -> RemoteResult<Value> {
        Ok(json!({ "format": "polymind-relay-export-v1", "account": { "email": "demo@example.com" }, "devices": [] }))
    }

    async fn account_delete(&self) -> RemoteResult<()> {
        self.sign_out().await?;
        self.st().devices.clear();
        Ok(())
    }

    async fn settings(&self) -> RemoteResult<RemoteSettings> {
        Ok(self.st().settings.clone())
    }

    async fn update_settings(&self, p: RemoteSettingsPatch) -> RemoteResult<RemoteSettings> {
        let mut s = self.st();
        if let Some(u) = &p.relay_url {
            let ok = u.starts_with("https://") || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost");
            if !ok {
                return Err(RemoteError::new(codes::BAD_REQUEST, "the relay address must use https"));
            }
        }
        if p.enabled == Some(true) && !s.signed_in {
            return Err(not_signed_in());
        }
        if let Some(v) = p.enabled {
            s.enabled = v;
            s.settings.enabled = v;
        }
        if let Some(v) = p.device_name {
            s.settings.device_name = v;
        }
        if let Some(v) = p.relay_url {
            s.settings.relay_url = v;
        }
        if let Some(v) = p.close_to_tray {
            s.settings.close_to_tray = v;
        }
        if let Some(v) = p.keep_awake {
            s.settings.keep_awake = v;
        }
        Ok(s.settings.clone())
    }

    async fn list_devices(&self) -> RemoteResult<Vec<RemoteDevice>> {
        Ok(self.st().devices.clone())
    }

    async fn revoke_device(&self, id: &str) -> RemoteResult<()> {
        let mut s = self.st();
        let before = s.devices.len();
        s.devices.retain(|d| d.id != id);
        if s.devices.len() == before {
            return Err(RemoteError::new(codes::DEVICE_NOT_FOUND, "no such device"));
        }
        s.revoked.push(id.to_string());
        Ok(())
    }

    async fn set_device_grant(&self, id: &str, grant: DeviceGrant) -> RemoteResult<RemoteDevice> {
        let mut s = self.st();
        let d = s.devices.iter_mut().find(|d| d.id == id).ok_or_else(|| RemoteError::new(codes::DEVICE_NOT_FOUND, "no such device"))?;
        d.scope = grant.scope;
        d.approve_dangerous = grant.approve_dangerous;
        Ok(d.clone())
    }

    async fn rename_device(&self, id: &str, name: &str) -> RemoteResult<RemoteDevice> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(RemoteError::new(codes::BAD_REQUEST, "the name has 1 to 64 characters"));
        }
        let mut s = self.st();
        let d = s.devices.iter_mut().find(|d| d.id == id).ok_or_else(|| RemoteError::new(codes::DEVICE_NOT_FOUND, "no such device"))?;
        d.name = name.to_string();
        Ok(d.clone())
    }

    async fn pairing_start(&self, mode: PairMode) -> RemoteResult<PairingOffer> {
        let mut s = self.st();
        if !s.signed_in {
            return Err(not_signed_in());
        }
        if s.devices.len() >= 3 {
            return Err(RemoteError::new(codes::LIMIT_REACHED, "3 phones per account"));
        }
        let t = now();
        let offer = PairingOffer {
            pair_id: "cccccccccccccccccccccccccccccccc".into(),
            url: "https://polymind-app.agotasoft.com/p#relay.example.cccccccccccccccccccccc.DEMODEMODEMODEMODEMODEMODEMODEMODEMODEMODEM0.DEMODEMODEMODEMODEMODEMODEMODEMODEMODEMODEM1".into(),
            short_code: (mode == PairMode::ShortCode).then(|| "ABCDE-FGHJK".to_string()),
            expires_at_ms: t + 300_000,
            ttl_secs: 300,
        };
        s.offer = Some((offer.clone(), 0, PairingState::Waiting));
        Ok(offer)
    }

    async fn pairing_status(&self, pair_id: &str) -> RemoteResult<PairingStatus> {
        let mut s = self.st();
        let (offer, polls, state) = s.offer.as_mut().filter(|(o, _, _)| o.pair_id == pair_id).ok_or_else(|| RemoteError::new(codes::PAIRING_NOT_FOUND, "no such pairing"))?;
        // the script: the first status is `waiting`, then `connecting`, then the phone waits for approval
        if *state == PairingState::Waiting || *state == PairingState::Connecting {
            *polls += 1;
            *state = match *polls {
                0 | 1 => PairingState::Waiting,
                2 => PairingState::Connecting,
                _ => PairingState::NeedsApproval,
            };
        }
        let candidate = (*state == PairingState::NeedsApproval).then(|| PairingCandidate { name: "New phone".into(), comparison_number: offer.short_code.as_ref().map(|_| "482915".to_string()) });
        let status = PairingStatus { pair_id: offer.pair_id.clone(), state: *state, expires_at_ms: offer.expires_at_ms, candidate, device: None };
        Ok(status)
    }

    async fn pairing_approve(&self, pair_id: &str, grant: DeviceGrant, name: Option<String>) -> RemoteResult<RemoteDevice> {
        let mut s = self.st();
        let known = s.offer.as_ref().is_some_and(|(o, _, st)| o.pair_id == pair_id && *st == PairingState::NeedsApproval);
        if !known {
            return Err(RemoteError::new(codes::PAIRING_NOT_FOUND, "no phone is waiting for approval"));
        }
        let n = s.devices.len() + 1;
        let d = device(&format!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa{}", n + 2), name.as_deref().unwrap_or("New phone"), grant.scope, grant.approve_dangerous, true);
        s.devices.push(d.clone());
        if let Some((_, _, st)) = s.offer.as_mut() {
            *st = PairingState::Approved;
        }
        let aid = s.next_audit_id;
        s.next_audit_id += 1;
        s.audit.push(RemoteAuditEntry { id: aid, ts_ms: now(), device_id: Some(d.id.clone()), device_name: Some(d.name.clone()), event: "paired".into(), method: None, approval_id: None });
        Ok(d)
    }

    async fn pairing_deny(&self, pair_id: &str) -> RemoteResult<()> {
        let mut s = self.st();
        match s.offer.as_mut() {
            Some((o, _, st)) if o.pair_id == pair_id => {
                *st = PairingState::Denied;
                Ok(())
            }
            _ => Err(RemoteError::new(codes::PAIRING_NOT_FOUND, "no such pairing")),
        }
    }

    async fn pairing_cancel(&self, pair_id: &str) -> RemoteResult<()> {
        let mut s = self.st();
        match s.offer.as_mut() {
            Some((o, _, st)) if o.pair_id == pair_id => {
                *st = PairingState::Cancelled;
                Ok(())
            }
            _ => Err(RemoteError::new(codes::PAIRING_NOT_FOUND, "no such pairing")),
        }
    }

    async fn audit_list(&self, limit: usize, before: Option<i64>) -> RemoteResult<Vec<RemoteAuditEntry>> {
        let s = self.st();
        let mut v: Vec<RemoteAuditEntry> = s.audit.iter().rev().filter(|a| before.is_none_or(|b| a.id < b)).take(limit).cloned().collect();
        v.shrink_to_fit();
        Ok(v)
    }

    fn record_audit(&self, rec: AuditRecord) {
        let mut s = self.st();
        let id = s.next_audit_id;
        s.next_audit_id += 1;
        s.audit.push(RemoteAuditEntry { id, ts_ms: now(), device_id: rec.device_id, device_name: rec.device_name, event: rec.event.to_string(), method: rec.method, approval_id: rec.approval_id });
    }

    fn notify(&self, _kind: &str) {
        self.st().notified += 1;
    }

    fn live_grant(&self, device_id: &str) -> Option<DeviceGrant> {
        self.st().devices.iter().find(|d| d.id == device_id).map(RemoteDevice::grant)
    }
}
