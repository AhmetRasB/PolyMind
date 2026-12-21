use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use pm_types::{new_id, now_ms, Project, Store};
use serde::Serialize;

use super::{s, CmdResult, St};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

#[tauri::command]
pub async fn list_projects(state: St<'_>) -> CmdResult<Vec<Project>> {
    state.store.list_projects().await.map_err(s)
}

/// Strip the Windows verbatim prefix so paths stay readable and comparable.
fn clean_path(p: PathBuf) -> PathBuf {
    let text = p.to_string_lossy().to_string();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    p
}

#[tauri::command]
pub async fn add_project(state: St<'_>, path: String) -> CmdResult<Project> {
    let canon = tokio::task::spawn_blocking(move || std::fs::canonicalize(&path).map(clean_path))
        .await
        .map_err(s)?
        .map_err(|e| format!("cannot open folder: {e}"))?;
    if !canon.is_dir() {
        return Err(format!("not a folder: {}", canon.display()));
    }
    let existing = state.store.list_projects().await.map_err(s)?;
    let same = |a: &Path, b: &Path| {
        if cfg!(windows) {
            a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
        } else {
            a == b
        }
    };
    if let Some(mut p) = existing.into_iter().find(|p| same(&p.path, &canon)) {
        p.last_opened_at = Some(now_ms());
        state.store.upsert_project(&p).await.map_err(s)?;
        return Ok(p);
    }
    let name = canon
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| canon.display().to_string());
    let now = now_ms();
    let p = Project { id: new_id(), name, path: canon, created_at: now, last_opened_at: Some(now) };
    state.store.upsert_project(&p).await.map_err(s)?;
    Ok(p)
}

#[tauri::command]
pub async fn remove_project(state: St<'_>, id: String) -> CmdResult<()> {
    state.store.delete_project(&id).await.map_err(s)
}

const MAX_RESULTS: usize = 50;
const MAX_WALK: usize = 30_000;

fn search_files(root: &Path, query: Option<String>) -> Vec<FileEntry> {
    let q = query.map(|q| q.trim().to_lowercase().replace('\\', "/")).filter(|q| !q.is_empty());
    let mut walker = WalkBuilder::new(root);
    walker.hidden(true).git_ignore(true).git_global(true).git_exclude(true).require_git(false).follow_links(false);
    if q.is_none() {
        walker.max_depth(Some(1));
    }
    let mut name_hits: Vec<(usize, FileEntry)> = Vec::new();
    let mut path_hits: Vec<(usize, FileEntry)> = Vec::new();
    for (seen, entry) in walker.build().flatten().enumerate() {
        if seen > MAX_WALK {
            break;
        }
        if entry.depth() == 0 {
            continue;
        }
        let p = entry.path();
        if p.components().any(|c| c.as_os_str() == ".git") {
            continue;
        }
        let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let e = FileEntry { path: p.to_string_lossy().to_string(), name: name.clone(), is_dir };
        match &q {
            None => name_hits.push((rel.len(), e)),
            Some(q) => {
                let lname = name.to_lowercase();
                if lname.starts_with(q.as_str()) {
                    name_hits.push((rel.len(), e));
                } else if lname.contains(q.as_str()) {
                    path_hits.push((rel.len(), e));
                } else if rel.to_lowercase().contains(q.as_str()) {
                    path_hits.push((rel.len() + 1000, e));
                }
            }
        }
    }
    name_hits.sort_by_key(|(l, e)| (!e.is_dir as u8, *l));
    path_hits.sort_by_key(|(l, e)| (!e.is_dir as u8, *l));
    name_hits.into_iter().chain(path_hits).map(|(_, e)| e).take(MAX_RESULTS).collect()
}

#[tauri::command]
pub async fn list_files(root: String, query: Option<String>) -> CmdResult<Vec<FileEntry>> {
    let root = PathBuf::from(root);
    if !root.is_dir() {
        return Err(format!("not a folder: {}", root.display()));
    }
    tokio::task::spawn_blocking(move || search_files(&root, query)).await.map_err(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_respects_gitignore() {
        let dir = std::env::temp_dir().join(format!("pm-files-{}", new_id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(dir.join("src").join("main.rs"), "").unwrap();
        std::fs::write(dir.join("target").join("main.o"), "").unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();
        let r = search_files(&dir, Some("main".into()));
        assert_eq!(r.len(), 1);
        assert!(r[0].path.ends_with("main.rs"));
        let top = search_files(&dir, None);
        assert!(top.iter().any(|e| e.name == "README.md"));
        assert!(!top.iter().any(|e| e.name == "target"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
