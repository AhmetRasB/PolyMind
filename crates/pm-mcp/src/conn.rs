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
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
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

/// Folders under the home folder where tools are commonly installed. The same list as `pm_providers::cli_path` and
/// `pm_council::process`, so MCP servers, coding-agent CLIs and council commands find the same programs.
pub const HOME_TOOL_DIRS: &[&str] = &[
    ".cargo/bin",
    ".local/bin",
    ".bun/bin",
    ".deno/bin",
    ".volta/bin",
    "go/bin",
    ".npm-global/bin",
    ".claude/local",
    "Library/pnpm",
    ".local/share/pnpm",
];

/// `path` plus the usual user-level tool dirs that exist and that GUI apps (launched from Finder / the Start menu)
/// often miss. The original PATH stays first; nothing is added twice.
pub fn augment_path_from(path: Option<&std::ffi::OsStr>, home: Option<&Path>) -> OsString {
    let mut dirs: Vec<PathBuf> = path.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    let mut extra: Vec<PathBuf> = Vec::new();
    if cfg!(not(windows)) {
        for d in ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/usr/bin", "/bin"] {
            extra.push(PathBuf::from(d));
        }
    }
    if let Some(h) = home {
        extra.extend(HOME_TOOL_DIRS.iter().map(|d| h.join(d)));
        if cfg!(windows) {
            extra.push(h.join("AppData").join("Roaming").join("npm"));
            extra.push(h.join("AppData").join("Local").join("pnpm"));
            extra.push(h.join("AppData").join("Local").join("Programs").join("Python").join("Launcher"));
        }
    }
    for d in extra {
        if d.is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| path.map(|p| p.to_os_string()).unwrap_or_default())
}

/// PATH of this process plus the user tool folders (see [`augment_path_from`]).
pub fn augmented_path() -> OsString {
    augment_path_from(std::env::var_os("PATH").as_deref(), home_dir().as_deref())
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

const CHILD_ENV: &[&str] = &[
    "PATH", "PATHEXT", "HOME", "USER", "USERNAME", "LOGNAME", "USERPROFILE", "HOMEDRIVE", "HOMEPATH", "TEMP", "TMP", "TMPDIR", "LANG",
    "LANGUAGE", "TZ", "SHELL", "TERM", "COLORTERM", "NO_COLOR", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "APPDATA", "LOCALAPPDATA",
    "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMW6432", "COMMONPROGRAMFILES", "COMMONPROGRAMFILES(X86)",
    "COMMONPROGRAMW6432", "ALLUSERSPROFILE", "PUBLIC", "COMPUTERNAME", "USERDOMAIN", "OS", "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS", "PSMODULEPATH", "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS", "CARGO_HOME",
    "RUSTUP_HOME", "JAVA_HOME", "GOPATH", "GOROOT", "GOBIN", "NVM_DIR", "NVM_BIN", "VOLTA_HOME", "PNPM_HOME", "DOTNET_ROOT",
    "CONDA_PREFIX", "VIRTUAL_ENV", "PYENV_ROOT", "HOMEBREW_PREFIX", "SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS", "HTTP_PROXY",
    "HTTPS_PROXY", "NO_PROXY", "ALL_PROXY", "NPM_CONFIG_CACHE", "NPM_CONFIG_PREFIX", "NPM_CONFIG_REGISTRY", "PYTHONUTF8", "PYTHONIOENCODING",
];

/// Variables an MCP child inherits from Polymind's own environment (names match case-insensitively).
pub(crate) fn child_env_allowed(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    up.starts_with("LC_") || up.starts_with("XDG_") || up.starts_with("UV_") || CHILD_ENV.contains(&up.as_str())
}

/// The PATH a server's program is looked up in and gets: its own one first, ours as fallback.
fn child_path(env: &BTreeMap<String, String>) -> OsString {
    let ours = augmented_path();
    let Some(own) = env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v) else { return ours };
    std::env::join_paths(std::env::split_paths(own).chain(std::env::split_paths(&ours))).unwrap_or(ours)
}

/// Build the command to spawn. Windows `.cmd` / `.bat` shims are spawned directly via their resolved
/// path (Rust escapes batch arguments safely); if nothing resolves we fall back to `cmd /c`.
pub fn build_command(command: &str, args: &[String], env: &BTreeMap<String, String>) -> CommandWrap {
    let path_var = child_path(env);
    let resolved = resolve_command(command, &path_var);
    let mut cmd = match &resolved {
        Some(p) => tokio::process::Command::new(p),
        // Never hand an unresolved command to `cmd /c`: imported JSON could smuggle `& other-command` in there.
        None => tokio::process::Command::new(command),
    };
    cmd.args(args);
    // MCP servers are third-party programs: they get a scrubbed environment (no cloud keys, tokens, `NODE_OPTIONS`, ...)
    // plus whatever the user configured for this server.
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        if k.to_str().is_some_and(child_env_allowed) {
            cmd.env(k, v);
        }
    }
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

