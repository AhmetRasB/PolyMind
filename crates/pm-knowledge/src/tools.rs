//! `Tool` implementations: remember, forget, recall, search_knowledge.

use std::path::Path;
use std::sync::Arc;

use pm_types::{RiskLevel, Tool, ToolContext, ToolOutput, ToolSpec};
use serde_json::{json, Value};

use crate::store::KnowledgeStore;
use crate::text::truncate_chars;
use crate::types::SearchOptions;

/// What the tools are scoped to.
#[derive(Debug, Clone, Default)]
pub struct KnowledgeScope {
    /// Project id used for project-scoped memories. When `None`, the session `cwd` string is used,
    /// so pass the same value to `memory_context` as the tools use (see README).
    pub project_id: Option<String>,
    /// Collections `search_knowledge` may search by default (ids or names); empty = all.
    pub collections: Vec<String>,
}

/// The four tools, ready to push into a `ToolRegistry` (`StaticTools(knowledge_tools(..))`).
pub fn knowledge_tools(store: Arc<KnowledgeStore>, scope: KnowledgeScope) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(Remember { store: store.clone(), scope: scope.clone() }),
        Arc::new(Forget { store: store.clone(), scope: scope.clone() }),
        Arc::new(Recall { store: store.clone(), scope: scope.clone() }),
        Arc::new(SearchKnowledge { store, scope }),
    ]
}

fn project_key(scope: &KnowledgeScope, ctx: &ToolContext) -> String {
    scope.project_id.clone().unwrap_or_else(|| ctx.cwd.to_string_lossy().to_string())
}

fn str_arg<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str()).map(|s| s.trim()).filter(|s| !s.is_empty())
}

struct Remember {
    store: Arc<KnowledgeStore>,
    scope: KnowledgeScope,
}

#[async_trait::async_trait]
impl Tool for Remember {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "remember".into(),
            description: "Save a durable fact the user wants remembered across conversations (preferences, conventions, decisions). Use scope `personal` for facts about the user, `project` for facts about the current project. Keep it to one short, self-contained sentence. Only call when the user asks to remember something or states a lasting preference.".into(),
            input_schema: json!({"type":"object","properties":{
                "content":{"type":"string","description":"The fact, one concise sentence."},
                "scope":{"type":"string","enum":["personal","project"],"description":"Default personal."},
                "tags":{"type":"array","items":{"type":"string"}}
            },"required":["content"]}),
        }
    }
    fn risk(&self, _i: &Value, _cwd: &Path) -> RiskLevel {
        RiskLevel::Write
    }
    fn summarize(&self, i: &Value) -> String {
        format!("Remember: {}", truncate_chars(str_arg(i, "content").unwrap_or(""), 100))
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(content) = str_arg(&input, "content") else { return ToolOutput::err("`content` is required") };
        let project = str_arg(&input, "scope") == Some("project");
        let tags: Vec<String> = input
            .get("tags")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();
        let pid = project.then(|| project_key(&self.scope, ctx));
        match self.store.remember(pid.as_deref(), content, &tags).await {
            Ok(m) => ToolOutput::ok(format!(
                "Saved {} memory [id:{}]: {}",
                if project { "project" } else { "personal" },
                m.id.chars().take(8).collect::<String>(),
                m.content
            ))
            .with_meta(json!({"memory": m})),
            Err(e) => ToolOutput::err(e.to_string()),
        }
    }
}

struct Forget {
    store: Arc<KnowledgeStore>,
    scope: KnowledgeScope,
}

#[async_trait::async_trait]
impl Tool for Forget {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "forget".into(),
            description: "Delete a saved memory. Pass `id` (from recall / the memory block, e.g. `a1b2c3d4`), or `query` to delete the single best-matching memory (if several match, they are listed and nothing is deleted).".into(),
            input_schema: json!({"type":"object","properties":{
                "id":{"type":"string"},
                "query":{"type":"string"}
            }}),
        }
    }
    fn risk(&self, _i: &Value, _cwd: &Path) -> RiskLevel {
        RiskLevel::Write
    }
    fn summarize(&self, i: &Value) -> String {
        format!("Forget memory {}", str_arg(i, "id").or(str_arg(i, "query")).unwrap_or("?"))
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let pid = project_key(&self.scope, ctx);
        if let Some(id) = str_arg(&input, "id") {
            // Resolve only among memories this conversation can see (personal + this project),
            // so a short id prefix can never delete another project's memory.
            let prefix = id.trim_start_matches("id:").trim().to_ascii_lowercase();
            let visible = match self.store.list_memories(Some(&pid), true).await {
                Ok(m) => m,
                Err(e) => return ToolOutput::err(e.to_string()),
            };
            let matches: Vec<_> = visible.iter().filter(|m| !prefix.is_empty() && m.id.starts_with(prefix.as_str())).collect();
            return match matches.as_slice() {
                [] => ToolOutput::err(format!("No memory with id `{id}`.")),
                [m] => match self.store.forget(&m.id).await {
                    Ok(true) => ToolOutput::ok(format!("Forgot memory {id}.")),
                    Ok(false) => ToolOutput::err(format!("No memory with id `{id}`.")),
                    Err(e) => ToolOutput::err(e.to_string()),
                },
                _ => ToolOutput::err(format!("Memory id prefix `{id}` is ambiguous; use more characters.")),
            };
        }
        let Some(q) = str_arg(&input, "query") else { return ToolOutput::err("give `id` or `query`") };
        let hits = match self.store.search_memories(Some(&pid), q, 5).await {
            Ok(h) => h,
            Err(e) => return ToolOutput::err(e.to_string()),
        };
        match hits.len() {
            0 => ToolOutput::err(format!("No memory matches `{q}`.")),
            1 => match self.store.forget(&hits[0].id).await {
                Ok(_) => ToolOutput::ok(format!("Forgot: {}", hits[0].content)),
                Err(e) => ToolOutput::err(e.to_string()),
            },
            _ => {
                let list: Vec<String> =
                    hits.iter().map(|m| format!("- [id:{}] {}", m.id.chars().take(8).collect::<String>(), m.content)).collect();
                ToolOutput::err(format!("Several memories match; call forget again with an `id`:\n{}", list.join("\n")))
            }
        }
    }
}

