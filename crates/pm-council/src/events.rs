//! Progress events: `AgentEvent::Status { topic: "council", payload }`.
//!
//! The payload is a [`CouncilEnvelope`]: `{ "runId": "...", "kind": "stageStarted", ... }`.

use pm_types::{AgentEvent, EventSink};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agents::AgentResponse;
use crate::i18n::Lang;
use crate::summary::CouncilSummary;

/// Status topic carried by every council event.
pub const TOPIC: &str = "council";

/// Payload key that carries the same event in the other language: `{ "lang": "en" | "tr", "payload": { ... } }`
/// (S2-174). Only events whose own texts differ between English and Turkish carry it. The server takes it out with
/// [`take_other_language`] and gives each window the payload in its own language.
pub const OTHER_LANGUAGE: &str = "otherLanguage";

/// Takes the other-language copy out of a council payload: `Some((payload_is_turkish, other_payload))`. The payload
/// is left as it would be without the copy. `None` when the event has the same text in both languages.
pub fn take_other_language(payload: &mut Value) -> Option<(bool, Value)> {
    let extra = payload.as_object_mut()?.remove(OTHER_LANGUAGE)?;
    let other_is_turkish = Lang::parse(extra.get("lang")?.as_str()?)?.is_tr();
    let other = extra.get("payload")?.clone();
    Some((!other_is_turkish, other))
}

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

    fn payload(&self, event: CouncilEvent) -> Option<Value> {
        serde_json::to_value(CouncilEnvelope { run_id: self.run_id.clone(), event }).ok()
    }

    /// An event with no text of its own (or text that is the same in both languages).
    pub fn emit(&self, event: CouncilEvent) {
        if let Some(payload) = self.payload(event) {
            self.sink.emit(AgentEvent::Status { topic: TOPIC.to_string(), payload });
        }
    }

    /// An event built in `lang` that also carries itself in the other language (see [`OTHER_LANGUAGE`]), so every
    /// window can show it in its own language.
    pub fn emit_in(&self, lang: Lang, make: impl Fn(Lang) -> CouncilEvent) {
        let Some(mut payload) = self.payload(make(lang)) else { return };
        let other_lang = lang.toggled();
        if let Some(other) = self.payload(make(other_lang)) {
            if other != payload {
                payload[OTHER_LANGUAGE] = json!({ "lang": other_lang, "payload": other });
            }
        }
        self.sink.emit(AgentEvent::Status { topic: TOPIC.to_string(), payload });
    }

    /// A narrative line in one language only (text that came from outside, such as a member's own output).
    pub fn message(&self, level: &str, text: impl Into<String>) {
        self.emit(CouncilEvent::Message { level: level.into(), text: text.into() });
    }

    /// A narrative line in `lang`, with its other-language copy.
    pub fn message_in(&self, level: &str, lang: Lang, text: impl Fn(Lang) -> String) {
        self.emit_in(lang, |l| CouncilEvent::Message { level: level.into(), text: text(l) });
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

    fn collect() -> (CouncilEvents, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
        let got = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let g = got.clone();
        let sink = EventSink::new(move |e| {
            if let AgentEvent::Status { payload, .. } = e {
                g.lock().unwrap().push(payload);
            }
        });
        (CouncilEvents::new(sink, "r1"), got)
    }

    /// S2-174: a text the council writes itself reaches each window in its own language.
    #[test]
    fn texts_carry_the_other_language_and_the_server_can_split_them() {
        let (ev, got) = collect();
        ev.message_in("info", Lang::Tr, |l| crate::i18n::t(l, "Tests", "Testler"));
        ev.message_in("info", Lang::En, |l| crate::i18n::t(l, "Tests", "Testler"));
        // same text in both languages: no copy
        ev.message_in("info", Lang::Tr, |_| "npm test".to_string());
        let mut all = got.lock().unwrap().clone();
        assert_eq!(all.len(), 3);

        assert_eq!(all[0]["text"], "Testler");
        let (payload_is_turkish, other) = take_other_language(&mut all[0]).expect("copy");
        assert!(payload_is_turkish);
        assert_eq!(other["text"], "Tests");
        assert_eq!(other["runId"], "r1");
        assert_eq!(other["kind"], "message");
        assert!(other.get(OTHER_LANGUAGE).is_none());
        // the payload is left as a plain one-language event
        assert!(all[0].get(OTHER_LANGUAGE).is_none());
        let back: CouncilEnvelope = serde_json::from_value(all[0].clone()).unwrap();
        assert_eq!(back.event, CouncilEvent::Message { level: "info".into(), text: "Testler".into() });

        assert_eq!(all[1]["text"], "Tests");
        let (payload_is_turkish, other) = take_other_language(&mut all[1]).expect("copy");
        assert!(!payload_is_turkish);
        assert_eq!(other["text"], "Testler");

        assert!(all[2].get(OTHER_LANGUAGE).is_none());
        assert!(take_other_language(&mut all[2]).is_none());
    }

    /// An older reader that knows nothing of the copy still reads the event.
    #[test]
    fn a_payload_with_the_copy_still_reads_as_an_envelope() {
        let (ev, got) = collect();
        ev.emit_in(Lang::En, |l| CouncilEvent::Finished { mode: "execute".into(), success: true, message: crate::i18n::t(l, "Done.", "Bitti."), status: "completed".into() });
        let p = got.lock().unwrap()[0].clone();
        assert!(p.get(OTHER_LANGUAGE).is_some());
        let env: CouncilEnvelope = serde_json::from_value(p).unwrap();
        assert_eq!(env.event, CouncilEvent::Finished { mode: "execute".into(), success: true, message: "Done.".into(), status: "completed".into() });
    }
}
