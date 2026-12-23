//! `history_manager.py`: session report (Markdown, plus a JSON twin for the UI).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::agents::agent_role;
use crate::i18n::{t, Lang};
use crate::orchestrator::CouncilTurn;
use crate::roles::RoleConfig;
use crate::summary::{is_ready, DEFAULT_MIN_STAGES};

/// Short title of a task: its first non-empty line, at most 80 characters.
pub fn task_title(prompt: &str) -> String {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if line.chars().count() > 80 {
        line.chars().take(79).collect::<String>() + "…"
    } else {
        line.to_string()
    }
}

/// How the last round of a session ended: `completed`, `failed` (not enough usable answers) or `cancelled`.
pub fn session_status(turns: &[CouncilTurn]) -> &'static str {
    let Some(last) = turns.last() else { return "failed" };
    if last.responses.iter().any(|r| r.cancelled) {
        "cancelled"
    } else if is_ready(&last.responses, DEFAULT_MIN_STAGES) {
        "completed"
    } else {
        "failed"
    }
}

/// Longest project part of a report file name, in bytes (file names are capped at 255 bytes; the timestamp, a
/// de-duplication suffix and the extension need the rest).
const MAX_SAFE_NAME_BYTES: usize = 200;

/// `safe_name` of the original: non alphanumeric characters (except `-` and `_`) become `_`. The name is NFC-normalised
/// first (a macOS folder name in decomposed form would otherwise turn `é` into `e_`) and capped in length.
pub fn safe_project_name(project_name: &str) -> String {
    let mut out = String::new();
    for c in project_name.nfc().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }) {
        if out.len() + c.len_utf8() > MAX_SAFE_NAME_BYTES {
            break;
        }
        out.push(c);
    }
    out
}