struct Recall {
    store: Arc<KnowledgeStore>,
    scope: KnowledgeScope,
}

#[async_trait::async_trait]
impl Tool for Recall {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "recall".into(),
            description: "Search saved memories (personal + current project). Without `query`, lists the most recent ones.".into(),
            input_schema: json!({"type":"object","properties":{
                "query":{"type":"string"},
                "scope":{"type":"string","enum":["all","personal","project"]},
                "limit":{"type":"integer","minimum":1,"maximum":50}
            }}),
        }
    }
    fn risk(&self, _i: &Value, _cwd: &Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }
    fn summarize(&self, i: &Value) -> String {
        format!("Recall {}", str_arg(i, "query").unwrap_or("recent memories"))
    }
    async fn call(&self, input: Value, ctx: &ToolContext) -> ToolOutput {
        let limit = input.get("limit").and_then(|l| l.as_u64()).unwrap_or(10).clamp(1, 50) as usize;
        let scope = str_arg(&input, "scope").unwrap_or("all");
        let pid = project_key(&self.scope, ctx);
        let res = match str_arg(&input, "query") {
            Some(q) => self.store.search_memories(Some(&pid), q, 50).await,
            None => self.store.list_active_memories(Some(&pid), true).await,
        };
        let mems = match res {
            Ok(m) => m,
            Err(e) => return ToolOutput::err(e.to_string()),
        };
        let mems: Vec<_> = mems
            .into_iter()
            .filter(|m| match scope {
                "personal" => m.project_id.is_none(),
                "project" => m.project_id.is_some(),
                _ => true,
            })
            .take(limit)
            .collect();
        if mems.is_empty() {
            return ToolOutput::ok("No memories found.");
        }
        let lines: Vec<String> = mems
            .iter()
            .map(|m| {
                format!(
                    "- [id:{}] ({}) {}",
                    m.id.chars().take(8).collect::<String>(),
                    if m.project_id.is_some() { "project" } else { "personal" },
                    m.content
                )
            })
            .collect();
        ToolOutput::ok(lines.join("\n")).with_meta(json!({"memories": mems}))
    }
}

struct SearchKnowledge {
    store: Arc<KnowledgeStore>,
    scope: KnowledgeScope,
}

#[async_trait::async_trait]
impl Tool for SearchKnowledge {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "search_knowledge".into(),
            description: "Search the user's knowledge library (indexed documents) and return cited excerpts labelled [K1], [K2]... Cite the label when you use an excerpt. Search in the document's language and with distinctive terms; try again with other terms if nothing relevant comes back.".into(),
            input_schema: json!({"type":"object","properties":{
                "query":{"type":"string"},
                "collections":{"type":"array","items":{"type":"string"},"description":"Collection names; omit to search all."},
                "limit":{"type":"integer","minimum":1,"maximum":12}
            },"required":["query"]}),
        }
    }
    fn risk(&self, _i: &Value, _cwd: &Path) -> RiskLevel {
        RiskLevel::ReadOnly
    }
    fn summarize(&self, i: &Value) -> String {
        format!("Search knowledge: {}", truncate_chars(str_arg(i, "query").unwrap_or(""), 80))
    }
    async fn call(&self, input: Value, _ctx: &ToolContext) -> ToolOutput {
        let Some(q) = str_arg(&input, "query") else { return ToolOutput::err("`query` is required") };
        let mut collections: Vec<String> = input
            .get("collections")
            .and_then(|c| c.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();
        if collections.is_empty() {
            collections = self.scope.collections.clone();
        }
        let limit = input.get("limit").and_then(|l| l.as_u64()).unwrap_or(6).clamp(1, 12) as usize;
        let opts = SearchOptions { collections, limit, per_document: 3 };
        let hits = match self.store.search(q, &opts).await {
            Ok(h) => h,
            Err(e) => return ToolOutput::err(e.to_string()),
        };
        if hits.is_empty() {
            return ToolOutput::ok(format!("No knowledge excerpts found for `{q}`. Try different terms."));
        }
        let mut out = String::new();
        let mut shown = 0;
        for h in &hits {
            out.push_str(&format!(
                "[{}] {} — {}\n{}\n\n",
                h.label,
                h.collection,
                h.location(),
                truncate_chars(&h.text, 1800)
            ));
            shown += 1;
            if out.len() > 14_000 {
                break;
            }
        }
        // Only the excerpts the model actually saw, so the sources shown in the UI match its [K] labels.
        ToolOutput::ok(out.trim_end().to_string()).with_meta(json!({"hits": &hits[..shown]}))
    }
}
