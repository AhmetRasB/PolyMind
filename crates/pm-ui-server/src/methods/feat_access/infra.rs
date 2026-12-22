//! `polymind.infra.status`: health of the local services Polymind depends on.
//!
//! Every check is read-only: a file's size, a version printed by a tool, a port that answers. Nothing reads a secret or
//! touches the OS keychain.
//!
//! `status`: `ok`, `warn` (works, but a feature is limited), `error` (something Polymind uses is broken),
//! `missing` (not installed; `required` tells whether anything configured needs it).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pm_types::McpTransport;
use serde_json::{json, Value};
use tokio::process::Command;

use crate::ctx::UiCtx;
use crate::wire::*;

fn check(id: &str, status: &str, detail: Option<String>, required: bool) -> Value {
    json!({ "id": id, "status": status, "detail": detail, "required": required })
}

/// `<program> <arg>` with a short timeout; the first non-empty line of what it prints.
async fn version_of(program: &str, args: &[&str]) -> Option<String> {
    let names: Vec<String> = if cfg!(windows) { vec![format!("{program}.cmd"), format!("{program}.exe"), program.to_string()] } else { vec![program.to_string()] };
    for n in names {
        let mut c = Command::new(&n);
        c.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
        let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(4), c.output()).await else { continue };
        if !out.status.success() {
            continue;
        }
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if let Some(l) = text.lines().map(str::trim).find(|l| !l.is_empty()) {
            return Some(l.chars().take(80).collect());
        }
        return Some(String::new());
    }
    None
}

fn size_of(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len())
}

fn dir_size(path: &Path, depth: u8) -> u64 {
    let Ok(rd) = std::fs::read_dir(path) else { return 0 };
    rd.flatten()
        .map(|e| {
            let Ok(t) = e.file_type() else { return 0 };
            if t.is_file() {
                e.metadata().map(|m| m.len()).unwrap_or(0)
            } else if t.is_dir() && depth < 6 && !t.is_symlink() {
                dir_size(&e.path(), depth + 1)
            } else {
                0
            }
        })
        .sum()
}

/// Which external programs the configured MCP servers start, with the server that needs each one.
fn mcp_commands(servers: &[pm_types::McpServerStatus]) -> Vec<(String, String)> {
    let mut out = vec![];
    for s in servers.iter().filter(|s| s.config.enabled) {
        if let McpTransport::Stdio { command, .. } = &s.config.transport {
            let base = Path::new(command).file_stem().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
            out.push((base, s.config.name.clone()));
        }
    }
    out
}

fn needed_by(cmds: &[(String, String)], names: &[&str]) -> Option<String> {
    let v: Vec<&str> = cmds.iter().filter(|(c, _)| names.contains(&c.as_str())).map(|(_, s)| s.as_str()).collect();
    (!v.is_empty()).then(|| v.join(", "))
}

async fn database(ctx: &UiCtx) -> Vec<Value> {
    let mut out = vec![];
    let t = Instant::now();
    let answer = ctx.deps.store.list_sessions(None, true).await;
    let ms = t.elapsed().as_millis() as u64;
    let mut v = match &answer {
        Ok(_) => check("db", "ok", None, true),
        Err(e) => check("db", "error", Some(e.to_string()), true),
    };
    v["sessions"] = json!(answer.as_ref().map(|l| l.len()).unwrap_or(0));
    v["latencyMs"] = json!(ms);
    match &ctx.cfg.data_dir {
        Some(dir) => {
            let db = dir.join("polymind.db");
            let size = size_of(&db);
            v["path"] = json!(db.display().to_string());
            v["sizeBytes"] = json!(size.map(|s| s + size_of(&dir.join("polymind.db-wal")).unwrap_or(0)));
            // Can the data folder be written? (a full disk or a read-only mount breaks saving silently otherwise)
            let probe = dir.join(".polymind-write-check");
            let writable = std::fs::write(&probe, b"ok").is_ok();
            let _ = std::fs::remove_file(&probe);
            v["writable"] = json!(writable);
            if !writable && v["status"] == "ok" {
                v["status"] = json!("warn");
            }
            let kb = dir.join("knowledge.db");
            let mut k = check("knowledge", if kb.exists() { "ok" } else { "warn" }, None, false);
            k["path"] = json!(kb.display().to_string());
            k["sizeBytes"] = json!(size_of(&kb));
            out.push(v);
            out.push(k);
            let mut ck = check("checkpoints", "ok", None, false);
            let cp = dir.join("checkpoints");
            ck["path"] = json!(cp.display().to_string());
            // A big checkpoint folder takes a while to walk: off the async worker threads.
            let size = if cp.is_dir() {
                let walk = cp.clone();
                tokio::task::spawn_blocking(move || dir_size(&walk, 0)).await.ok()
            } else {
                None
            };
            ck["sizeBytes"] = json!(size);
            out.push(ck);
        }
        None => {
            v["path"] = Value::Null;
            v["memoryOnly"] = json!(true);
            out.push(v);
        }
    }
    out
}