/// The name rule before NFC normalisation and the length cap: reports saved under it still match their project.
fn legacy_safe_project_name(project_name: &str) -> String {
    project_name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// A backtick fence longer than any backtick run in `text` (at least three), so a task line made of ``` cannot
/// close the block early and turn the rest of the task into report headings.
fn code_fence(text: &str) -> String {
    let (mut longest, mut run) = (0usize, 0usize);
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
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
        t(lang, "# Council Session Report", "# Konsey Oturum Raporu"),
        format!("- **{}:** {now}", t(lang, "Date", "Tarih")),
        format!("- **{}:** {project_name}", t(lang, "Project", "Proje")),
        format!("- **{}:** {}", t(lang, "Task", "Görev"), turns.first().map(|x| task_title(&x.user_prompt)).unwrap_or_default()),
        format!("- **{}:** `{project_path}`", t(lang, "Directory", "Dizin")),
        format!("- **{}:** {members}", t(lang, "Council Members", "Katılan Ajanlar")),
        String::new(),
        "---".into(),
        String::new(),
    ];
    for (i, turn) in turns.iter().enumerate() {
        let idx = i + 1;
        lines.push(t(lang, format!("## 👤 User Task (Round {idx})"), format!("## 👤 Kullanıcı Komutu (Tur {idx})")));
        let fence = code_fence(&turn.user_prompt);
        lines.push(format!("{fence}\n{}\n{fence}", turn.user_prompt));
        lines.push(String::new());
        for resp in &turn.responses {
            let role = match agent_role(&resp.agent_id, lang) {
                s if s.is_empty() => crate::roles::localized_role(&resp.role, lang),
                s => s,
            };
            lines.push(format!("### 🤖 {} ({})", resp.name, role));
            let err = resp.error.clone().unwrap_or_else(|| "None".into());
            if resp.cancelled {
                lines.push(format!("> ⏹ **{}**", t(lang, "Stopped before it finished", "Bitmeden durduruldu")));
            } else if resp.is_limited {
                lines.push(format!("> ⚠️ **{}:** {err}", t(lang, "Session Limit", "Oturum Limiti")));
            } else if !resp.usable() {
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
    save_session(history_dir, project_name, project_path, turns, lang, None).await
}

/// [`save_session_history`] that also keeps the roles the session used (so a saved session can be resumed as it was).
pub async fn save_session(history_dir: &Path, project_name: &str, project_path: &str, turns: &[CouncilTurn], lang: Lang, roles: Option<&RoleConfig>) -> std::io::Result<SavedHistory> {
    tokio::fs::create_dir_all(history_dir).await?;
    let now = chrono::Local::now();
    let timestamp = now.format("%Y-%m-%d_%H-%M-%S").to_string();
    let safe = safe_project_name(project_name);
    let stem = format!("{timestamp}_{safe}");
    // create_new: two sessions of one project saved in the same second never overwrite each other
    let mut md_path = history_dir.join(format!("{stem}.md"));
    let mut n = 1;
    let mut md_file = loop {
        match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&md_path).await {
            Ok(f) => break f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => {
                md_path = history_dir.join(format!("{stem}-{n}.md"));
                n += 1;
            }
            Err(e) => return Err(e),
        }
    };
    let json_path = md_path.with_extension("json");
    let report = render_report(project_name, project_path, turns, lang, &now.format("%Y-%m-%d %H:%M:%S").to_string());
    let title = turns.first().map(|t| task_title(&t.user_prompt)).unwrap_or_default();
    let plan = turns.last().map(|t| crate::engine::plan_from_responses(&t.responses, lang)).unwrap_or_default();
    let json = serde_json::json!({
        "project": project_name,
        "projectPath": project_path,
        "savedAt": now.to_rfc3339(),
        "lang": lang,
        "title": title,
        "status": session_status(turns),
        "rounds": turns.len(),
        "roles": roles,
        "plan": plan,
        "turns": turns,
    });
    {
        use tokio::io::AsyncWriteExt;
        md_file.write_all(report.as_bytes()).await?;
        md_file.flush().await?;
    }
    drop(md_file);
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
    /// Task of the first round (first line, at most 80 characters); empty when unknown (older reports).
    pub title: String,
    /// `completed` | `failed` | `cancelled`; empty when unknown (older reports).
    pub status: String,
    /// Number of rounds in the session (0 when unknown).
    pub rounds: usize,
}

/// The few fields of a saved session's JSON the list needs; the (possibly large) responses are skipped, not built.
#[derive(Deserialize)]
struct JsonHead {
    #[serde(default)]
    title: Option<serde_json::Value>,
    #[serde(default)]
    status: Option<serde_json::Value>,
    #[serde(default)]
    rounds: Option<serde_json::Value>,
    #[serde(default)]
    turns: Option<Vec<TurnHead>>,
}

#[derive(Deserialize)]
struct TurnHead {
    #[serde(default, rename = "userPrompt")]
    user_prompt: Option<serde_json::Value>,
}

/// List saved sessions (newest first), optionally only for `project`.
pub async fn list_history(history_dir: &Path, project: Option<&str>) -> Vec<HistoryEntry> {
    let dir = history_dir.to_path_buf();
    let want: Option<Vec<String>> = project.map(|p| vec![safe_project_name(p), legacy_safe_project_name(p)]);
    tokio::task::spawn_blocking(move || {
        // (entry, de-duplication number: "-2" was saved after "-1", which was saved after the plain name)
        let mut out: Vec<(HistoryEntry, u32)> = vec![];
        let Ok(rd) = std::fs::read_dir(&dir) else { return vec![] };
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
            let mut dup = 0u32;
            // strip the de-duplication suffix "-N" we may have added
            if let Some((base, suffix)) = proj.rsplit_once('-') {
                if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) && p.with_file_name(format!("{timestamp}_{base}.md")).exists() {
                    dup = suffix.parse().unwrap_or(0);
                    proj = base.to_string();
                }
            }
            if let Some(w) = &want {
                if !w.contains(&proj) {
                    continue;
                }
            }
            let json = p.with_extension("json");
            out.push((HistoryEntry {
                title: String::new(),
                status: String::new(),
                rounds: 0,
                file_name: p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
                size_bytes: e.metadata().map(|m| m.len()).unwrap_or(0),
                json_path: json.exists().then_some(json),
                path: p,
                project: proj,
                timestamp,
            }, dup));
        }
        out.sort_by(|(a, an), (b, bn)| b.timestamp.cmp(&a.timestamp).then(bn.cmp(an)).then_with(|| b.file_name.cmp(&a.file_name)));
        let mut out: Vec<HistoryEntry> = out.into_iter().map(|(e, _)| e).collect();
        // Title / status / rounds of the newest 300 sessions (after sorting, so the newest are never left blank).
        for entry in out.iter_mut().take(300) {
            let Some(json) = &entry.json_path else { continue };
            let Ok(bytes) = std::fs::read(json) else { continue };
            let Ok(v) = serde_json::from_slice::<JsonHead>(&bytes) else { continue };
            let first_prompt = v.turns.as_ref().and_then(|t| t.first()).and_then(|t| t.user_prompt.as_ref()).and_then(|p| p.as_str()).unwrap_or("");
            entry.title = v.title.as_ref().and_then(|t| t.as_str()).map(str::to_string).filter(|s| !s.is_empty()).unwrap_or_else(|| task_title(first_prompt));
            entry.status = v.status.as_ref().and_then(|s| s.as_str()).unwrap_or("").to_string();
            entry.rounds = v.rounds.as_ref().and_then(|r| r.as_u64()).map(|n| n as usize).or_else(|| v.turns.as_ref().map(Vec::len)).unwrap_or(0);
        }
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
        AgentResponse { agent_id: id.into(), name: name.into(), role: "Custom Role".into(), success: ok, content: "BODY".into(), execution_time_secs: 1.0, error: Some("ERR".into()), is_limited: lim, cancelled: false, denied: false }
    }

    #[test]
    fn report_content() {
        let turns = vec![CouncilTurn { user_prompt: "do it".into(), responses: vec![resp("claude", "Claude Code", true, false), resp("codex", "OpenAI Codex", false, false), resp("model:a/b", "a/b", false, true)] }];
        let r = render_report("My Proj", "/x", &turns, Lang::En, "2026-01-01 10:00:00");
        assert!(r.starts_with("# Council Session Report\n- **Date:** 2026-01-01 10:00:00"));
        assert!(!r.contains("AgentCouncil") && r.contains("- **Task:** do it"));
        assert!(r.contains("## 👤 User Task (Round 1)\n```\ndo it\n```"), "{r}");
        // a task with its own fences gets a longer one: the task stays one block
        assert_eq!(code_fence("a\n```\n# x\n```"), "````");
        assert_eq!(code_fence("no ticks"), "```");
        assert_eq!(code_fence("``````"), "```````");
        assert!(r.contains("### 🤖 Claude Code (Architect & System Analyst)\nBODY"));
        assert!(r.contains("> ❌ **Error:** ERR"));
        assert!(r.contains("### 🤖 a/b (Custom Role)\n> ⚠️ **Session Limit:** ERR"));
        let tr = render_report("P", "/x", &turns, Lang::Tr, "n");
        assert!(tr.contains("Kullanıcı Komutu (Tur 1)") && tr.contains("**Hata:**"));
        assert!(!tr.contains("AgentCouncil") && tr.starts_with("# Konsey Oturum Raporu"));
    }

    #[tokio::test]
    async fn entries_carry_title_status_and_cancelled_runs_are_not_errors() {
        let d = tempfile::tempdir().unwrap();
        let mut stopped = resp("claude", "Claude Code", false, false);
        stopped.cancelled = true;
        stopped.error = Some("Cancelled.".into());
        let turns = vec![CouncilTurn { user_prompt: "\n  Add a login page\nwith details".into(), responses: vec![resp("model:a/b", "a/b", true, false), stopped] }];
        assert_eq!(session_status(&turns), "cancelled");
        let md = render_report("P", "/x", &turns, Lang::En, "n");
        assert!(md.contains("Stopped before it finished") && !md.contains("**Error:**"), "{md}");
        save_session(d.path(), "p", "/x", &turns, Lang::En, Some(&RoleConfig::default())).await.unwrap();
        let ok = vec![CouncilTurn { user_prompt: "t".into(), responses: vec![resp("claude", "Claude Code", true, false), resp("codex", "OpenAI Codex", true, false)] }];
        assert_eq!(session_status(&ok), "completed");
        let bad = vec![CouncilTurn { user_prompt: "t".into(), responses: vec![resp("claude", "Claude Code", false, false)] }];
        assert_eq!(session_status(&bad), "failed");
        let list = list_history(d.path(), None).await;
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].title.as_str(), list[0].status.as_str(), list[0].rounds), ("Add a login page", "cancelled", 1));
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(list[0].json_path.as_ref().unwrap()).unwrap()).unwrap();
        assert_eq!(json["roles"]["coder"], "codex");
        assert!(json["plan"].as_str().unwrap().contains("BODY"));
        assert_eq!(task_title(&"x".repeat(200)).chars().count(), 80);
    }

    #[tokio::test]
    async fn the_newest_sessions_always_carry_their_title() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..305 {
            let stem = format!("2026-01-01_00-{:02}-{:02}_p", i / 60, i % 60);
            std::fs::write(d.path().join(format!("{stem}.md")), "x").unwrap();
            std::fs::write(d.path().join(format!("{stem}.json")), format!(r#"{{"title":"task {i}","status":"completed","rounds":1}}"#)).unwrap();
        }
        let list = list_history(d.path(), None).await;
        assert_eq!(list.len(), 305);
        assert_eq!(list[0].title, "task 304");
        assert!(list[..300].iter().all(|e| !e.title.is_empty()));
    }

    #[tokio::test]
    async fn decomposed_long_and_same_second_names() {
        let d = tempfile::tempdir().unwrap();
        let turns = |p: &str| vec![CouncilTurn { user_prompt: p.into(), responses: vec![resp("claude", "Claude Code", true, false)] }];
        // macOS hands folder names over decomposed: "Café" must still be one project, saved as "Café"
        let nfd = "Cafe\u{301}";
        assert_eq!(safe_project_name(nfd), "Café");
        let a = save_session_history(d.path(), nfd, "/x", &turns("first"), Lang::En).await.unwrap();
        let b = save_session_history(d.path(), "Café", "/x", &turns("second"), Lang::En).await.unwrap();
        assert_ne!(a.markdown_path, b.markdown_path);
        let list = list_history(d.path(), Some(nfd)).await;
        assert_eq!(list.len(), 2);
        // a report saved under the old rule ("e" + "_" for the accent) still belongs to the project
        std::fs::write(d.path().join("2020-01-01_00-00-00_Cafe_.md"), "x").unwrap();
        assert_eq!(list_history(d.path(), Some(nfd)).await.len(), 3);
        // when both were saved in the same second, the later one ("-1") is listed first
        if list[0].timestamp == list[1].timestamp {
            assert_eq!(list[0].title, "second", "{list:?}");
        }
        // a very long (multi-byte) project name still makes a valid file name
        let long = "ş".repeat(300);
        let s = save_session_history(d.path(), &long, "/x", &turns("t"), Lang::En).await.unwrap();
        assert!(s.markdown_path.file_name().unwrap().len() <= 255 && s.json_path.exists());
        assert_eq!(list_history(d.path(), Some(&long)).await.len(), 1);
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
