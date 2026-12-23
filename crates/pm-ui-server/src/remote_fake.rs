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
    /// Gateway sessions open right now, by device id: what makes a phone "online" once it has connected here.
    sessions: std::collections::HashMap<String, u32>,
    /// Ids handed to paired phones so far: never reused, not even after a revoke.
    next_device: u32,
    next_offer: u32,
    /// Like the real service: a device id this service never handed out is treated as removed (every call refused).
    /// Off in [`FakeRemote::new`], where tests drive sessions with ids of their own; on in [`FakeRemote::demo`].
    known_devices_only: bool,
}

/// Scripted remote-access service.
pub struct FakeRemote {
    s: Mutex<State>,
}

/// Activity rows kept; older ones are dropped (a long demo session with a busy phone must not grow without end).
const MAX_AUDIT: usize = 2000;

impl State {
    fn push_audit(&mut self, device_id: Option<String>, device_name: Option<String>, event: &str, method: Option<String>, approval_id: Option<String>) {
        let id = self.next_audit_id;
        self.next_audit_id += 1;
        self.audit.push(RemoteAuditEntry { id, ts_ms: now(), device_id, device_name, event: event.to_string(), method, approval_id });
        if self.audit.len() > MAX_AUDIT {
            let extra = self.audit.len() - MAX_AUDIT;
            self.audit.drain(..extra);
        }
    }
}

/// Remote access went off (switched off or signed out). As with the real service, no phone stays connected and a phone
/// that waits for approval is gone.
fn link_down(s: &mut State) {
    let t = now();
    for d in s.devices.iter_mut().filter(|d| d.online) {
        d.online = false;
        d.last_seen_ms = Some(t);
    }
    if let Some((_, _, st)) = s.offer.as_mut().filter(|(_, _, st)| !is_final(*st)) {
        *st = PairingState::Failed;
    }
}

fn device(id: &str, name: &str, scope: Scope, approve_dangerous: bool, online: bool, paired_days_ago: i64) -> RemoteDevice {
    let t = now();
    RemoteDevice {
        id: id.into(),
        name: name.into(),
        scope,
        approve_dangerous,
        created_ms: t - paired_days_ago * 86_400_000,
        last_seen_ms: Some(if online { t - 5_000 } else { t - 3 * 3_600_000 }),
        online,
    }
}

