//! Test doubles shared by integration-style unit tests.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use pm_types::*;
use serde_json::Value;

use crate::HeadlessRunner;

#[derive(Default)]
pub struct MemStore {
    pub kv: Mutex<BTreeMap<String, Value>>,
    pub usage: Mutex<Vec<UsageRecord>>,
    pub chats: Mutex<BTreeMap<String, SessionMeta>>,
}

impl MemStore {
    pub fn add_chat(&self, id: &str, cwd: Option<std::path::PathBuf>) {
        let meta = SessionMeta {
            id: id.into(), project_id: None, parent_id: None, parent_message_id: None, title: id.into(), kind: SessionKind::Chat, cwd,
            target: RouteTarget::Auto { tags: vec![] }, plan_target: None, compare_models: vec![], agent_profile_id: None, mode: Default::default(),
            routing: Default::default(), auto_approve: None, created_at: 0, updated_at: 0, archived: false, pinned: false, cost_usd: 0.0, total_tokens: 0,
        };
        self.chats.lock().unwrap().insert(id.into(), meta);
    }
}

#[async_trait]
impl Store for MemStore {
    async fn list_projects(&self) -> PmResult<Vec<Project>> { Ok(vec![]) }
    async fn upsert_project(&self, _: &Project) -> PmResult<()> { Ok(()) }
    async fn delete_project(&self, _: &str) -> PmResult<()> { Ok(()) }
    async fn list_sessions(&self, _: Option<&str>, _: bool) -> PmResult<Vec<SessionMeta>> { Ok(vec![]) }
    async fn get_session(&self, id: &str) -> PmResult<Option<SessionMeta>> { Ok(self.chats.lock().unwrap().get(id).cloned()) }
    async fn upsert_session(&self, _: &SessionMeta) -> PmResult<()> { Ok(()) }
    async fn delete_session(&self, _: &str) -> PmResult<()> { Ok(()) }
    async fn child_sessions(&self, _: &str) -> PmResult<Vec<SessionMeta>> { Ok(vec![]) }
    async fn list_messages(&self, _: &str) -> PmResult<Vec<Message>> { Ok(vec![]) }
    async fn append_message(&self, _: &str, _: &Message) -> PmResult<()> { Ok(()) }
    async fn update_message(&self, _: &str, _: &Message) -> PmResult<()> { Ok(()) }
    async fn truncate_after(&self, _: &str, _: &str) -> PmResult<()> { Ok(()) }
    async fn search_messages(&self, _: &str, _: usize) -> PmResult<Vec<(SessionMeta, Message)>> { Ok(vec![]) }
    async fn list_agents(&self) -> PmResult<Vec<AgentProfile>> { Ok(vec![]) }
    async fn upsert_agent(&self, _: &AgentProfile) -> PmResult<()> { Ok(()) }
    async fn delete_agent(&self, _: &str) -> PmResult<()> { Ok(()) }
    async fn list_checkpoints(&self, _: &str) -> PmResult<Vec<Checkpoint>> { Ok(vec![]) }
    async fn add_checkpoint(&self, _: &Checkpoint) -> PmResult<()> { Ok(()) }
    async fn record_usage(&self, u: &UsageRecord) -> PmResult<()> {
        self.usage.lock().unwrap().push(u.clone());
        Ok(())
    }
    async fn usage_summary(&self, _: &UsageQuery) -> PmResult<UsageSummary> { Ok(UsageSummary::default()) }
    async fn recent_usage(&self, _: usize) -> PmResult<Vec<UsageRecord>> { Ok(self.usage.lock().unwrap().clone()) }
    async fn kv_get(&self, key: &str) -> PmResult<Option<Value>> { Ok(self.kv.lock().unwrap().get(key).cloned()) }
    async fn kv_set(&self, key: &str, value: &Value) -> PmResult<()> {
        self.kv.lock().unwrap().insert(key.to_string(), value.clone());
        Ok(())
    }
    async fn kv_delete(&self, key: &str) -> PmResult<()> {
        self.kv.lock().unwrap().remove(key);
        Ok(())
    }
    async fn kv_list(&self, prefix: &str) -> PmResult<Vec<(String, Value)>> {
        Ok(self.kv.lock().unwrap().iter().filter(|(k, _)| k.starts_with(prefix)).map(|(k, v)| (k.clone(), v.clone())).collect())
    }
}

#[derive(Default)]
pub struct MemSecrets(pub Mutex<BTreeMap<(String, String), String>>);