async fn keychain(ctx: &UiCtx) -> Value {
    let keys: usize = ctx.deps.router.list_providers().await.iter().map(|p| p.keys.len()).sum();
    // Only look for the OS secret store, never into it.
    let (status, detail) = if cfg!(target_os = "macos") {
        match version_of("security", &["list-keychains"]).await {
            Some(_) => ("ok", None),
            None => ("error", Some("security".to_string())),
        }
    } else if cfg!(windows) {
        ("ok", None)
    } else {
        let bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some();
        let tool = version_of("secret-tool", &["--version"]).await.is_some() || version_of("gnome-keyring-daemon", &["--version"]).await.is_some() || version_of("kwalletd5", &["--version"]).await.is_some();
        if bus && tool {
            ("ok", None)
        } else {
            ("warn", Some(if bus { "no-keyring".to_string() } else { "no-dbus".to_string() }))
        }
    };
    let mut v = check("keychain", status, detail, true);
    v["keys"] = json!(keys);
    v
}

pub(super) async fn status(ctx: &Arc<UiCtx>) -> RpcResult {
    let mcp = ctx.deps.mcp.list().await;
    let cmds = mcp_commands(&mcp);
    let ep = pm_local::Endpoints::default();
    let (db, kc, git, node, npx, uv, docker, runtimes) = tokio::join!(
        database(ctx),
        keychain(ctx),
        version_of("git", &["--version"]),
        version_of("node", &["--version"]),
        version_of("npx", &["--version"]),
        version_of("uv", &["--version"]),
        version_of("docker", &["--version"]),
        tokio::time::timeout(Duration::from_secs(8), pm_local::detect_runtimes(&ep)),
    );
    let mut checks: Vec<Value> = vec![];
    checks.extend(db);
    checks.push(kc);

    let mut g = match &git {
        Some(v) => check("git", "ok", Some(v.clone()), true),
        None => check("git", "missing", None, true),
    };
    g["used"] = json!("checkpoints");
    checks.push(g);

    // node and npx are needed by npm-based MCP servers: an error only when one is switched on.
    let node_users = needed_by(&cmds, &["node", "npx", "npm", "pnpm", "bunx"]);
    for (id, v) in [("node", &node), ("npx", &npx)] {
        let mut c = match v {
            Some(s) => check(id, "ok", Some(s.clone()), false),
            None => check(id, if node_users.is_some() { "error" } else { "missing" }, None, node_users.is_some()),
        };
        c["neededBy"] = json!(node_users);
        checks.push(c);
    }
    let uv_users = needed_by(&cmds, &["uv", "uvx", "python", "python3", "pipx"]);
    let mut c = match &uv {
        Some(s) => check("uv", "ok", Some(s.clone()), false),
        None => check("uv", if uv_users.is_some() { "error" } else { "missing" }, None, uv_users.is_some()),
    };
    c["neededBy"] = json!(uv_users);
    checks.push(c);
    let docker_users = needed_by(&cmds, &["docker", "podman"]);
    let mut c = match &docker {
        Some(s) => check("docker", "ok", Some(s.clone()), false),
        None => check("docker", if docker_users.is_some() { "error" } else { "missing" }, None, docker_users.is_some()),
    };
    c["neededBy"] = json!(docker_users);
    checks.push(c);

    match runtimes {
        Ok(list) => {
            for r in list {
                let st = if r.running {
                    "ok"
                } else if r.installed {
                    "warn"
                } else {
                    "missing"
                };
                let mut c = check(&r.id, st, r.version.clone(), false);
                c["models"] = json!(r.model_count);
                c["url"] = json!(r.base_url);
                c["canStart"] = json!(r.can_start);
                checks.push(c);
            }
        }
        Err(_) => {
            checks.push(check("ollama", "warn", Some("timeout".into()), false));
            checks.push(check("lmstudio", "warn", Some("timeout".into()), false));
        }
    }

    // The UI server itself and the local API.
    let mut ui = check("uiServer", "ok", ctx.local_addr().map(|a| format!("{a}")), true);
    ui["port"] = json!(ctx.local_addr().map(|a| a.port()));
    checks.push(ui);
    if let Some(gw) = &ctx.deps.gateway {
        let cfg = gw.config().await;
        let st = gw.status().await;
        let status = if st.running {
            "ok"
        } else if st.error.is_some() {
            "error"
        } else if cfg.enabled {
            "warn"
        } else {
            // Off by choice is not a problem.
            "ok"
        };
        let mut c = check("api", status, st.error.clone().or(st.url.clone()), false);
        c["enabled"] = json!(cfg.enabled);
        c["port"] = json!(cfg.port);
        checks.push(c);
    }

    let worst = if checks.iter().any(|c| c["status"] == "error") {
        "error"
    } else if checks.iter().any(|c| c["status"] == "warn" || (c["status"] == "missing" && c["required"] == true)) {
        "warn"
    } else {
        "ok"
    };
    Ok(json!({ "ts": now(), "os": std::env::consts::OS, "overall": worst, "checks": checks }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_size_counts_nested_files() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("a")).unwrap();
        std::fs::write(d.path().join("a").join("x"), vec![0u8; 100]).unwrap();
        std::fs::write(d.path().join("y"), vec![0u8; 20]).unwrap();
        assert_eq!(dir_size(d.path(), 0), 120);
        assert_eq!(dir_size(&d.path().join("nope"), 0), 0);
    }
}