/// What the Access page sees: no phone is online while the link is off (or nobody is signed in).
fn shown(d: &RemoteDevice, link_up: bool) -> RemoteDevice {
    RemoteDevice { online: d.online && link_up, ..d.clone() }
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
                // The live one is iPhone 15: `ui_dev --demo` runs it as a connected phone session.
                device("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1", "Pixel 8", Scope::Chat, false, false, 9),
                device("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2", "iPhone 15", Scope::Approve, false, true, 3),
            ],
            audit: Vec::new(),
            next_audit_id: 1,
            sign_in_polls: 0,
            sign_in_request: None,
            offer: None,
            revoked: Vec::new(),
            events: None,
            notified: 0,
            sessions: Default::default(),
            next_device: 3,
            next_offer: 0,
            known_devices_only: false,
        };
        for (ago, dev, name, ev, method, approval) in [
            (9 * 86_400_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1"), Some("Pixel 8"), "paired", None, None),
            (3 * 86_400_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2"), Some("iPhone 15"), "paired", None, None),
            (4 * 3_600_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1"), Some("Pixel 8"), "connected", None, None),
            (3 * 3_600_000 + 60_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1"), Some("Pixel 8"), "method_denied", Some("polymind.ide.file.write"), None),
            (3 * 3_600_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1"), Some("Pixel 8"), "disconnected", None, None),
            (7_200_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2"), Some("iPhone 15"), "connected", None, None),
            (7_100_000, Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2"), Some("iPhone 15"), "approval_resolved_remote", None, Some("demo-approval-1")),
        ] {
            let id = st.next_audit_id;
            st.next_audit_id += 1;
            st.audit.push(RemoteAuditEntry { id, ts_ms: t - ago, device_id: dev.map(String::from), device_name: name.map(String::from), event: ev.into(), method: method.map(String::from), approval_id: approval.map(String::from) });
        }
        Self { s: Mutex::new(st) }
    }

    /// The service `ui_dev --demo` runs: [`FakeRemote::new`], but a call from a device id it never handed out (or one
    /// it revoked) is refused, the way the real service refuses a phone it does not know.
    pub fn demo() -> Self {
        let f = Self::new();
        f.st().known_devices_only = true;
        f
    }

    /// Whether this id is a device the service handed out and has not revoked.
    fn known_live(s: &State, device_id: &str) -> bool {
        !s.revoked.iter().any(|r| r == device_id) && s.devices.iter().any(|d| d.id == device_id)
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

/// 1 to 64 characters after trimming, nothing invisible: the shared rule, as in the real service.
fn valid_name(name: &str) -> RemoteResult<String> {
    use pm_remote_proto::names;
    names::valid_name(name, names::DEVICE_NAME_MAX).ok_or_else(|| RemoteError::new(codes::BAD_REQUEST, "the name must be 1 to 64 printable characters"))
}

fn is_final(st: PairingState) -> bool {
    matches!(st, PairingState::Approved | PairingState::Denied | PairingState::Expired | PairingState::Cancelled | PairingState::Failed)
}

/// The real service's relay address rule: `https://host[:port]` with no user, path, query or fragment, or `http://` to a
/// loopback address. Returns the address without a trailing slash.
fn relay_url_ok(raw: &str) -> Option<String> {
    let u = raw.trim().trim_end_matches('/');
    let (scheme, rest) = u.split_once("://")?;
    if rest.is_empty() || rest.contains(['/', '?', '#', '@', ' ', '\\']) {
        return None;
    }
    let host = match rest.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map(|(h, _)| h)?,
        None => rest.rsplit_once(':').map_or(rest, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty() { h } else { "" }),
    };
    if host.is_empty() {
        return None;
    }
    let loopback = host == "localhost" || host == "127.0.0.1" || host == "::1";
    match scheme {
        "https" => Some(u.to_string()),
        "http" if loopback => Some(u.to_string()),
        _ => None,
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
        let link_up = s.signed_in && s.enabled;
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
            phones_online: if link_up { s.devices.iter().filter(|d| d.online).count() as u32 } else { 0 },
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
                // the real service's check: 3 to 254 bytes, an @, no spaces
                let ok = req.email.as_deref().map(str::trim).is_some_and(|e| (3..=254).contains(&e.len()) && e.contains('@') && !e.starts_with('@') && !e.ends_with('@') && !e.contains(char::is_whitespace));
                if !ok {
                    return Err(RemoteError::new(codes::BAD_REQUEST, "enter a valid e-mail address"));
                }
                SignInPrompt { request_id: "demo-signin-1".into(), method: SignInMethod::Email, user_code: None, verification_uri: None, expires_in_secs: 600, interval_secs: 1, message: Some("We sent a code".into()) }
            }
        })
    }

    async fn sign_in_verify(&self, request_id: &str, code: &str) -> RemoteResult<()> {
        if self.st().sign_in_request.as_deref() != Some(request_id) {
            return Err(RemoteError::new(codes::BAD_REQUEST, "unknown sign-in request"));
        }
        // 8 digits; spaces and dashes between groups are fine, letters are not
        let code = code.trim();
        if code.chars().filter(char::is_ascii_digit).count() != 8 || code.chars().any(|c| !(c.is_ascii_digit() || c == ' ' || c == '-')) {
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

    async fn sign_in_cancel(&self, request_id: &str) -> RemoteResult<()> {
        // only the sign-in that was asked about (an old dialog must not cancel the one running now)
        let mut s = self.st();
        if s.sign_in_request.as_deref() == Some(request_id) {
            s.sign_in_request = None;
        }
        Ok(())
    }

    async fn sign_out(&self) -> RemoteResult<()> {
        {
            let mut s = self.st();
            s.signed_in = false;
            s.enabled = false;
            s.settings.enabled = false;
            link_down(&mut s);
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
        let mut s = self.st();
        // the phones are gone with the account: their sessions must not run another request
        let ids: Vec<String> = s.devices.drain(..).map(|d| d.id).collect();
        s.revoked.extend(ids);
        s.audit.clear();
        s.offer = None;
        Ok(())
    }

    async fn settings(&self) -> RemoteResult<RemoteSettings> {
        Ok(self.st().settings.clone())
    }

    async fn update_settings(&self, p: RemoteSettingsPatch) -> RemoteResult<RemoteSettings> {
        let mut s = self.st();
        let relay_url = match &p.relay_url {
            Some(u) => {
                let u = relay_url_ok(u).ok_or_else(|| RemoteError::new(codes::BAD_REQUEST, "the relay address must use https"))?;
                if u != s.settings.relay_url && s.signed_in {
                    return Err(RemoteError::new(codes::BAD_REQUEST, "sign out before changing the relay address"));
                }
                Some(u)
            }
            None => None,
        };
        if p.enabled == Some(true) && !s.signed_in {
            return Err(not_signed_in());
        }
        let device_name = match &p.device_name {
            Some(n) => Some(valid_name(n)?),
            None => None,
        };
        if let Some(v) = p.enabled {
            s.enabled = v;
            s.settings.enabled = v;
            if !v {
                link_down(&mut s);
            }
        }
        if let Some(v) = device_name {
            s.settings.device_name = v;
        }
        if let Some(v) = relay_url {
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
        let s = self.st();
        let link_up = s.signed_in && s.enabled;
        Ok(s.devices.iter().map(|d| shown(d, link_up)).collect())
    }

    async fn revoke_device(&self, id: &str) -> RemoteResult<()> {
        let mut s = self.st();
        let pos = s.devices.iter().position(|d| d.id == id).ok_or_else(|| RemoteError::new(codes::DEVICE_NOT_FOUND, "no such device"))?;
        let gone = s.devices.remove(pos);
        s.revoked.push(id.to_string());
        s.push_audit(Some(gone.id), Some(gone.name), "revoked", None, None);
        Ok(())
    }

    async fn set_device_grant(&self, id: &str, grant: DeviceGrant) -> RemoteResult<RemoteDevice> {
        let mut s = self.st();
        let d = s.devices.iter_mut().find(|d| d.id == id).ok_or_else(|| RemoteError::new(codes::DEVICE_NOT_FOUND, "no such device"))?;
        let scope_changed = d.scope != grant.scope;
        let flag_changed = d.approve_dangerous != grant.approve_dangerous;
        d.scope = grant.scope;
        d.approve_dangerous = grant.approve_dangerous;
        let d = d.clone();
        if scope_changed {
            s.push_audit(Some(d.id.clone()), Some(d.name.clone()), "scope_changed", None, None);
        }
        if flag_changed {
            let event = if grant.approve_dangerous { "dangerous_allowed" } else { "dangerous_blocked" };
            s.push_audit(Some(d.id.clone()), Some(d.name.clone()), event, None, None);
        }
        let link_up = s.signed_in && s.enabled;
        Ok(shown(&d, link_up))
    }

    async fn rename_device(&self, id: &str, name: &str) -> RemoteResult<RemoteDevice> {
        let name = valid_name(name)?;
        let mut s = self.st();
        let d = s.devices.iter_mut().find(|d| d.id == id).ok_or_else(|| RemoteError::new(codes::DEVICE_NOT_FOUND, "no such device"))?;
        d.name = name;
        let d = d.clone();
        let link_up = s.signed_in && s.enabled;
        Ok(shown(&d, link_up))
    }

    async fn pairing_start(&self, mode: PairMode) -> RemoteResult<PairingOffer> {
        let mut s = self.st();
        if !s.signed_in {
            return Err(not_signed_in());
        }
        if !s.enabled {
            return Err(RemoteError::new(codes::UNAVAILABLE, "this computer is not connected to the relay"));
        }
        if s.devices.len() >= 3 {
            return Err(RemoteError::new(codes::LIMIT_REACHED, "3 phones per account"));
        }
        let t = now();
        s.next_offer += 1;
        let pair_id = format!("{:c>32}", s.next_offer);
        // a new offer replaces the old one, like the real service
        let offer = PairingOffer {
            pair_id,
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
        // an offer nobody finished in time ends like the real one
        if offer.expires_at_ms <= now() && matches!(*state, PairingState::Waiting | PairingState::Connecting | PairingState::NeedsApproval) {
            *state = PairingState::Expired;
        }
        // the script: the first status is `waiting`, then `connecting`, then the phone waits for approval
        if *state == PairingState::Waiting || *state == PairingState::Connecting {
            *polls += 1;
            *state = match *polls {
                0 | 1 => PairingState::Waiting,
                2 => PairingState::Connecting,
                _ => PairingState::NeedsApproval,
            };
        }
        let candidate = (*state == PairingState::NeedsApproval).then(|| PairingCandidate { name: "New phone".into(), comparison_number: Some("482915".to_string()) });
        let status = PairingStatus { pair_id: offer.pair_id.clone(), state: *state, expires_at_ms: offer.expires_at_ms, candidate, device: None };
        Ok(status)
    }

    async fn pairing_approve(&self, pair_id: &str, grant: DeviceGrant, name: Option<String>) -> RemoteResult<RemoteDevice> {
        let mut s = self.st();
        let known = s.offer.as_ref().is_some_and(|(o, _, st)| o.pair_id == pair_id && *st == PairingState::NeedsApproval && o.expires_at_ms > now());
        if !known {
            return Err(RemoteError::new(codes::PAIRING_NOT_FOUND, "no phone is waiting for approval"));
        }
        let name = match name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => valid_name(n)?,
            None => "New phone".to_string(),
        };
        if s.devices.len() >= 3 {
            return Err(RemoteError::new(codes::LIMIT_REACHED, "3 phones per account"));
        }
        let n = s.next_device;
        s.next_device += 1;
        // paired, but it has not connected yet
        let d = RemoteDevice { last_seen_ms: None, ..device(&format!("{n:a>32}"), &name, grant.scope, grant.approve_dangerous, false, 0) };
        s.devices.push(d.clone());
        if let Some((_, _, st)) = s.offer.as_mut() {
            *st = PairingState::Approved;
        }
        s.push_audit(Some(d.id.clone()), Some(d.name.clone()), "paired", None, None);
        Ok(d)
    }

    async fn pairing_deny(&self, pair_id: &str) -> RemoteResult<()> {
        let mut s = self.st();
        match s.offer.as_mut() {
            Some((o, _, st)) if o.pair_id == pair_id && !is_final(*st) => {
                *st = PairingState::Denied;
                Ok(())
            }
            _ => Err(RemoteError::new(codes::PAIRING_NOT_FOUND, "no such pairing")),
        }
    }

    async fn pairing_cancel(&self, pair_id: &str) -> RemoteResult<()> {
        let mut s = self.st();
        match s.offer.as_mut() {
            Some((o, _, st)) if o.pair_id == pair_id && !is_final(*st) => {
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
        let mut session_changed = false;
        {
            let mut s = self.st();
            if let (Some(id), "connected" | "disconnected") = (&rec.device_id, rec.event) {
                let open = s.sessions.entry(id.clone()).or_default();
                *open = if rec.event == "connected" { *open + 1 } else { open.saturating_sub(1) };
                let online = *open > 0;
                if let Some(d) = s.devices.iter_mut().find(|d| &d.id == id) {
                    d.online = online;
                    d.last_seen_ms = Some(now());
                    session_changed = true;
                }
            }
            s.push_audit(rec.device_id, rec.device_name, rec.event, rec.method, rec.approval_id);
        }
        // the real service tells the page about both, too
        self.changed("audit");
        if session_changed {
            self.changed("devices");
            self.changed("status");
        }
    }

    fn notify(&self, _kind: &str) {
        self.st().notified += 1;
    }

    fn live_grant(&self, device_id: &str) -> Option<DeviceGrant> {
        // Like the real service, a revoked phone gets the lowest grant, never the one its session started with: the fake
        // cannot close that session, and a request from it must not keep its old rights. An id the fake never handed out
        // (a test's own principal) keeps "no opinion".
        // In demo mode an unknown id gets the lowest grant too (and `device_revoked` refuses its calls).
        let s = self.st();
        if s.revoked.iter().any(|r| r == device_id) || (s.known_devices_only && !Self::known_live(&s, device_id)) {
            return Some(DeviceGrant::new(Scope::Read, false));
        }
        s.devices.iter().find(|d| d.id == device_id).map(RemoteDevice::grant)
    }

    fn device_revoked(&self, device_id: &str) -> bool {
        let s = self.st();
        if s.known_devices_only {
            return !Self::known_live(&s, device_id);
        }
        s.revoked.iter().any(|r| r == device_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pair(f: &FakeRemote, name: Option<&str>) -> RemoteResult<RemoteDevice> {
        let offer = f.pairing_start(PairMode::Qr).await?;
        for _ in 0..3 {
            f.pairing_status(&offer.pair_id).await?;
        }
        f.pairing_approve(&offer.pair_id, DeviceGrant::new(Scope::Chat, false), name.map(str::to_string)).await
    }

    #[tokio::test]
    async fn a_revoked_id_is_never_handed_out_again() {
        let f = FakeRemote::new();
        let a = pair(&f, None).await.unwrap();
        assert_eq!(a.id.len(), 32);
        f.revoke_device(&a.id).await.unwrap();
        let b = pair(&f, Some("  Tablet  ")).await.unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(b.name, "Tablet");
        let ids: Vec<String> = f.list_devices().await.unwrap().into_iter().map(|d| d.id).collect();
        let mut uniq = ids.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(ids.len(), uniq.len());
        assert_eq!(f.live_grant(&a.id), Some(DeviceGrant::new(Scope::Read, false)), "a revoked phone keeps no rights");
        assert_eq!(f.live_grant("never-handed-out"), None);
    }

    #[tokio::test]
    async fn the_demo_service_refuses_device_ids_it_never_handed_out() {
        let f = FakeRemote::demo();
        let known = f.list_devices().await.unwrap()[0].id.clone();
        assert!(!f.device_revoked(&known), "a phone it handed out is served");
        assert_eq!(f.live_grant(&known), f.st().devices.iter().find(|d| d.id == known).map(RemoteDevice::grant));
        for unknown in ["never-handed-out", "ffffffffffffffffffffffffffffffff", ""] {
            assert!(f.device_revoked(unknown), "{unknown:?} is refused");
            assert_eq!(f.live_grant(unknown), Some(DeviceGrant::new(Scope::Read, false)), "{unknown:?} keeps no rights");
        }
        // A phone paired during the demo is known from then on; revoking it makes it unknown again.
        let paired = pair(&f, Some("Tablet")).await.unwrap();
        assert!(!f.device_revoked(&paired.id));
        f.revoke_device(&paired.id).await.unwrap();
        assert!(f.device_revoked(&paired.id));
        // The test service keeps "no opinion" for ids of a test's own.
        assert!(!FakeRemote::new().device_revoked("never-handed-out"));
    }

    #[tokio::test]
    async fn an_expired_offer_cannot_be_approved() {
        let f = FakeRemote::new();
        let offer = f.pairing_start(PairMode::Qr).await.unwrap();
        for _ in 0..3 {
            f.pairing_status(&offer.pair_id).await.unwrap();
        }
        if let Some((o, _, _)) = f.st().offer.as_mut() {
            o.expires_at_ms = now() - 1;
        }
        assert_eq!(f.pairing_status(&offer.pair_id).await.unwrap().state, PairingState::Expired);
        let e = f.pairing_approve(&offer.pair_id, DeviceGrant::new(Scope::Chat, false), None).await.unwrap_err();
        assert_eq!(e.code, codes::PAIRING_NOT_FOUND);
    }

    #[tokio::test]
    async fn revoke_and_scope_changes_are_logged_and_reported() {
        let f = FakeRemote::new();
        let id = f.list_devices().await.unwrap()[0].id.clone();
        let g = f.live_grant(&id).unwrap();
        // the same grant again is not a change
        f.set_device_grant(&id, g).await.unwrap();
        assert!(!f.audit_events().contains(&"scope_changed".to_string()));
        f.set_device_grant(&id, DeviceGrant::new(Scope::Read, false)).await.unwrap();
        assert_eq!(f.audit_events().last().map(String::as_str), Some("scope_changed"));
        assert!(!f.device_revoked(&id));
        f.revoke_device(&id).await.unwrap();
        assert!(f.device_revoked(&id) && f.live_grant(&id) == Some(DeviceGrant::new(Scope::Read, false)));
        let last = f.audit_rows().pop().unwrap();
        assert_eq!((last.event.as_str(), last.device_id.as_deref()), ("revoked", Some(id.as_str())));
        assert_eq!(f.revoke_device(&id).await.unwrap_err().code, codes::DEVICE_NOT_FOUND);
        // deleting the account ends every remaining phone
        let rest: Vec<String> = f.list_devices().await.unwrap().into_iter().map(|d| d.id).collect();
        assert!(!rest.is_empty());
        f.account_delete().await.unwrap();
        assert!(rest.iter().all(|r| f.device_revoked(r)));
        assert!(f.list_devices().await.unwrap().is_empty() && f.audit_rows().is_empty());
    }

    #[test]
    fn the_activity_log_is_capped() {
        let f = FakeRemote::new();
        for _ in 0..MAX_AUDIT + 50 {
            f.record_audit(AuditRecord { device_id: None, device_name: None, event: "rate_limited", method: None, approval_id: None });
        }
        let rows = f.audit_rows();
        assert_eq!(rows.len(), MAX_AUDIT);
        // ids keep counting up and the newest rows are the ones kept
        assert!(rows.windows(2).all(|w| w[0].id < w[1].id));
        assert_eq!(rows.last().unwrap().id as usize, 7 + MAX_AUDIT + 50);
    }

    #[tokio::test]
    async fn names_are_validated() {
        let f = FakeRemote::new();
        let id = f.list_devices().await.unwrap()[0].id.clone();
        for bad in ["", "   ", "a\u{7}b", "\u{202E}enohp tseT", "Pix\u{200B}el 8", "a\u{2067}b", "\u{2060}", "\u{200C}", "\u{200D}", "\u{3164}", "iPhone\u{2060}15"] {
            assert_eq!(f.rename_device(&id, bad).await.unwrap_err().code, codes::BAD_REQUEST, "{bad:?}");
        }
        let long = "x".repeat(65);
        assert!(f.update_settings(RemoteSettingsPatch { device_name: Some(long), ..Default::default() }).await.is_err());
        let s = f.update_settings(RemoteSettingsPatch { device_name: Some(" Work Mac ".into()), ..Default::default() }).await.unwrap();
        assert_eq!(s.device_name, "Work Mac");
    }

    #[tokio::test]
    async fn nobody_is_online_while_the_link_is_off() {
        let f = FakeRemote::new();
        assert_eq!(f.status().await.phones_online, 1);
        assert!(f.list_devices().await.unwrap().iter().any(|d| d.online));
        f.update_settings(RemoteSettingsPatch { enabled: Some(false), ..Default::default() }).await.unwrap();
        assert_eq!(f.status().await.phones_online, 0);
        assert!(f.list_devices().await.unwrap().iter().all(|d| !d.online));
    }

    #[tokio::test]
    async fn the_fake_follows_the_real_input_rules() {
        let f = FakeRemote::new();
        for bad in ["http://localhost.evil.example", "http://localhost@evil.example", "http://127.0.0.1.nip.io", "https://", "https://relay.example/path?q=1#f", "ftp://x"] {
            assert!(relay_url_ok(bad).is_none(), "{bad}");
        }
        assert_eq!(relay_url_ok("https://relay.example:8443/").as_deref(), Some("https://relay.example:8443"));
        assert!(relay_url_ok("http://127.0.0.1:8100").is_some() && relay_url_ok("http://[::1]:9").is_some());
        // signed in: the relay address cannot move
        let e = f.update_settings(RemoteSettingsPatch { relay_url: Some("https://other.example".into()), ..Default::default() }).await.unwrap_err();
        assert_eq!(e.code, codes::BAD_REQUEST);

        let out = FakeRemote::signed_out();
        for bad in ["@", "a@", "@b", "a b@c.d"] {
            let r = out.sign_in_start(SignInStart { method: SignInMethod::Email, email: Some(bad.into()), accept_terms: true }).await;
            assert!(r.is_err(), "{bad}");
        }
        let p = out.sign_in_start(SignInStart { method: SignInMethod::Email, email: Some("me@example.org".into()), accept_terms: true }).await.unwrap();
        assert!(!p.message.unwrap_or_default().contains("me@example.org"), "the address is not echoed");
        assert!(out.sign_in_verify(&p.request_id, "1a2b3c4d5e6f7g8h").await.is_err());
        out.sign_in_verify(&p.request_id, "1234-5678").await.unwrap();
        // cancelling an old id leaves the running sign-in alone
        out.sign_in_cancel("old").await.unwrap();
        assert!(out.sign_in_poll(&p.request_id).await.is_ok());

        // a finished offer cannot be denied or cancelled any more; a new offer gets a new id
        let offer = f.pairing_start(PairMode::Qr).await.unwrap();
        for _ in 0..3 {
            f.pairing_status(&offer.pair_id).await.unwrap();
        }
        f.pairing_approve(&offer.pair_id, DeviceGrant::new(Scope::Chat, false), None).await.unwrap();
        assert_eq!(f.pairing_deny(&offer.pair_id).await.unwrap_err().code, codes::PAIRING_NOT_FOUND);
        assert_eq!(f.pairing_cancel(&offer.pair_id).await.unwrap_err().code, codes::PAIRING_NOT_FOUND);
        f.revoke_device(&f.list_devices().await.unwrap()[0].id).await.unwrap();
        let next = f.pairing_start(PairMode::Qr).await.unwrap();
        assert_ne!(next.pair_id, offer.pair_id);
    }

    #[tokio::test]
    async fn flag_changes_get_their_own_activity_row() {
        let f = FakeRemote::new();
        let id = f.list_devices().await.unwrap()[1].id.clone();
        f.set_device_grant(&id, DeviceGrant::new(Scope::Approve, true)).await.unwrap();
        assert_eq!(f.audit_events().last().map(String::as_str), Some("dangerous_allowed"));
        f.set_device_grant(&id, DeviceGrant::new(Scope::Full, false)).await.unwrap();
        let ev = f.audit_events();
        assert_eq!(&ev[ev.len() - 2..], ["scope_changed", "dangerous_blocked"]);
    }

    #[tokio::test]
    async fn a_waiting_pairing_ends_with_the_link_and_a_new_phone_is_offline_until_it_connects() {
        let f = FakeRemote::new();
        let offer = f.pairing_start(PairMode::Qr).await.unwrap();
        for _ in 0..3 {
            f.pairing_status(&offer.pair_id).await.unwrap();
        }
        f.sign_out().await.unwrap();
        let e = f.pairing_approve(&offer.pair_id, DeviceGrant::new(Scope::Full, true), None).await.unwrap_err();
        assert_eq!(e.code, codes::PAIRING_NOT_FOUND);
        assert_eq!(f.pairing_status(&offer.pair_id).await.unwrap().state, PairingState::Failed);

        let f = FakeRemote::new();
        let d = pair(&f, None).await.unwrap();
        assert_eq!((d.online, d.last_seen_ms), (false, None));
        let session = |event| AuditRecord { device_id: Some(d.id.clone()), device_name: Some(d.name.clone()), event, method: None, approval_id: None };
        let online = || async { f.list_devices().await.unwrap().iter().find(|x| x.id == d.id).unwrap().online };
        // two sessions at once: online until the last one ends
        f.record_audit(session("connected"));
        f.record_audit(session("connected"));
        f.record_audit(session("disconnected"));
        assert!(online().await);
        f.record_audit(session("disconnected"));
        assert!(!online().await);
        // switched off: no new offer either
        f.update_settings(RemoteSettingsPatch { enabled: Some(false), ..Default::default() }).await.unwrap();
        assert_eq!(f.pairing_start(PairMode::Qr).await.unwrap_err().code, codes::UNAVAILABLE);
    }
}