/// Longest stderr line kept, in bytes; the rest of a longer line is dropped (marked with `…`).
const STDERR_LINE_MAX: usize = 4096;

/// Read a child's stderr into the ring buffer until EOF. Bytes are decoded lossily and an overlong line is cut: a
/// server that prints a non-UTF-8 line (a Windows code page, binary noise) or one huge line must neither stop the drain
/// (the child would block once the pipe buffer is full) nor grow memory without bound.
async fn drain_stderr<R: AsyncRead + Unpin>(r: R, buf: StderrBuf) {
    let mut reader = BufReader::new(r);
    let mut line: Vec<u8> = Vec::new();
    let mut cut = false;
    loop {
        let (used, ended) = match reader.fill_buf().await {
            Ok([]) | Err(_) => break,
            Ok(chunk) => {
                let end = chunk.iter().position(|&b| b == b'\n');
                let part = &chunk[..end.unwrap_or(chunk.len())];
                let room = STDERR_LINE_MAX.saturating_sub(line.len());
                cut |= part.len() > room;
                line.extend_from_slice(&part[..part.len().min(room)]);
                (end.map(|i| i + 1).unwrap_or(chunk.len()), end.is_some())
            }
        };
        reader.consume(used);
        if ended {
            push_stderr_bytes(&buf, &line, cut);
            line.clear();
            cut = false;
        }
    }
    if !line.is_empty() {
        push_stderr_bytes(&buf, &line, cut);
    }
}

fn push_stderr_bytes(buf: &StderrBuf, line: &[u8], cut: bool) {
    let text = String::from_utf8_lossy(line);
    let text = text.trim_end_matches('\r');
    push_stderr(buf, if cut { format!("{text}\u{2026}") } else { text.to_string() });
}

fn push_stderr(buf: &StderrBuf, line: String) {
    if let Ok(mut b) = buf.lock() {
        if b.len() >= STDERR_RING {
            b.pop_front();
        }
        b.push_back(line);
    }
}

/// The token of a `Bearer <token>` value (scheme matched case-insensitively), else None.
fn bearer_token(value: &str) -> Option<&str> {
    let v = value.trim();
    let (scheme, rest) = v.split_once(char::is_whitespace)?;
    let token = rest.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

/// The pinned `mcp-remote` bridge used for legacy SSE servers (same version as the marketplace entries).
const MCP_REMOTE_PKG: &str = "mcp-remote@0.19.0";

/// Arguments and environment for the `mcp-remote` SSE bridge. Header values travel in environment variables
/// (`mcp-remote` expands `${VAR}` in `--header` values) so credentials never show up in the process list.
fn sse_bridge(url: &str, headers: &BTreeMap<String, String>) -> (Vec<String>, BTreeMap<String, String>) {
    let mut args = vec!["-y".to_string(), MCP_REMOTE_PKG.to_string(), url.to_string(), "--transport".into(), "sse-only".into()];
    let mut env = BTreeMap::new();
    for (i, (k, v)) in headers.iter().enumerate() {
        let var = format!("PM_MCP_HEADER_{i}");
        args.push("--header".into());
        args.push(format!("{k}:${{{var}}}"));
        env.insert(var, v.clone());
    }
    (args, env)
}

/// The program a server runs on this computer. [`connect`] starts exactly this, and a review shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl Launch {
    /// Whether the program is there, looked up the way it is when it starts.
    pub fn available(&self) -> bool {
        resolve_command(&self.command, &child_path(&self.env)).is_some_and(|p| p.is_file())
    }
}

/// What starting a server with this transport runs; `None` when Polymind only connects to its address. A server with
/// the old SSE transport runs a program, too: rmcp 3.x has no SSE client, so it is reached through `mcp-remote`.
pub fn launch(t: &McpTransport) -> Option<Launch> {
    match t {
        McpTransport::Stdio { command, args, env } => Some(Launch { command: command.trim().to_string(), args: args.clone(), env: env.clone() }),
        McpTransport::Sse { url, headers } => {
            let (args, env) = sse_bridge(url, headers);
            Some(Launch { command: "npx".into(), args, env })
        }
        McpTransport::StreamableHttp { .. } => None,
    }
}

fn command_of(l: &Launch) -> CommandWrap {
    build_command(&l.command, &l.args, &l.env)
}

