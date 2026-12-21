//! Council members: CLI agents or Polymind models, plus the runtime environment they run in.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use pm_types::{ModelRef, RouteTarget};
use tokio_util::sync::CancellationToken;

use crate::agents::{agent_meta, discover_bin, resolve_model, AgentResponse, CliAgent, DEFAULT_TIMEOUT_SECS};
use crate::i18n::{t, Lang};
use crate::process::{run_shell_line, ProcError, ProcOutput};

/// Executes a prompt with a Polymind model (the desktop app implements this over `pm-engine::run_headless`).
#[async_trait]
pub trait ModelMemberRunner: Send + Sync {
    /// Run a prompt with a Polymind model in project_dir. write_mode=true -> tools enabled (edits/commands
    /// auto-approved except Dangerous); false -> read-only tools.
    async fn run(&self, target: &RouteTarget, prompt: &str, project_dir: &Path, write_mode: bool, cancel: CancellationToken) -> Result<String, String>;
}

/// Runs the detected test / build / deploy command lines (replaceable in tests).
#[async_trait]
pub trait ShellRunner: Send + Sync {
    async fn run(&self, command: &str, cwd: &Path, timeout: Duration, cancel: &CancellationToken) -> Result<ProcOutput, ProcError>;
}

/// Real shell (`sh -c` / `cmd /C`).
pub struct SystemShell;

#[async_trait]
impl ShellRunner for SystemShell {
    async fn run(&self, command: &str, cwd: &Path, timeout: Duration, cancel: &CancellationToken) -> Result<ProcOutput, ProcError> {
        run_shell_line(command, cwd, timeout, cancel).await
    }
}

/// How a role references its member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberRef {
    /// CLI agent id.
    Cli(String),
    /// `model:<provider>/<model>`
    Model(String),
    /// `alias:<handle>`
    Alias(String),
}

impl MemberRef {
    pub fn parse(id: &str) -> MemberRef {
        if let Some(m) = id.strip_prefix("model:") {
            MemberRef::Model(m.to_string())
        } else if let Some(a) = id.strip_prefix("alias:") {
            MemberRef::Alias(a.trim_start_matches('@').to_string())
        } else {
            MemberRef::Cli(id.to_string())
        }
    }
}

/// Everything a council run needs from the host.
#[derive(Clone)]
pub struct CouncilEnv {
    pub runner: Option<Arc<dyn ModelMemberRunner>>,
    /// `alias:<handle>` -> target.
    pub aliases: HashMap<String, RouteTarget>,
    /// Per-agent model pinning (agent id -> slug); falls back to `AGENT_COUNCIL_MODEL_<ID>`.
    pub agent_models: HashMap<String, String>,
    /// Binary path overrides (agent id -> path).
    pub bin_overrides: HashMap<String, PathBuf>,
    /// Per member call timeout (`TIMEOUT_SECONDS`, 300s).
    pub timeout: Duration,
    pub test_timeout: Duration,
    pub deploy_timeout: Duration,
    pub shell: Arc<dyn ShellRunner>,
}

impl Default for CouncilEnv {
    fn default() -> Self {
        Self {
            runner: None,
            aliases: HashMap::new(),
            agent_models: HashMap::new(),
            bin_overrides: HashMap::new(),
            timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECS),
            test_timeout: Duration::from_secs(180),
            deploy_timeout: Duration::from_secs(300),
            shell: Arc::new(SystemShell),
        }
    }
}

impl CouncilEnv {
    pub fn with_runner(mut self, r: Arc<dyn ModelMemberRunner>) -> Self {
        self.runner = Some(r);
        self
    }
}

#[derive(Debug, Clone)]
pub struct ModelMember {
    pub id: String,
    pub name: String,
    pub target: RouteTarget,
}

#[derive(Debug, Clone)]
pub enum Member {
    Cli(CliAgent),
    Model(ModelMember),
}

fn looks_limited(err: &str) -> bool {
    let l = err.to_lowercase();
    ["rate limit", "rate_limit", "session limit", "quota", "429", "too many requests"].iter().any(|n| l.contains(n))
}

impl Member {
    /// Id used in role config (`claude`, `model:openai/gpt-x`, `alias:fast`).
    pub fn id(&self) -> String {
        match self {
            Member::Cli(a) => a.meta.id.to_string(),
            Member::Model(m) => m.id.clone(),
        }
    }

    pub fn name(&self) -> String {
        match self {
            Member::Cli(a) => a.meta.name.to_string(),
            Member::Model(m) => m.name.clone(),
        }
    }

    pub fn provider(&self) -> String {
        match self {
            Member::Cli(a) => a.meta.provider.to_string(),
            Member::Model(m) => match &m.target {
                RouteTarget::Model { model, .. } => model.provider.clone(),
                _ => "Polymind".to_string(),
            },
        }
    }

    pub fn icon(&self) -> String {
        match self {
            Member::Cli(a) => a.meta.icon.to_string(),
            Member::Model(_) => "🤖".to_string(),
        }
    }

