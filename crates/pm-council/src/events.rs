//! Progress events: `AgentEvent::Status { topic: "council", payload }`.
//!
//! The payload is a [`CouncilEnvelope`]: `{ "runId": "...", "kind": "stageStarted", ... }`.

use pm_types::{AgentEvent, EventSink};
use serde::{Deserialize, Serialize};

use crate::agents::AgentResponse;
use crate::summary::CouncilSummary;

/// Status topic carried by every council event.
pub const TOPIC: &str = "council";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CouncilEvent {
    /// A discussion (`mode = "discuss"`) or plan execution (`mode = "execute"`) began.
    Started { mode: String, project_name: String, project_path: String, message: String },
    /// Discussion stage `stage` (1..=5) of `total` began.
    StageStarted { stage: u8, total: u8, role: String, role_title: String, agent_id: String, agent_name: String, icon: String, message: String },
    /// Discussion stage finished with this member response.
    /// `status`: `completed` | `failed` | `limited` | `cancelled`; `error`: short human reason (set unless completed).
    StageFinished { stage: u8, role: String, response: AgentResponse, #[serde(default)] status: String, #[serde(default)] error: Option<String> },
    /// Execution phase 1..=5 (1 code, 2 review, 3 tests, 4 UI build, 5 deploy) started an attempt.
    PhaseStarted { phase: u8, name: String, attempt: u32, max_attempts: u32, agent_id: String, agent_name: String, message: String },
    /// Raw member output produced inside an execution phase (coder / test writer / fixer).
    /// `status`: `completed` | `failed` | `limited` | `cancelled` | `denied`; `error`: short reason when not completed.
    AgentOutput { phase: u8, response: AgentResponse, #[serde(default)] status: String, #[serde(default)] error: Option<String> },
    /// `git status --short` after the coder finished.
    ModifiedFiles { status: String },
    /// `unavailable`: the reviewer could not run (not installed, not signed in, denied, timed out): this is not a
    /// verdict, `approved` is false and `feedback` empty; `error` holds the short reason.
    ReviewResult {
        approved: bool,
        feedback: String,
        reviewer_id: String,
        reviewer_name: String,
        attempt: u32,
        max_attempts: u32,
        #[serde(default)]
        unavailable: bool,
        #[serde(default)]
        error: Option<String>,
    },
    /// `not_available`: the command itself is missing (exit 127 / "command not found"): the tests did not run, which
    /// is different from tests that failed.
    TestResult { passed: bool, skipped: bool, command: Option<String>, exit_code: Option<i32>, output_tail: String, attempt: u32, max_attempts: u32, #[serde(default)] not_available: bool },
    /// LLM swap (developer rotation).
    CoderSwapped { from: String, to: String, reason: String },
    BuildResult { passed: bool, skipped: bool, command: Option<String>, exit_code: Option<i32>, output_tail: String, attempt: u32, max_attempts: u32, #[serde(default)] not_available: bool },
    DeployResult { success: bool, skipped: bool, command: Option<String>, exit_code: Option<i32>, output_tail: String },
    /// Narrative line (what the Python CLI printed). `level`: info | success | warn | error.
    Message { level: String, text: String },
    /// Summary card data (discussion).
    Summary { summary: CouncilSummary },
    /// Terminal event of a run. `status`: `completed` | `partial` | `failed` | `cancelled`.
    Finished { mode: String, success: bool, message: String, #[serde(default)] status: String },
}

/// Wire payload: run id + flattened event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CouncilEnvelope {
    pub run_id: String,
    #[serde(flatten)]
    pub event: CouncilEvent,
}

/// Emitter bound to a run id.
#[derive(Clone, Debug)]
pub struct CouncilEvents {
    sink: EventSink,
    run_id: String,
}

impl CouncilEvents {
    pub fn new(sink: EventSink, run_id: impl Into<String>) -> Self {
        Self { sink, run_id: run_id.into() }
    }

    pub fn noop() -> Self {
        Self { sink: EventSink::noop(), run_id: String::new() }
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub fn emit(&self, event: CouncilEvent) {
        let env = CouncilEnvelope { run_id: self.run_id.clone(), event };
        if let Ok(payload) = serde_json::to_value(&env) {
            self.sink.emit(AgentEvent::Status { topic: TOPIC.to_string(), payload });
        }
    }

    pub fn message(&self, level: &str, text: impl Into<String>) {
        self.emit(CouncilEvent::Message { level: level.into(), text: text.into() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_shape() {
        let got = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let g = got.clone();
        let ev = CouncilEvents::new(EventSink::new(move |e| g.lock().unwrap().push(e)), "r1");
        ev.emit(CouncilEvent::CoderSwapped { from: "A".into(), to: "B".into(), reason: "x".into() });
        let first = got.lock().unwrap()[0].clone();
        match &first {
            AgentEvent::Status { topic, payload } => {
                assert_eq!(topic, "council");
                assert_eq!(payload["kind"], "coderSwapped");
                assert_eq!(payload["runId"], "r1");
                assert_eq!(payload["to"], "B");
            }
            _ => panic!(),
        }
    }
}