fn http_config(url: &str, headers: &BTreeMap<String, String>) -> PmResult<StreamableHttpClientTransportConfig> {
    let mut cfg = StreamableHttpClientTransportConfig::with_uri(url.to_string());
    let mut custom: HashMap<http::HeaderName, http::HeaderValue> = HashMap::new();
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("authorization") {
            // Only a bearer token goes through the SDK's auth slot (it always prefixes `Bearer `); any other scheme
            // (`Basic ...`, `Token ...`, a bare API key) is sent verbatim, exactly as the user configured it.
            if let Some(token) = bearer_token(v) {
                cfg = cfg.auth_header(token.to_string());
                continue;
            }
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
        if let Some(l) = launch(&cfg.transport) {
            if l.command.is_empty() {
                return Err(PmError::Invalid("empty command".into()));
            }
            let hint = if matches!(cfg.transport, McpTransport::Sse { .. }) { " (the SSE bridge needs Node/npx)" } else { "" };
            let (proc, err) = TokioChildProcess::builder(command_of(&l))
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| PmError::Other(format!("cannot start '{}'{hint}: {e}", l.command)))?;
            if let Some(err) = err {
                tokio::spawn(drain_stderr(err, stderr.clone()));
            }
            return handler.serve(proc).await.map_err(|e| PmError::Other(format!("initialize failed: {e}")));
        }
        let McpTransport::StreamableHttp { url, headers } = &cfg.transport else {
            return Err(PmError::Invalid("neither a program nor an address".into()));
        };
        let transport = StreamableHttpClientTransport::from_config(http_config(url, headers)?);
        handler.serve(transport).await.map_err(|e| PmError::Other(format!("initialize failed: {e}")))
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
        // lower-case scheme, extra spaces
        let mut h = BTreeMap::new();
        h.insert("authorization".to_string(), "  bearer   xyz ".to_string());
        assert_eq!(http_config("http://x", &h).unwrap().auth_header.as_deref(), Some("xyz"));
        // any other scheme is passed through untouched instead of becoming `Bearer Basic ...`
        let mut h = BTreeMap::new();
        h.insert("Authorization".to_string(), "Basic dXNlcjpwYXNz".to_string());
        let c = http_config("http://x", &h).unwrap();
        assert!(c.auth_header.is_none());
        assert_eq!(c.custom_headers.get(&http::header::AUTHORIZATION).unwrap(), "Basic dXNlcjpwYXNz");
        let mut bad = BTreeMap::new();
        bad.insert("bad name".to_string(), "x".to_string());
        assert!(http_config("http://x", &bad).is_err());
    }

    #[test]
    fn sse_bridge_is_pinned_and_keeps_headers_off_the_command_line() {
        let mut h = BTreeMap::new();
        h.insert("Authorization".to_string(), "Bearer fake-value".to_string());
        let (args, env) = sse_bridge("http://localhost:1/sse", &h);
        assert_eq!(args[1], MCP_REMOTE_PKG);
        assert!(args.iter().all(|a| !a.contains("fake-value")), "{args:?}");
        assert!(args.contains(&"Authorization:${PM_MCP_HEADER_0}".to_string()));
        assert_eq!(env["PM_MCP_HEADER_0"], "Bearer fake-value");
    }

    /// The process that would be started has the arguments and variables of [`launch`], which the review shows.
    #[test]
    fn what_starts_is_the_launch() {
        let headers = BTreeMap::from([("Authorization".to_string(), "Bearer fake-value".to_string()), ("X-A".to_string(), "1".to_string())]);
        let sse = McpTransport::Sse { url: "http://localhost:1/sse?a=1&b=2".into(), headers };
        let stdio = McpTransport::Stdio { command: " definitely-not-a-real-binary-xyz ".into(), args: vec!["a b".into(), "".into()], env: BTreeMap::from([("K".to_string(), "v".to_string())]) };
        for t in [&sse, &stdio] {
            let l = launch(t).unwrap();
            let wrap = command_of(&l);
            let cmd = wrap.command().as_std();
            assert_eq!(cmd.get_args().map(|a| a.to_str().unwrap()).collect::<Vec<_>>(), l.args);
            for (k, v) in &l.env {
                assert!(cmd.get_envs().any(|(n, x)| n == k.as_str() && x == Some(v.as_ref())), "{k}");
            }
            let program = Path::new(cmd.get_program()).file_stem().unwrap().to_str().unwrap();
            assert_eq!(program, l.command);
        }
        let l = launch(&sse).unwrap();
        assert_eq!((l.command.as_str(), l.args[1].as_str(), l.args[2].as_str()), ("npx", MCP_REMOTE_PKG, "http://localhost:1/sse?a=1&b=2"));
        assert_eq!(launch(&McpTransport::StreamableHttp { url: "http://localhost:1/".into(), headers: Default::default() }), None);
        assert!(!launch(&stdio).unwrap().available());
    }

    #[test]
    fn a_program_is_looked_up_where_it_starts() {
        let dir = std::env::temp_dir().join(format!("pm-mcp-available-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = if cfg!(windows) { "pm-qa-own-program.cmd" } else { "pm-qa-own-program" };
        std::fs::write(dir.join(file), "").unwrap();
        let at = |command: &str, env: &[(&str, &str)]| Launch { command: command.into(), args: vec![], env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }.available();
        let folder = dir.to_str().unwrap();
        // in the server's own PATH, and not without it
        assert!(at("pm-qa-own-program", &[("PATH", folder)]));
        assert!(!at("pm-qa-own-program", &[]));
        assert!(at(dir.join(file).to_str().unwrap(), &[]));
        assert!(!at(folder, &[]), "a folder is no program");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stderr_drain_survives_invalid_utf8_and_long_lines() {
        let buf: StderrBuf = Arc::new(Mutex::new(VecDeque::new()));
        let mut input: Vec<u8> = b"first\r\n".to_vec();
        input.extend_from_slice(b"caf\xe9 bozuk\n"); // Latin-1, not UTF-8
        input.resize(input.len() + 100_000, b'x');
        input.extend_from_slice(b"\nT\xc3\xbcrk\xc3\xa7e son"); // no trailing newline
        drain_stderr(&input[..], buf.clone()).await;
        let lines: Vec<String> = buf.lock().unwrap().iter().cloned().collect();
        assert_eq!(lines.len(), 4, "{:?}", lines.iter().map(|l| l.len()).collect::<Vec<_>>());
        assert_eq!(lines[0], "first");
        assert_eq!(lines[1], "caf\u{fffd} bozuk");
        assert!(lines[2].len() <= STDERR_LINE_MAX + 3 && lines[2].ends_with('\u{2026}'));
        assert_eq!(lines[3], "Türkçe son");
    }

    #[tokio::test]
    async fn stderr_ring_keeps_only_the_newest_lines() {
        let buf: StderrBuf = Arc::new(Mutex::new(VecDeque::new()));
        let input: String = (0..STDERR_RING + 10).map(|i| format!("line {i}\n")).collect();
        drain_stderr(input.as_bytes(), buf.clone()).await;
        let b = buf.lock().unwrap();
        assert_eq!(b.len(), STDERR_RING);
        assert_eq!(b.front().unwrap(), "line 10");
        assert_eq!(b.back().unwrap(), &format!("line {}", STDERR_RING + 9));
    }

    /// npm, pnpm and Claude Code install folders are found too, like the coding-agent CLIs find them.
    #[test]
    fn install_folders_of_npm_pnpm_and_claude_are_added_once() {
        // a fresh folder of this test (no tempfile dev-dependency in this crate)
        let home = std::env::temp_dir().join(format!("pm-mcp-path-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let want: Vec<PathBuf> = [".npm-global/bin", ".claude/local", "Library/pnpm", ".local/share/pnpm", ".cargo/bin"].iter().map(|d| home.join(d)).collect();
        for d in &want {
            std::fs::create_dir_all(d).unwrap();
        }
        let first = home.join("first");
        let short = std::env::join_paths([first.clone(), want[0].clone()]).unwrap();
        let p = augment_path_from(Some(&short), Some(&home));
        let dirs: Vec<PathBuf> = std::env::split_paths(&p).collect();
        assert_eq!(dirs[0], first, "the original PATH stays first");
        for d in &want {
            assert_eq!(dirs.iter().filter(|x| *x == d).count(), 1, "{}", d.display());
        }
        // a folder that does not exist is not added
        assert!(!dirs.contains(&home.join(".bun/bin")));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn resolves_known_binary() {
        let p = augmented_path();
        let name = if cfg!(windows) { "cmd" } else { "sh" };
        assert!(resolve_command(name, &p).is_some());
        assert!(resolve_command("definitely-not-a-real-binary-xyz", &p).is_none());
    }
}

#[cfg(test)]
mod env_tests {
    use super::child_env_allowed;

    #[test]
    fn mcp_children_do_not_inherit_secrets() {
        for ok in ["PATH", "Path", "HOME", "SystemRoot", "LC_ALL", "XDG_CONFIG_HOME", "UV_CACHE_DIR", "HTTPS_PROXY", "NPM_CONFIG_CACHE"] {
            assert!(child_env_allowed(ok), "{ok}");
        }
        for bad in ["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GITHUB_TOKEN", "AWS_SECRET_ACCESS_KEY", "NODE_OPTIONS", "LD_PRELOAD", "NPM_TOKEN", "SSH_AUTH_SOCK"] {
            assert!(!child_env_allowed(bad), "{bad}");
        }
    }
}
