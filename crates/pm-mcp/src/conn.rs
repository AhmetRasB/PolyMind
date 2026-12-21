//! Connecting to one MCP server (stdio child process or streamable HTTP).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pm_types::{McpServerConfig, McpTransport, PmError, PmResult};
use rmcp::model::{ClientCapabilities, ClientConfig, Implementation, ProtocolVersion};
use rmcp::service::{NotificationContext, RoleClient, RunningService};
use rmcp::transport::child_process::process_wrap::tokio::CommandWrap;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{ClientHandler, ServiceExt};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::mpsc;

pub const STDERR_RING: usize = 50;
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(150);

pub type StderrBuf = Arc<Mutex<VecDeque<String>>>;

pub struct ClientSide {
    info: ClientConfig,
    list_changed: mpsc::UnboundedSender<()>,
}

impl ClientHandler for ClientSide {
    fn get_info(&self) -> ClientConfig {
        self.info.clone()
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        let _ = self.list_changed.send(());
    }
}

pub type Running = RunningService<RoleClient, ClientSide>;

pub struct Connection {
    pub running: Running,
    pub list_changed: mpsc::UnboundedReceiver<()>,
}

// ------------------------------------------------------------------- PATH

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

/// PATH of this process plus the usual user-level tool dirs that GUI apps
/// (launched from Finder / the Start menu) often miss.
pub fn augmented_path() -> OsString {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let mut extra: Vec<PathBuf> = Vec::new();
    if cfg!(not(windows)) {
        for d in ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/usr/bin", "/bin"] {
            extra.push(PathBuf::from(d));
        }
    }
    if let Some(h) = home_dir() {
        for d in [".cargo/bin", ".local/bin", ".bun/bin", ".deno/bin", ".volta/bin", "go/bin"] {
            extra.push(h.join(d));
        }
        if cfg!(windows) {
            extra.push(h.join("AppData").join("Roaming").join("npm"));
            extra.push(h.join("AppData").join("Local").join("Programs").join("Python").join("Launcher"));
        }
    }
    for d in extra {
        if d.is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Resolve `command` through PATH (honouring PATHEXT on Windows so that `npx`
/// finds `npx.cmd`). Returns None if it cannot be found.
pub fn resolve_command(command: &str, path_var: &OsString) -> Option<PathBuf> {
    let p = Path::new(command);
    if p.components().count() > 1 || p.is_absolute() {
        return if p.exists() { Some(p.to_path_buf()) } else { None };
    }
    let exts: Vec<String> = if cfg!(windows) {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        let mut v: Vec<String> = vec![String::new()];
        v.extend(pathext.split(';').filter(|s| !s.is_empty()).map(|s| s.to_ascii_lowercase()));
        v
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(path_var) {
        for ext in &exts {
            let cand = dir.join(format!("{command}{ext}"));
            if cand.is_file() {
                // On Windows a bare `npx` (no extension, a bash script) must not win over npx.cmd.
                if cfg!(windows) && ext.is_empty() && cand.extension().is_none() {
                    continue;
                }
                return Some(cand);
            }
        }
    }
    None
}

/// Build the command to spawn. Windows `.cmd` / `.bat` shims are spawned directly via their resolved
/// path (Rust escapes batch arguments safely); if nothing resolves we fall back to `cmd /c`.
pub fn build_command(command: &str, args: &[String], env: &BTreeMap<String, String>) -> CommandWrap {
    let mut path_var = augmented_path();
    if let Some(p) = env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v) {
        // user-provided PATH wins but keeps ours as fallback
        let mut dirs: Vec<PathBuf> = std::env::split_paths(p).collect();
        dirs.extend(std::env::split_paths(&path_var));
        path_var = std::env::join_paths(dirs).unwrap_or(path_var);
    }
    let resolved = resolve_command(command, &path_var);
    let mut cmd = match &resolved {
        Some(p) => tokio::process::Command::new(p),
        None if cfg!(windows) => {
            let mut c = tokio::process::Command::new("cmd");
            c.arg("/c").arg(command);
            c
        }
        None => tokio::process::Command::new(command),
    };
    cmd.args(args);
    cmd.env("PATH", &path_var);
    for (k, v) in env {
        if !k.eq_ignore_ascii_case("PATH") {
            cmd.env(k, v);
        }
    }
    cmd.kill_on_drop(true);
    #[allow(unused_mut)]
    let mut wrap = CommandWrap::from(cmd);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        wrap.wrap(rmcp::transport::child_process::process_wrap::tokio::CreationFlags(CREATE_NO_WINDOW));
    }
    wrap
}

fn client_side(tx: mpsc::UnboundedSender<()>) -> ClientSide {
    ClientSide {
        // Offer the newest revision that still has an `initialize` handshake: some hosted servers
        // (e.g. learn.microsoft.com) reject the SDK's newer default instead of negotiating down.
        info: ClientConfig::new(ClientCapabilities::default(), Implementation::new("polymind", env!("CARGO_PKG_VERSION")))
            .with_protocol_version(ProtocolVersion::LATEST_WITH_INITIALIZE),
        list_changed: tx,
    }
}

fn push_stderr(buf: &StderrBuf, line: String) {
    if let Ok(mut b) = buf.lock() {
        if b.len() >= STDERR_RING {
            b.pop_front();
        }
        b.push_back(line);
    }
}

fn http_config(url: &str, headers: &BTreeMap<String, String>) -> PmResult<StreamableHttpClientTransportConfig> {
    let mut cfg = StreamableHttpClientTransportConfig::with_uri(url.to_string());
    let mut custom: HashMap<http::HeaderName, http::HeaderValue> = HashMap::new();
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("authorization") {
            let token = v.trim();
            let token = token.strip_prefix("Bearer ").or_else(|| token.strip_prefix("bearer ")).unwrap_or(token);
            cfg = cfg.auth_header(token.to_string());
            continue;
        }
        let name = http::HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| PmError::Invalid(format!("invalid header name '{k}': {e}")))?;
        let val = http::HeaderValue::from_str(v).map_err(|e| PmError::Invalid(format!("invalid value for header '{k}': {e}")))?;
        custom.insert(name, val);
    }
    if !custom.is_empty() {
        cfg = cfg.custom_headers(custom);
    }
    Ok(cfg)
}

