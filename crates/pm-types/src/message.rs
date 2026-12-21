use serde::{Deserialize, Serialize};

use crate::model::ModelRef;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ContentPart {
    Text {
        text: String,
    },
    /// Inline image (base64, no data: prefix).
    Image {
        media_type: String,
        data_base64: String,
    },
    /// File attached by the user (path is informational; text is the content
    /// that was injected into context).
    File {
        path: String,
        text: String,
    },
    Thinking {
        text: String,
        /// Provider signature (Anthropic) that must be echoed back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: serde_json::Value,
    },
    ToolResult {
        call_id: String,
        /// Tool name (some providers, e.g. Gemini, need it on the result).
        #[serde(default)]
        name: String,
        content: String,
        is_error: bool,
    },
}

impl ContentPart {
    pub fn text(t: impl Into<String>) -> Self {
        Self::Text { text: t.into() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub role: Role,
    pub parts: Vec<ContentPart>,
    /// Which model produced it (assistant messages).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    /// Name of the agent profile that produced it, if any (multi-agent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub created_at: i64,
}

impl Message {
    pub fn new(role: Role, parts: Vec<ContentPart>) -> Self {
        Self { id: crate::new_id(), role, parts, model: None, agent: None, created_at: crate::now_ms() }
    }
    pub fn user_text(t: impl Into<String>) -> Self {
        Self::new(Role::User, vec![ContentPart::text(t)])
    }
    pub fn assistant_text(t: impl Into<String>) -> Self {
        Self::new(Role::Assistant, vec![ContentPart::text(t)])
    }
    /// Concatenated text parts.
    pub fn text(&self) -> String {
        self.parts
            .iter()
            .filter_map(|p| match p {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("")
    }
    pub fn tool_calls(&self) -> Vec<(&str, &str, &serde_json::Value)> {
        self.parts
            .iter()
            .filter_map(|p| match p {
                ContentPart::ToolCall { id, name, arguments } => Some((id.as_str(), name.as_str(), arguments)),
                _ => None,
            })
            .collect()
    }
}