    /// Run `prompt` in `project_dir`. `role_hint` becomes the response role of model members
    /// (CLI agents report their own role, like the original).
    pub async fn execute(&self, env: &CouncilEnv, prompt: &str, project_dir: &Path, write_mode: bool, lang: Lang, role_hint: &str, cancel: &CancellationToken) -> AgentResponse {
        match self {
            Member::Cli(a) => a.execute(prompt, project_dir, env.timeout, write_mode, lang, cancel).await,
            Member::Model(m) => {
                let start = Instant::now();
                let mk = |success: bool, content: String, error: Option<String>, is_limited: bool| AgentResponse {
                    agent_id: m.id.clone(),
                    name: m.name.clone(),
                    role: role_hint.to_string(),
                    success,
                    content,
                    execution_time_secs: start.elapsed().as_secs_f64(),
                    error,
                    is_limited,
                };
                let Some(runner) = env.runner.clone() else {
                    return mk(false, String::new(), Some(t(lang, "No model runner is configured for Polymind model members.", "Polymind model üyeleri için model çalıştırıcı yapılandırılmamış.")), false);
                };
                let child = cancel.child_token();
                let fut = runner.run(&m.target, prompt, project_dir, write_mode, child.clone());
                tokio::select! {
                    _ = cancel.cancelled() => { child.cancel(); mk(false, String::new(), Some(t(lang, "Cancelled.", "İptal edildi.")), false) }
                    r = tokio::time::timeout(env.timeout, fut) => match r {
                        Err(_) => { child.cancel(); mk(false, String::new(), Some(t(lang, format!("Timed out ({}s). The agent did not respond.", env.timeout.as_secs()), format!("Zaman aşımı ({}s). Ajan yanıt vermedi.", env.timeout.as_secs()))), false) }
                        Ok(Ok(text)) => {
                            let text = text.trim().to_string();
                            if text.is_empty() {
                                mk(false, String::new(), Some(t(lang, format!("{} returned an empty response.", m.name), format!("{} boş yanıt döndürdü.", m.name))), false)
                            } else {
                                mk(true, text, None, false)
                            }
                        }
                        Ok(Err(e)) => { let lim = looks_limited(&e); mk(false, String::new(), Some(e), lim) }
                    },
                }
            }
        }
    }
}

/// Builds members from role-config ids.
#[derive(Clone)]
pub struct Roster {
    pub env: Arc<CouncilEnv>,
}

impl Roster {
    pub fn new(env: Arc<CouncilEnv>) -> Self {
        Self { env }
    }

    /// `get_agent_instances()[id]`, extended with models: `None` for unknown / malformed ids.
    pub fn resolve(&self, id: &str) -> Option<Member> {
        match MemberRef::parse(id) {
            MemberRef::Cli(cid) => {
                let meta = agent_meta(&cid)?;
                let bin = discover_bin(&cid, &self.env.bin_overrides)?.path;
                let model = resolve_model(&cid, &self.env.agent_models, |k| std::env::var(k).ok());
                Some(Member::Cli(CliAgent::new(meta, bin, model)))
            }
            MemberRef::Model(m) => {
                let (provider, model) = m.split_once('/')?;
                if provider.is_empty() || model.is_empty() {
                    return None;
                }
                Some(Member::Model(ModelMember {
                    id: id.to_string(),
                    name: m.clone(),
                    target: RouteTarget::Model { model: ModelRef::new(provider, model), fallbacks: vec![] },
                }))
            }
            MemberRef::Alias(h) => {
                let target = self.env.aliases.get(&h)?.clone();
                Some(Member::Model(ModelMember { id: id.to_string(), name: format!("@{h}"), target }))
            }
        }
    }

    /// `self.agents.get(id, self.agents[default_id])`
    pub fn get_or(&self, id: &str, default_id: &str) -> Member {
        self.resolve(id)
            .or_else(|| self.resolve(default_id))
            .unwrap_or_else(|| Member::Cli(CliAgent::new(agent_meta("claude").expect("claude meta"), PathBuf::from("claude"), None)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_refs() {
        assert_eq!(MemberRef::parse("claude"), MemberRef::Cli("claude".into()));
        assert_eq!(MemberRef::parse("model:openai/gpt-x"), MemberRef::Model("openai/gpt-x".into()));
        assert_eq!(MemberRef::parse("alias:@fast"), MemberRef::Alias("fast".into()));
    }

    #[test]
    fn resolve_variants_and_fallback() {
        let mut env = CouncilEnv::default();
        env.aliases.insert("fast".into(), RouteTarget::Auto { tags: vec![] });
        let r = Roster::new(Arc::new(env));
        assert_eq!(r.resolve("qwen").unwrap().id(), "qwen");
        assert_eq!(r.resolve("model:groq/llama-3").unwrap().name(), "groq/llama-3");
        assert_eq!(r.resolve("alias:fast").unwrap().name(), "@fast");
        assert!(r.resolve("alias:none").is_none());
        assert!(r.resolve("model:nope").is_none());
        assert_eq!(r.get_or("bogus", "codex").id(), "codex");
    }
}
