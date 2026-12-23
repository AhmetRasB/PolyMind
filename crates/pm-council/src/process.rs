//! Windows-safe process helpers (stdin null, no console window, timeout, cancellation).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use regex::Regex;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Default)]
pub struct ProcOutput {
    pub stdout: String,
    pub stderr: String,
    /// `-1` when the process was terminated without an exit code.
    pub code: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcError {
    Spawn(String),
    Timeout,
    Cancelled,
}

impl std::fmt::Display for ProcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProcError::Spawn(e) => f.write_str(e),
            ProcError::Timeout => f.write_str("timeout"),
            ProcError::Cancelled => f.write_str("cancelled"),
        }
    }
}

/// Parse an npm-style `.cmd` shim and return the node script it launches
/// (`"%dp0%\node_modules\...\x.js"`). Passing long multi-line prompts through
/// `cmd.exe` would truncate them, so on Windows we launch `node script.js` directly.
pub fn parse_cmd_shim(content: &str, shim_dir: &Path) -> Option<PathBuf> {
    let re = Regex::new(r#"(?i)"%(?:~dp0|dp0)%\\([^"]+?\.(?:c|m)?js)""#).ok()?;
    let rel = re.captures(content)?.get(1)?.as_str().replace('\\', "/");
    let p = shim_dir.join(rel);
    Some(p)
}

/// Resolve program + args to the real executable (shim-aware on Windows).
pub fn resolve_invocation(program: &Path, args: &[String]) -> (PathBuf, Vec<String>) {
    let ext = program.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    if ext == "cmd" || ext == "bat" {
        if let (Ok(content), Some(dir)) = (std::fs::read_to_string(program), program.parent()) {
            if let Some(script) = parse_cmd_shim(&content, dir) {
                if script.exists() {
                    let local_node = dir.join(if cfg!(windows) { "node.exe" } else { "node" });
                    let node = if local_node.exists() { Some(local_node) } else { which::which("node").ok() };
                    if let Some(node) = node {
                        let mut a = vec![script.to_string_lossy().into_owned()];
                        a.extend(args.iter().cloned());
                        return (node, a);
                    }
                }
            }
        }
    }
    (program.to_path_buf(), args.to_vec())
}

/// Environment forwarded to agent CLIs and test/build/deploy commands; everything else (cloud/CI tokens, SSH agent, ...) is dropped.
/// Mirrors `pm_providers::cli_bridge::CLI_ENV_ALLOWLIST` plus toolchain homes needed for builds.
const ENV_ALLOW: &[&str] = &[
    "PATH", "PATHEXT", "SystemRoot", "SystemDrive", "windir", "ComSpec", "OS", "TEMP", "TMP", "TMPDIR", "USERPROFILE", "HOMEDRIVE", "HOMEPATH",
    "APPDATA", "LOCALAPPDATA", "ProgramData", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "CommonProgramFiles", "CommonProgramFiles(x86)",
    "COMPUTERNAME", "USERNAME", "USERDOMAIN", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "LANGUAGE",
    "LC_ALL", "TERM", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "ALL_PROXY",
    "http_proxy", "https_proxy", "no_proxy", "all_proxy", "SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS", "CARGO_HOME", "RUSTUP_HOME",
    "GOPATH", "GOROOT", "JAVA_HOME", "CLAUDE_CONFIG_DIR", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL", "CODEX_HOME", "CODEX_API_KEY",
    "OPENAI_API_KEY", "OPENAI_BASE_URL", "OPENAI_ORG_ID", "OPENAI_PROJECT_ID", "GEMINI_API_KEY", "GOOGLE_API_KEY", "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_APPLICATION_CREDENTIALS", "CURSOR_API_KEY", "XAI_API_KEY", "GROK_API_KEY", "QWEN_API_KEY", "DASHSCOPE_API_KEY", "OPENROUTER_API_KEY",
];

fn env_allowed(name: &str) -> bool {
    ENV_ALLOW.iter().any(|k| if cfg!(windows) { k.eq_ignore_ascii_case(name) } else { *k == name }) || name.starts_with("LC_")
}

/// `path` plus the usual user-level tool folders that exist under `home`. An app started from Finder or the Start
/// menu gets a short PATH without `~/.cargo/bin` or Homebrew, so test and build commands would not find their tools.
/// Same folder list as `pm_mcp::conn::HOME_TOOL_DIRS` (and `pm_providers::cli_path`).
pub fn augmented_path_from(path: Option<&std::ffi::OsStr>, home: Option<&Path>) -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = path.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    let mut extra: Vec<PathBuf> = Vec::new();
    if cfg!(not(windows)) {
        for d in ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/usr/bin", "/bin"] {
            extra.push(PathBuf::from(d));
        }
    }
    if let Some(h) = home {
        for d in [".cargo/bin", ".local/bin", ".bun/bin", ".deno/bin", ".volta/bin", "go/bin", ".npm-global/bin", ".claude/local", "Library/pnpm", ".local/share/pnpm"] {
            extra.push(h.join(d));
        }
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

/// PATH of this process plus the user tool folders (see [`augmented_path_from`]).
pub fn augmented_path() -> std::ffi::OsString {
    let path = std::env::var_os("PATH");
    augmented_path_from(path.as_deref(), dirs::home_dir().as_deref())
}

fn base_command(program: &Path, args: &[String], cwd: &Path) -> Command {
    let mut c = Command::new(program);
    c.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    // Scrub the environment: agent CLIs get only OS basics + their own config/auth variables (same list as pm-providers).
    c.env_clear();
    for (k, v) in std::env::vars_os() {
        if k.to_str().is_some_and(env_allowed) {
            c.env(k, v);
        }
    }
    let path = augmented_path();
    if !path.is_empty() {
        c.env("PATH", path);
    }
    c.env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

/// Bytes kept per output stream. Longer output keeps its end (where test and build errors are) behind a marker, so
/// a command that prints without end cannot exhaust memory.
const OUTPUT_CAP: usize = 8 * 1024 * 1024;

/// Read a pipe to its end, keeping at most the last `cap` bytes.
async fn read_capped<R: tokio::io::AsyncRead + Unpin>(mut r: R, cap: usize) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut dropped = false;
    loop {
        match r.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > cap.saturating_mul(2) {
                    buf.drain(..buf.len() - cap);
                    dropped = true;
                }
            }
        }
    }
    if buf.len() > cap {
        buf.drain(..buf.len() - cap);
        dropped = true;
    }
    if !dropped {
        return buf;
    }
    // never start in the middle of a UTF-8 character
    let skip = buf.iter().take(3).take_while(|b| (**b & 0xC0) == 0x80).count();
    let mut out = b"[... earlier output left out ...]\n".to_vec();
    out.extend_from_slice(&buf[skip..]);
    out
}

