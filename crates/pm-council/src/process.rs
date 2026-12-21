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

fn base_command(program: &Path, args: &[String], cwd: &Path) -> Command {
    let mut c = Command::new(program);
    c.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

async fn collect(mut cmd: Command, timeout: Duration, cancel: &CancellationToken) -> Result<ProcOutput, ProcError> {
    let child = cmd.spawn().map_err(|e| ProcError::Spawn(e.to_string()))?;
    let fut = child.wait_with_output();
    tokio::select! {
        _ = cancel.cancelled() => Err(ProcError::Cancelled),
        r = tokio::time::timeout(timeout, fut) => match r {
            Err(_) => Err(ProcError::Timeout),
            Ok(Err(e)) => Err(ProcError::Spawn(e.to_string())),
            Ok(Ok(o)) => Ok(ProcOutput {
                stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
                code: o.status.code().unwrap_or(-1),
            }),
        },
    }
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
    fn parses_npm_shim() {
        let shim = "\"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*";
        let p = parse_cmd_shim(shim, Path::new("C:/npm")).unwrap();
        assert!(p.to_string_lossy().replace('\\', "/").ends_with("node_modules/@openai/codex/bin/codex.js"));
        assert!(parse_cmd_shim("echo hi", Path::new("C:/npm")).is_none());
    }
}