#[async_trait]
impl SecretStore for MemSecrets {
    async fn get(&self, p: &str, l: &str) -> Option<String> {
        self.0.lock().unwrap().get(&(p.to_string(), l.to_string())).cloned()
    }
    async fn set(&self, p: &str, l: &str, s: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert((p.to_string(), l.to_string()), s.to_string());
        Ok(())
    }
    async fn delete(&self, p: &str, l: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(&(p.to_string(), l.to_string()));
        Ok(())
    }
}

/// Router that streams a fixed script and records the last request.
pub struct FakeRouter {
    pub events: Vec<StreamEvent>,
    pub last: Mutex<Option<(RouteTarget, RoutingPrefs, ChatRequest)>>,
}

impl FakeRouter {
    pub fn new(events: Vec<StreamEvent>) -> Arc<Self> {
        Arc::new(Self { events, last: Mutex::new(None) })
    }
}

#[async_trait]
impl ModelRouter for FakeRouter {
    async fn chat_stream(
        &self,
        target: &RouteTarget,
        prefs: &RoutingPrefs,
        req: ChatRequest,
        _cancel: CancellationToken,
    ) -> Result<(ModelRef, ChatStream), ProviderError> {
        *self.last.lock().unwrap() = Some((target.clone(), prefs.clone(), req));
        let evs: Vec<Result<StreamEvent, ProviderError>> = self.events.iter().cloned().map(Ok).collect();
        Ok((ModelRef::new("fake", "model-1"), Box::pin(futures::stream::iter(evs))))
    }
    async fn list_models(&self) -> Vec<ModelInfo> {
        vec![ModelInfo {
            id: "model-1".into(),
            provider: "fake".into(),
            display_name: "Model One".into(),
            description: None,
            context_window: Some(8192),
            max_output: None,
            capabilities: Capabilities::default(),
            input_modalities: vec![Modality::Text],
            output_modalities: vec![Modality::Text],
            pricing: Pricing::Free,
            free: true,
            tags: vec![],
        }]
    }
    async fn get_model(&self, _: &ModelRef) -> Option<ModelInfo> { None }
    async fn refresh(&self) -> Result<(), ProviderError> { Ok(()) }
}

/// Runner that echoes the prompt and keeps/creates a session id.
#[derive(Default)]
pub struct EchoRunner {
    pub calls: Mutex<Vec<(String, Option<String>)>>,
    pub reply: Mutex<Option<String>>,
    /// Permission profiles passed by `run_with_policy` (one entry per automation run).
    pub policies: Mutex<Vec<Option<AutoApprove>>>,
    /// A test that takes the write half holds every run (after it was recorded in `calls`) until it lets go.
    pub hold: Arc<tokio::sync::RwLock<()>>,
    /// `run_outcome` reports the run as stopped (like the engine does for a cancelled run).
    pub report_cancelled: Mutex<bool>,
}

#[async_trait]
impl HeadlessRunner for EchoRunner {
    async fn run(
        &self,
        prompt: &str,
        _target: Option<RouteTarget>,
        _agent: Option<&str>,
        _cwd: Option<std::path::PathBuf>,
        session_id: Option<String>,
    ) -> PmResult<(String, String)> {
        self.calls.lock().unwrap().push((prompt.to_string(), session_id.clone()));
        let _ = self.hold.read().await;
        let sid = session_id.unwrap_or_else(|| "sess-1".into());
        let reply = self.reply.lock().unwrap().clone().unwrap_or_else(|| format!("echo: {prompt}"));
        Ok((sid, reply))
    }

    async fn run_with_policy(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent: Option<&str>,
        cwd: Option<std::path::PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
    ) -> PmResult<(String, String)> {
        self.policies.lock().unwrap().push(policy);
        self.run(prompt, target, agent, cwd, session_id).await
    }

    async fn run_outcome(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent: Option<&str>,
        cwd: Option<std::path::PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
    ) -> PmResult<crate::HeadlessRunOutcome> {
        let (session_id, text) = self.run_with_policy(prompt, target, agent, cwd, session_id, policy).await?;
        Ok(crate::HeadlessRunOutcome { session_id, text, cancelled: *self.report_cancelled.lock().unwrap() })
    }

    /// Reports the chat before the run starts, like the engine does.
    async fn run_outcome_reporting(
        &self,
        prompt: &str,
        target: Option<RouteTarget>,
        agent: Option<&str>,
        cwd: Option<std::path::PathBuf>,
        session_id: Option<String>,
        policy: Option<AutoApprove>,
        on_session: crate::SessionReport,
    ) -> PmResult<crate::HeadlessRunOutcome> {
        on_session(session_id.as_deref().unwrap_or("sess-1"));
        self.run_outcome(prompt, target, agent, cwd, session_id, policy).await
    }
}