/// Kills a spawned command together with everything it started (`npm test` -> node, `sh -c` -> its children)
/// unless disarmed. Runs on drop too, so a run whose future is dropped leaves no processes behind.
struct TreeKill {
    pid: Option<u32>,
}

impl TreeKill {
    fn kill(&mut self) {
        let Some(pid) = self.pid.take() else { return };
        #[cfg(unix)]
        {
            // the child leads its own process group (`process_group(0)`): signal the whole group
            if let Ok(pgid) = i32::try_from(pid) {
                if pgid > 1 {
                    // SAFETY: plain syscall with a negative pid (= process group); no memory is touched.
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(0x0800_0000)
                .status();
        }
        #[cfg(not(any(unix, windows)))]
        let _ = pid;
    }

    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for TreeKill {
    fn drop(&mut self) {
        self.kill();
    }
}

async fn collect(mut cmd: Command, timeout: Duration, cancel: &CancellationToken) -> Result<ProcOutput, ProcError> {
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn().map_err(|e| ProcError::Spawn(e.to_string()))?;
    let pid = child.id();
    let (out_pipe, err_pipe) = (child.stdout.take(), child.stderr.take());
    let fut = async move {
        let so = async {
            match out_pipe {
                Some(p) => read_capped(p, OUTPUT_CAP).await,
                None => vec![],
            }
        };
        let se = async {
            match err_pipe {
                Some(p) => read_capped(p, OUTPUT_CAP).await,
                None => vec![],
            }
        };
        let (so, se, status) = tokio::join!(so, se, child.wait());
        status.map(|s| (so, se, s))
    };
    tokio::pin!(fut);
    // declared after `fut`: dropped first, so the tree is killed while its leader still exists
    let mut tree = TreeKill { pid };
    let r = tokio::select! {
        _ = cancel.cancelled() => Err(ProcError::Cancelled),
        r = tokio::time::timeout(timeout, &mut fut) => match r {
            Err(_) => Err(ProcError::Timeout),
            Ok(Err(e)) => Err(ProcError::Spawn(e.to_string())),
            Ok(Ok((so, se, status))) => Ok(ProcOutput {
                stdout: String::from_utf8_lossy(&so).into_owned(),
                stderr: String::from_utf8_lossy(&se).into_owned(),
                code: status.code().unwrap_or(-1),
            }),
        },
    };
    match &r {
        // finished on its own: whatever it left running on purpose (closed output) is not ours to stop
        Ok(_) => tree.disarm(),
        Err(_) => tree.kill(),
    }
    r
}

/// Run `program args...` in `cwd` (stdin null, captured output).
pub async fn run_process(program: &Path, args: &[String], cwd: &Path, timeout: Duration, cancel: &CancellationToken) -> Result<ProcOutput, ProcError> {
    let (prog, a) = resolve_invocation(program, args);
    collect(base_command(&prog, &a, cwd), timeout, cancel).await
}

/// Run a command line through the platform shell (`sh -c` / `cmd /C`; `./x.sh` through bash on Windows).
pub async fn run_shell_line(command: &str, cwd: &Path, timeout: Duration, cancel: &CancellationToken) -> Result<ProcOutput, ProcError> {
    let first = command.split_whitespace().next().unwrap_or("");
    let cmd = if cfg!(windows) {
        if first.starts_with("./") && first.ends_with(".sh") {
            let bash = which::which("bash").map_err(|_| ProcError::Spawn("bash not found (needed for shell scripts on Windows)".into()))?;
            base_command(&bash, &["-c".to_string(), command.to_string()], cwd)
        } else {
            base_command(Path::new("cmd"), &["/C".to_string(), command.to_string()], cwd)
        }
    } else {
        base_command(Path::new("sh"), &["-c".to_string(), command.to_string()], cwd)
    };
    collect(cmd, timeout, cancel).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_is_allowlisted() {
        assert!(env_allowed("PATH") && env_allowed("ANTHROPIC_API_KEY") && env_allowed("LC_CTYPE"));
        assert!(!env_allowed("AWS_SECRET_ACCESS_KEY") && !env_allowed("GITHUB_TOKEN") && !env_allowed("NPM_TOKEN"));
    }

    #[test]
    fn augmented_path_adds_user_tool_folders_once() {
        let home = tempfile::tempdir().unwrap();
        let cargo_bin = home.path().join(".cargo").join("bin");
        std::fs::create_dir_all(&cargo_bin).unwrap();
        let short = std::env::join_paths([home.path().join("only")]).unwrap();
        let p = augmented_path_from(Some(&short), Some(home.path()));
        let dirs: Vec<PathBuf> = std::env::split_paths(&p).collect();
        assert_eq!(dirs[0], home.path().join("only"), "the original PATH stays first");
        assert_eq!(dirs.iter().filter(|d| **d == cargo_bin).count(), 1);
        // folders that do not exist are not added
        assert!(!dirs.contains(&home.path().join(".bun").join("bin")));
        // npm, pnpm and Claude Code install folders, as for MCP servers and coding-agent CLIs
        for d in [".npm-global/bin", ".claude/local", ".local/share/pnpm"] {
            std::fs::create_dir_all(home.path().join(d)).unwrap();
        }
        let p3 = augmented_path_from(Some(&short), Some(home.path()));
        let dirs3: Vec<PathBuf> = std::env::split_paths(&p3).collect();
        for d in [".npm-global/bin", ".claude/local", ".local/share/pnpm"] {
            assert!(dirs3.contains(&home.path().join(d)), "{d}");
        }
        // already present: not added twice
        let with = std::env::join_paths([cargo_bin.clone()]).unwrap();
        let p2 = augmented_path_from(Some(&with), Some(home.path()));
        assert_eq!(std::env::split_paths(&p2).filter(|d| *d == cargo_bin).count(), 1);
    }

    /// A tool that only lives in `~/.cargo/bin` (an app started from Finder has a short PATH) is found by the
    /// shell line the test stage runs.
    #[cfg(unix)]
    #[tokio::test]
    async fn shell_line_finds_tools_in_user_folders() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let cargo_bin = home.path().join(".cargo").join("bin");
        std::fs::create_dir_all(&cargo_bin).unwrap();
        let tool = cargo_bin.join("pm-fake-cargo");
        std::fs::write(&tool, "#!/bin/sh\necho fake-cargo-ran\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        // every command gets the augmented PATH, not the short one the app started with
        let base = base_command(Path::new("sh"), &[], home.path());
        let set = base.as_std().get_envs().find(|(k, _)| *k == "PATH").and_then(|(_, v)| v.map(|v| v.to_os_string()));
        assert_eq!(set, Some(augmented_path()));
        let path = augmented_path_from(Some(std::ffi::OsStr::new("/usr/bin:/bin")), Some(home.path()));
        let mut cmd = base_command(Path::new("sh"), &["-c".to_string(), "pm-fake-cargo".to_string()], home.path());
        cmd.env("PATH", path);
        let out = collect(cmd, Duration::from_secs(20), &CancellationToken::new()).await.unwrap();
        assert_eq!((out.stdout.trim(), out.code), ("fake-cargo-ran", 0), "{}", out.stderr);
    }

    #[tokio::test]
    async fn long_output_keeps_its_end_and_whole_characters() {
        let text = "ğ".repeat(40) + "END";
        let r = read_capped(text.as_bytes(), 20).await;
        let s = String::from_utf8(r).expect("valid UTF-8 after the cut");
        assert!(s.starts_with("[... earlier output left out ...]\n") && s.ends_with("ğğEND"), "{s}");
        assert_eq!(read_capped(&b"short"[..], 20).await, b"short");
    }

    /// `true` while a process with this pid exists (zombies included).
    #[cfg(unix)]
    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks for existence.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[cfg(unix)]
    async fn grandchild_is_gone(pidfile: &Path) -> bool {
        let pid: i32 = std::fs::read_to_string(pidfile).expect("pid file").trim().parse().expect("pid");
        for _ in 0..60 {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_and_stop_kill_what_the_command_started() {
        let d = tempfile::tempdir().unwrap();
        // the background sleep keeps the output pipe open: without the group kill it would outlive the run
        let r = run_shell_line("sleep 30 & echo $! > pid1; wait", d.path(), Duration::from_millis(400), &CancellationToken::new()).await;
        assert_eq!(r.unwrap_err(), ProcError::Timeout);
        assert!(grandchild_is_gone(&d.path().join("pid1")).await, "a timed-out command left its children running");

        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            c2.cancel();
        });
        let r = run_shell_line("sleep 30 & echo $! > pid2; wait", d.path(), Duration::from_secs(30), &cancel).await;
        assert_eq!(r.unwrap_err(), ProcError::Cancelled);
        assert!(grandchild_is_gone(&d.path().join("pid2")).await, "a stopped command left its children running");

        let ok = run_shell_line("printf 'hi'; printf 'err' >&2; exit 3", d.path(), Duration::from_secs(10), &CancellationToken::new()).await.unwrap();
        assert_eq!((ok.stdout.as_str(), ok.stderr.as_str(), ok.code), ("hi", "err", 3));
    }

    #[test]
    fn parses_npm_shim() {
        let shim = "\"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*";
        let p = parse_cmd_shim(shim, Path::new("C:/npm")).unwrap();
        assert!(p.to_string_lossy().replace('\\', "/").ends_with("node_modules/@openai/codex/bin/codex.js"));
        assert!(parse_cmd_shim("echo hi", Path::new("C:/npm")).is_none());
    }
}
