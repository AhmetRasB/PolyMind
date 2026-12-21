//! Environment allow-list for child processes (bash tool).
//!
//! Children do NOT inherit the parent environment. Cloud keys, `GITHUB_TOKEN`, `*_API_KEY` and friends
//! stay out of anything the model can run (`env`, `printenv`, `echo $X`, `Get-ChildItem Env:`), and
//! variables that change what programs execute (`LD_PRELOAD`, `NODE_OPTIONS`, `GIT_EXTERNAL_DIFF`,
//! `PYTHONSTARTUP`, `RIPGREP_CONFIG_PATH`, `LESSOPEN`, ...) are dropped as well.
//!
//! Only the variables below (plus `LC_*` / `XDG_*` and whatever the user adds through
//! `ToolsConfig::env_passthrough`) are forwarded. Documented in `docs/` / ARCHITECTURE security notes.

use std::ffi::OsString;

/// Names are matched case-insensitively (Windows env names are case-insensitive).
const ALLOW: &[&str] = &[
    // core
    "PATH", "PATHEXT", "HOME", "USER", "USERNAME", "LOGNAME", "USERPROFILE", "HOMEDRIVE", "HOMEPATH", "TEMP", "TMP", "TMPDIR",
    "LANG", "LANGUAGE", "TZ", "SHELL", "TERM", "COLORTERM", "NO_COLOR", "COLUMNS", "LINES",
    // Windows
    "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)",
    "PROGRAMW6432", "COMMONPROGRAMFILES", "COMMONPROGRAMFILES(X86)", "COMMONPROGRAMW6432", "ALLUSERSPROFILE", "PUBLIC", "COMPUTERNAME",
    "USERDOMAIN", "OS", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS", "PSMODULEPATH", "MSYSTEM", "MSYS", "CHERE_INVOKING",
    // desktop session (GUI tools, xdg-open)
    "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS",
    // toolchain locations (no secrets)
    "CARGO_HOME", "RUSTUP_HOME", "JAVA_HOME", "GOPATH", "GOROOT", "GOBIN", "NVM_DIR", "NVM_BIN", "VOLTA_HOME", "PNPM_HOME", "DOTNET_ROOT",
    "ANDROID_HOME", "ANDROID_SDK_ROOT", "CONDA_PREFIX", "VIRTUAL_ENV", "PYENV_ROOT", "HOMEBREW_PREFIX",
    // TLS / proxy configuration for corporate networks
    "SSL_CERT_FILE", "SSL_CERT_DIR", "NODE_EXTRA_CA_CERTS", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "ALL_PROXY",
];

pub fn is_allowed(name: &str, extra: &[String]) -> bool {
    let up = name.to_ascii_uppercase();
    up.starts_with("LC_") || up.starts_with("XDG_") || ALLOW.contains(&up.as_str()) || extra.iter().any(|e| e.eq_ignore_ascii_case(name))
}

/// The allow-listed subset of the current process environment.
pub fn scrubbed_env(extra: &[String]) -> Vec<(OsString, OsString)> {
    std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(|k| is_allowed(k, extra))).collect()
}

/// Replace the environment of `cmd` with the scrubbed one.
pub fn apply(cmd: &mut tokio::process::Command, extra: &[String]) {
    cmd.env_clear();
    for (k, v) in scrubbed_env(extra) {
        cmd.env(k, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_list() {
        let none: Vec<String> = vec![];
        for ok in ["PATH", "Path", "SystemRoot", "ComSpec", "LC_ALL", "XDG_CONFIG_HOME", "LOCALAPPDATA", "CARGO_HOME"] {
            assert!(is_allowed(ok, &none), "{ok}");
        }
        for bad in [
            "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GITHUB_TOKEN", "AWS_SECRET_ACCESS_KEY", "NODE_OPTIONS", "LD_PRELOAD", "GIT_EXTERNAL_DIFF",
            "GIT_SSH_COMMAND", "PYTHONSTARTUP", "RIPGREP_CONFIG_PATH", "LESSOPEN", "SSH_AUTH_SOCK", "NPM_TOKEN",
        ] {
            assert!(!is_allowed(bad, &none), "{bad}");
        }
        assert!(is_allowed("MY_TOOL_HOME", &["my_tool_home".to_string()]));
    }

    #[test]
    fn secrets_are_not_forwarded() {
        // SAFETY of test: unique variable name, only read back through our filter.
        std::env::set_var("POLYMIND_TEST_SECRET_API_KEY", "s3cr3t");
        let env = scrubbed_env(&[]);
        assert!(!env.iter().any(|(k, _)| k.to_string_lossy() == "POLYMIND_TEST_SECRET_API_KEY"));
        assert!(env.iter().any(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case("PATH")));
    }
}
