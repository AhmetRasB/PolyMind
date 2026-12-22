//! todo_write / screenshot.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use pm_types::{AgentEvent, RiskLevel, Tool, ToolContext, ToolOutput, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::util::*;

/// Latest todo list per session, with a write counter so the least recently updated sessions can be dropped.
/// Session id -> (write counter at the last update, todo list).
type TodoMap = HashMap<String, (u64, Vec<Todo>)>;

#[derive(Clone, Default)]
pub struct TodoStore(Arc<Mutex<(u64, TodoMap)>>);

/// Sessions whose todo list is kept in memory; the least recently updated ones are forgotten first.
const MAX_TODO_SESSIONS: usize = 256;

impl TodoStore {
    fn put(&self, session: &str, todos: Vec<Todo>) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (seq, map) = &mut *g;
        *seq += 1;
        map.insert(session.to_string(), (*seq, todos));
        while map.len() > MAX_TODO_SESSIONS {
            let Some(oldest) = map.iter().min_by_key(|(_, (n, _))| *n).map(|(k, _)| k.clone()) else { break };
            map.remove(&oldest);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Todo {
    pub content: String,
    pub status: TodoStatus,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

pub struct TodoWrite {
    pub store: TodoStore,
}

#[derive(Deserialize)]
struct TodoInput {
    todos: Vec<Todo>,
}

#[async_trait::async_trait]
impl Tool for TodoWrite {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "todo_write".into(),
            description: "Create and update a structured task list for the current session. Use it for multi-step tasks (3+ steps) to plan work \
                and show progress to the user. Each call REPLACES the whole list: send every todo with its current status \
                (pending, in_progress, completed). Keep exactly one item in_progress at a time and mark items completed as soon as they are done."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "todos": {
                        "type": "array",
                        "description": "The complete todo list.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "content": {"type": "string", "description": "Imperative description of the task."},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "completed"]}
                            },
                            "required": ["content", "status"]
                        }
                    }
                },
                "required": ["todos"]
            }),
        }
    }
    fn risk(&self, _input: &serde_json::Value, _cwd: &std::path::Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }
    fn summarize(&self, input: &serde_json::Value) -> String {
        format!("Update todo list ({} items)", input.get("todos").and_then(|t| t.as_array()).map(|a| a.len()).unwrap_or(0))
    }
    async fn call(&self, input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "todo_write") {
            return e;
        }
        let inp: TodoInput = match parse_input(&input) {
            Ok(i) => i,
            Err(e) => return e,
        };
        self.store.put(&ctx.session_id, inp.todos.clone());
        ctx.events.emit(AgentEvent::Status {
            topic: "todos".into(),
            payload: json!({"sessionId": ctx.session_id, "todos": inp.todos}),
        });
        let done = inp.todos.iter().filter(|t| t.status == TodoStatus::Completed).count();
        ToolOutput::ok(format!("Todo list updated ({done}/{} completed).", inp.todos.len())).with_meta(json!({"todos": inp.todos}))
    }
}

// ---------------------------------------------------------------- screenshot

pub struct Screenshot;

#[async_trait::async_trait]
impl Tool for Screenshot {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "screenshot".into(),
            description: "Capture a screenshot of the user's primary screen and return it as an image. Use it to see what the user sees \
                (e.g. a running app or an error dialog)."
                .into(),
            input_schema: json!({"type": "object", "properties": {}}),
        }
    }
    fn risk(&self, _input: &serde_json::Value, _cwd: &std::path::Path) -> RiskLevel {
        // Whole-screen capture sent to the model provider: always its own prompt (never auto-approved by `read_all`),
        // refused in Plan mode (risk above ReadExternal) and in headless runs.
        RiskLevel::Browser
    }
    fn summarize(&self, _input: &serde_json::Value) -> String {
        "Take a screenshot of the primary screen".into()
    }
    async fn call(&self, _input: serde_json::Value, ctx: &ToolContext) -> ToolOutput {
        if let Some(e) = preflight(ctx, "screenshot") {
            return e;
        }
        capture().await
    }
}

#[cfg(feature = "screenshot")]
async fn capture() -> ToolOutput {
    use base64::Engine as _;
    let r = tokio::task::spawn_blocking(|| -> Result<(String, Vec<u8>, u32, u32), String> {
        let monitors = xcap::Monitor::all().map_err(|e| format!("Cannot enumerate screens: {e}"))?;
        let mon = monitors
            .iter()
            .find(|m| m.is_primary().unwrap_or(false))
            .or_else(|| monitors.first())
            .ok_or_else(|| "No screen found".to_string())?;
        let img = mon.capture_image().map_err(|e| format!("Screen capture failed: {e}"))?;
        let path = std::env::temp_dir().join(format!("polymind-shot-{}.png", uuid::Uuid::new_v4().simple()));
        img.save(&path).map_err(|e| format!("Cannot save screenshot: {e}"))?;
        let bytes = std::fs::read(&path).map_err(|e| e.to_string());
        let _ = std::fs::remove_file(&path); // do not leave screen captures in %TEMP%
        let bytes = bytes?;
        Ok((path.to_string_lossy().into_owned(), bytes, img.width(), img.height()))
    })
    .await;
    match r {
        Ok(Ok((_path, bytes, w, h))) => ToolOutput::ok(format!("Screenshot captured ({w}x{h}), (not kept on disk)."))
            .with_meta(json!({"image_base64": base64::engine::general_purpose::STANDARD.encode(&bytes), "media_type": "image/png"})),
        Ok(Err(e)) => ToolOutput::err(e),
        Err(e) => ToolOutput::err(format!("screenshot failed: {e}")),
    }
}

#[cfg(not(feature = "screenshot"))]
async fn capture() -> ToolOutput {
    ToolOutput::err("Screenshots are not available in this build (compiled without the `screenshot` feature).")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_store_is_bounded_and_keeps_recent_sessions() {
        let st = TodoStore::default();
        let t = vec![Todo { content: "a".into(), status: TodoStatus::Pending }];
        st.put("keep", t.clone());
        for i in 0..(MAX_TODO_SESSIONS * 2) {
            st.put(&format!("s{i}"), t.clone());
            if i % 10 == 0 {
                st.put("keep", t.clone()); // recently updated: survives
            }
        }
        let g = st.0.lock().unwrap();
        assert_eq!(g.1.len(), MAX_TODO_SESSIONS);
        assert!(g.1.contains_key("keep"));
        assert!(g.1.contains_key(&format!("s{}", MAX_TODO_SESSIONS * 2 - 1)));
        assert!(!g.1.contains_key("s0"));
    }
}
