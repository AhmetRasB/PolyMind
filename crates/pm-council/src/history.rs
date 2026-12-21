//! `history_manager.py`: session report (Markdown, plus a JSON twin for the UI).

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::agents::agent_role;
use crate::i18n::{t, Lang};
use crate::orchestrator::CouncilTurn;

/// `safe_name` of the original: non alphanumeric characters (except `-` and `_`) become `_`.
pub fn safe_project_name(project_name: &str) -> String {
    project_name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// Markdown report content (`save_session_history` body).
pub fn render_report(project_name: &str, project_path: &str, turns: &[CouncilTurn], lang: Lang, now: &str) -> String {
    let mut names: Vec<String> = vec![];
    for turn in turns {
        for r in &turn.responses {
            if !names.contains(&r.name) {
                names.push(r.name.clone());
            }
        }
    }
    let members = if names.is_empty() { "Claude Code, OpenAI Codex, Cursor Agent, xAI Grok, Google Antigravity (Agy)".to_string() } else { names.join(", ") };
    let mut lines: Vec<String> = vec![
        t(lang, "# AgentCouncil Session Report", "# Ajan Sohbeti (AgentCouncil) Oturum Raporu"),
        format!("- **{}:** {now}", t(lang, "Date", "Tarih")),
        format!("- **{}:** {project_name}", t(lang, "Project", "Proje")),
        format!("- **{}:** `{project_path}`", t(lang, "Directory", "Dizin")),
        format!("- **{}:** {members}", t(lang, "Council Members", "Katılan Ajanlar")),
        String::new(),
        "---".into(),
        String::new(),
    ];
    for (i, turn) in turns.iter().enumerate() {
        let idx = i + 1;
        lines.push(t(lang, format!("## 👤 User Task (Round {idx})"), format!("## 👤 Kullanıcı Komutu (Tur {idx})")));
        lines.push(format!("```text\n{}\n```", turn.user_prompt));
        lines.push(String::new());
        for resp in &turn.responses {
            let role = match agent_role(&resp.agent_id, lang) {
                s if s.is_empty() => resp.role.clone(),
                s => s,
            };
            lines.push(format!("### 🤖 {} ({})", resp.name, role));
            let err = resp.error.clone().unwrap_or_else(|| "None".into());
            if resp.is_limited {
                lines.push(format!("> ⚠️ **{}:** {err}", t(lang, "Session Limit", "Oturum Limiti")));
            } else if !resp.success {
                lines.push(format!("> ❌ **{}:** {err}", t(lang, "Error", "Hata")));
            } else {
                lines.push(resp.content.clone());
            }
            lines.push(String::new());
        }
        lines.push("---".into());
        lines.push(String::new());
    }
    lines.join("\n")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedHistory {
    pub markdown_path: PathBuf,
    pub json_path: PathBuf,
}

/// Save the council session as `<history_dir>/<timestamp>_<project>.md` (+ `.json`).
pub async fn save_session_history(history_dir: &Path, project_name: &str, project_path: &str, turns: &[CouncilTurn], lang: Lang) -> std::io::Result<SavedHistory> {
    tokio::fs::create_dir_all(history_dir).await?;
    let now = chrono::Local::now();
    let timestamp = now.format("%Y-%m-%d_%H-%M-%S").to_string();
    let safe = safe_project_name(project_name);
    let stem = format!("{timestamp}_{safe}");
    let mut md_path = history_dir.join(format!("{stem}.md"));
    let mut n = 1;
    while tokio::fs::try_exists(&md_path).await.unwrap_or(false) {
        md_path = history_dir.join(format!("{stem}-{n}.md"));
        n += 1;
    }
    let json_path = md_path.with_extension("json");
    let report = render_report(project_name, project_path, turns, lang, &now.format("%Y-%m-%d %H:%M:%S").to_string());
    let json = serde_json::json!({
        "project": project_name,
        "projectPath": project_path,
        "savedAt": now.to_rfc3339(),
        "lang": lang,
        "turns": turns,
    });
    tokio::fs::write(&md_path, report).await?;
    tokio::fs::write(&json_path, serde_json::to_vec_pretty(&json).unwrap_or_default()).await?;
    Ok(SavedHistory { markdown_path: md_path, json_path })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub file_name: String,
    pub path: PathBuf,
    pub json_path: Option<PathBuf>,
    /// Sanitised project name from the file name.
    pub project: String,
    /// `YYYY-MM-DD_HH-MM-SS`
    pub timestamp: String,
    pub size_bytes: u64,
}

/// List saved sessions (newest first), optionally only for `project`.
pub async fn list_history(history_dir: &Path, project: Option<&str>) -> Vec<HistoryEntry> {
    let dir = history_dir.to_path_buf();
    let want = project.map(safe_project_name);
    tokio::task::spawn_blocking(move || {
        let mut out = vec![];
        let Ok(rd) = std::fs::read_dir(&dir) else { return out };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("md") {
                continue;
            }
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
            let chars: Vec<char> = stem.chars().collect();
            if chars.len() < 20 || chars[19] != '_' {
                continue;
            }
            let timestamp: String = chars[..19].iter().collect();
            let mut proj: String = chars[20..].iter().collect();
            // strip the de-duplication suffix "-N" we may have added
            if let Some((base, suffix)) = proj.rsplit_once('-') {
                if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) && p.with_file_name(format!("{timestamp}_{base}.md")).exists() {
                    proj = base.to_string();
                }
            }
            if let Some(w) = &want {
                if &proj != w {
                    continue;
                }
            }
            let json = p.with_extension("json");
            out.push(HistoryEntry {
                file_name: p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
                size_bytes: e.metadata().map(|m| m.len()).unwrap_or(0),
                json_path: json.exists().then_some(json),
                path: p,
                project: proj,
                timestamp,
            });
        }
        out.sort_by(|a, b| b.file_name.cmp(&a.file_name));
        out
    })
    .await
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentResponse;

    fn resp(id: &str, name: &str, ok: bool, lim: bool) -> AgentResponse {
        AgentResponse { agent_id: id.into(), name: name.into(), role: "Custom Role".into(), success: ok, content: "BODY".into(), execution_time_secs: 1.0, error: Some("ERR".into()), is_limited: lim }
    }

    #[test]
    fn report_content() {
        let turns = vec![CouncilTurn { user_prompt: "do it".into(), responses: vec![resp("claude", "Claude Code", true, false), resp("codex", "OpenAI Codex", false, false), resp("model:a/b", "a/b", false, true)] }];
        let r = render_report("My Proj", "/x", &turns, Lang::En, "2026-01-01 10:00:00");
        assert!(r.starts_with("# AgentCouncil Session Report\n- **Date:** 2026-01-01 10:00:00"));
        assert!(r.contains("## 👤 User Task (Round 1)\n```text\ndo it\n```"));
        assert!(r.contains("### 🤖 Claude Code (Architect & System Analyst)\nBODY"));
        assert!(r.contains("> ❌ **Error:** ERR"));
        assert!(r.contains("### 🤖 a/b (Custom Role)\n> ⚠️ **Session Limit:** ERR"));
        let tr = render_report("P", "/x", &turns, Lang::Tr, "n");
        assert!(tr.contains("Kullanıcı Komutu (Tur 1)") && tr.contains("**Hata:**"));
    }

    #[tokio::test]
    async fn save_and_list() {
        let d = tempfile::tempdir().unwrap();
        let turns = vec![CouncilTurn { user_prompt: "p".into(), responses: vec![resp("claude", "Claude Code", true, false)] }];
        let s = save_session_history(d.path(), "my proj/é", "/x", &turns, Lang::En).await.unwrap();
        assert!(s.markdown_path.exists() && s.json_path.exists());
        let s2 = save_session_history(d.path(), "my proj/é", "/x", &turns, Lang::En).await.unwrap();
        assert_ne!(s.markdown_path, s2.markdown_path);
        let all = list_history(d.path(), None).await;
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].project, "my_proj_é");
        assert_eq!(list_history(d.path(), Some("my proj/é")).await.len(), 2);
        assert!(list_history(d.path(), Some("other")).await.is_empty());
    }
}