/// Connect + initialize. Does not list tools.
pub async fn connect(cfg: &McpServerConfig, stderr: StderrBuf) -> PmResult<Connection> {
    let (tx, rx) = mpsc::unbounded_channel();
    let handler = client_side(tx);
    let fut = async {
        match &cfg.transport {
            McpTransport::Stdio { command, args, env } => {
                if command.trim().is_empty() {
                    return Err(PmError::Invalid("empty command".into()));
                }
                let wrap = build_command(command.trim(), args, env);
                let (proc, err) = TokioChildProcess::builder(wrap)
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| PmError::Other(format!("cannot start '{command}': {e}")))?;
                if let Some(err) = err {
                    let buf = stderr.clone();
                    tokio::spawn(async move {
                        let mut lines = BufReader::new(err).lines();
                        while let Ok(Some(line)) = lines.next_line().await {
                            push_stderr(&buf, line);
                        }
                    });
                }
                handler
                    .serve(proc)
                    .await
                    .map_err(|e| PmError::Other(format!("initialize failed: {e}")))
            }
            McpTransport::Sse { url, headers } => {
                // rmcp 3.x dropped the legacy SSE client transport: bridge through `mcp-remote`.
                let mut args = vec!["-y".to_string(), "mcp-remote".to_string(), url.clone(), "--transport".into(), "sse-only".into()];
                for (k, v) in headers {
                    args.push("--header".into());
                    args.push(format!("{k}:{v}"));
                }
                let wrap = build_command("npx", &args, &BTreeMap::new());
                let (proc, err) = TokioChildProcess::builder(wrap)
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| PmError::Other(format!("cannot start SSE bridge (needs Node/npx): {e}")))?;
                if let Some(err) = err {
                    let buf = stderr.clone();
                    tokio::spawn(async move {
                        let mut lines = BufReader::new(err).lines();
                        while let Ok(Some(line)) = lines.next_line().await {
                            push_stderr(&buf, line);
                        }
                    });
                }
                handler
                    .serve(proc)
                    .await
                    .map_err(|e| PmError::Other(format!("initialize failed: {e}")))
            }
            McpTransport::StreamableHttp { url, headers } => {
                let tcfg = http_config(url, headers)?;
                let transport = StreamableHttpClientTransport::from_config(tcfg);
                handler
                    .serve(transport)
                    .await
                    .map_err(|e| PmError::Other(format!("initialize failed: {e}")))
            }
        }
    };
    let running = match tokio::time::timeout(CONNECT_TIMEOUT, fut).await {
        Ok(r) => r?,
        Err(_) => return Err(PmError::Other(format!("timed out after {}s while connecting", CONNECT_TIMEOUT.as_secs()))),
    };
    Ok(Connection { running, list_changed: rx })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_header_becomes_bearer() {
        let mut h = BTreeMap::new();
        h.insert("Authorization".to_string(), "Bearer abc".to_string());
        h.insert("X-Api".to_string(), "1".to_string());
        let c = http_config("http://localhost:1/mcp", &h).unwrap();
        assert_eq!(c.auth_header.as_deref(), Some("abc"));
        assert_eq!(c.custom_headers.len(), 1);
        let mut bad = BTreeMap::new();
        bad.insert("bad name".to_string(), "x".to_string());
        assert!(http_config("http://x", &bad).is_err());
    }

    #[test]
    fn resolves_known_binary() {
        let p = augmented_path();
        let name = if cfg!(windows) { "cmd" } else { "sh" };
        assert!(resolve_command(name, &p).is_some());
        assert!(resolve_command("definitely-not-a-real-binary-xyz", &p).is_none());
    }
}
