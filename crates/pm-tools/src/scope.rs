//! Scope keys for "allow always" grants: a remembered approval must be no broader than what the
//! user actually saw. A grant is keyed on (tool, risk level, scope) where the scope is
//! - `bash`: the normalised command prefix (`git status`) or the exact command line, plus `cwd`;
//! - file tools: the resolved path;
//! - `web_fetch`: the host;
//! - everything else: empty (tool + risk only).

use std::path::Path;

use serde_json::Value;

fn path_key(cwd: &Path, p: &str) -> String {
    let r = crate::util::resolve(cwd, p).to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        r.to_lowercase()
    } else {
        r
    }
}

/// Scope part of an "allow always" key for `tool` called with `input` in `cwd`.
pub fn grant_scope(tool: &str, input: &Value, cwd: &Path) -> String {
    let s = |k: &str| input.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
    match tool {
        "bash" => {
            let mut k = crate::risk::command_scope(s("command").unwrap_or(""));
            if let Some(d) = s("cwd") {
                k.push_str(&format!(" @ {}", path_key(cwd, d)));
            }
            if input.get("background").and_then(|b| b.as_bool()).unwrap_or(false) {
                k.push_str(" [bg]");
            }
            k
        }
        "read_file" | "write_file" | "edit_file" | "list_dir" | "glob" | "grep" => path_key(cwd, s("path").unwrap_or(".")),
        "web_fetch" => s("url")
            .and_then(|u| reqwest::Url::parse(u).ok())
            .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scopes_are_narrow() {
        let cwd = Path::new(if cfg!(windows) { "C:\\proj" } else { "/proj" });
        let a = grant_scope("bash", &json!({"command": "git status"}), cwd);
        let b = grant_scope("bash", &json!({"command": "git status -sb"}), cwd);
        let c = grant_scope("bash", &json!({"command": "curl http://x -o y"}), cwd);
        let d = grant_scope("bash", &json!({"command": "git status; rm -rf x"}), cwd);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
        assert_ne!(
            grant_scope("edit_file", &json!({"path": "a.txt"}), cwd),
            grant_scope("edit_file", &json!({"path": "../outside/b.txt"}), cwd)
        );
        assert_eq!(grant_scope("web_fetch", &json!({"url": "https://Example.com/a"}), cwd), "example.com");
    }
}
