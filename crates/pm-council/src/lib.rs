//! The Council: a Rust port of AgentCouncil (MIT, commit 8da261d).
//!
//! * [`Council::discuss`] - the 5-stage sequential deliberation (`orchestrator.py`).
//! * [`PlanExecutor::execute_plan`] - the autonomous Code -> Review -> Test -> UI build -> Deploy
//!   pipeline (`execution_engine.py`), with every shell command gated by [`ExecutionGate`].
//! * [`agents`] - the 8 CLI agents (`agents/*.py`, `config.py`).
//! * [`history`], [`projects`], [`summary`], [`roles`], [`i18n`] - the remaining modules.
//!
//! Members are either CLI agents or Polymind models ([`ModelMemberRunner`]).
//! Progress is emitted as `AgentEvent::Status { topic: "council", payload }`, see [`events`].

pub mod agents;
pub mod engine;
pub mod events;
pub mod history;
pub mod i18n;
pub mod member;
pub mod orchestrator;
pub mod process;
pub mod projects;
pub mod roles;
pub mod summary;

pub use agents::{
    friendly_error, probe_version, shorten, agent_meta, agent_metas, agent_role, detect_agents, discover_bin, AgentAvailability, AgentMeta, AgentResponse, BinLocation,
    CliAgent, ParsedOutput, DEFAULT_TIMEOUT_SECS,
};
pub use engine::{
    detect_deploy_command, detect_test_command, detect_ui_build_command, get_git_diff_summary, plan_from_responses, CoderPool, ExecutionGate,
    ExecutionOutcome, AllowAllGate, DenyAllGate, PlanExecutor,
};
pub use events::{take_other_language, CouncilEnvelope, CouncilEvent, CouncilEvents, OTHER_LANGUAGE, TOPIC};
pub use history::{list_history, save_session, save_session_history, session_status, task_title, HistoryEntry, SavedHistory};
pub use i18n::{t, Lang};
pub use member::{CouncilEnv, INTERNAL_SESSION_TITLE, Member, ModelMember, ModelMemberRunner, Roster, ShellRunner, SystemShell};
pub use orchestrator::{Council, CouncilTurn};
pub use process::{ProcError, ProcOutput};
pub use projects::{canonical_project_path, project_key, default_source_dir, filter_projects, find_project, scan_projects, ProjectInfo};
pub use roles::{role_info, role_step_label, roles_table, RoleConfig, RoleInfo, RoleRow, ROLE_ORDER};
pub use summary::{is_ready, required_successes, CouncilSummary, SummaryRow, SummaryStatus, DEFAULT_MIN_STAGES};
