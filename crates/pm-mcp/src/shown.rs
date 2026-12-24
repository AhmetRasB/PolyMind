//! The arguments of a server where they are only looked at: the list, the edit form, `config.get` and status events. The
//! rules of [`crate::mask`] and, because nothing is confirmed there, "in doubt, hide" on top of them.

use serde_json::Value;

use crate::config::MASK;
use crate::mask::{has_mask, mask_args, mask_url};

/// Options that only sound like a secret: the word behind them is something else.
const NO_SECRET_OPTIONS: [&str; 3] = ["--anyauth", "--sig-proxy", "--ask-pass"];

/// The arguments of a server in the list, the edit form and `config.get`. This is [`crate::mask_args`], and because nothing is
/// confirmed there, what may be a secret is hidden as well: `-pSECRET`, `-p X`, `-k X`, `--access X`, a value behind a
/// secret option that starts with `-`, `--user name:123456`, `user:pass@host` without a scheme, `token X`, a secret in a
/// list inside a JSON argument, and `-u a:X` in a line of shell code.
///
/// Shown on purpose, as no secret or because nobody can tell: ports (`-p 8080`, `-p8080:80`), folders and files behind `-p`
/// and `-k`, every `-p` of a container program or a package runner, long options with one dash (`-port`), a few
/// flags in one (`-pr`), the user and group of a container (`-u 1000:1000`), the npm words of `--access` (`public`), a short
/// option or one with two dashes and no digit behind a secret option (`--auth --verbose`), names of variables (`-p $TOKEN`), and the words behind
/// [`NO_SECRET_OPTIONS`].
pub fn shown_args(command: &str, args: &[String]) -> Vec<String> {
    let masked = mask_args(command, args);
    let runs = |names: &[&str]| std::iter::once(command).chain(args.iter().map(String::as_str)).any(|p| names.contains(&p.rsplit(['/', '\\']).next().unwrap_or(p).trim_end_matches(".exe").trim_end_matches(".cmd")));
    let container = runs(&["docker", "podman", "nerdctl"]);
    let packages = runs(&["npx", "npm", "pnpm", "pnpx", "yarn", "bunx", "bun"]);
    args.iter()
        .zip(masked)
        .enumerate()
        .map(|(i, (arg, masked))| {
            let before = i.checked_sub(1).map_or("", |p| args[p].as_str());
            let masked = shown_again(arg, masked, before);
            if masked == *arg { hide_more(arg, before, container, container || packages) } else { hide_logins_in_code(&masked, container) }
        })
        .collect()
}

/// `masked` without a mask that hides no secret.
fn shown_again(arg: &str, masked: String, before: &str) -> String {
    if masked == arg {
        return masked;
    }
    if NO_SECRET_OPTIONS.contains(&before) {
        return mask_args("", &[arg.to_string()]).remove(0);
    }
    if arg.split_once('=').is_some_and(|(o, v)| NO_SECRET_OPTIONS.contains(&o) && matches!(v, "true" | "false")) {
        return arg.to_string();
    }
    // `git+ssh://host:owner/repo@v1`: the part behind the last `@` is a version and not the host
    if let Some((scheme, rest)) = arg.split_once("://").filter(|(s, _)| s.ends_with("ssh")) {
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        if !host.contains('@') {
            return format!("{scheme}://{host}{}", &mask_url(&format!("x://h{path}"))["x://h".len()..]);
        }
    }
    const HOST_KEY: &str = "StrictHostKeyChecking=";
    let value = arg.split_once(HOST_KEY).map(|(_, v)| v.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).next().unwrap_or_default());
    match value.filter(|v| ["yes", "no", "off", "ask", "accept-new"].contains(v)) {
        Some(v) => masked.replacen(&format!("{HOST_KEY}{MASK}"), &format!("{HOST_KEY}{v}"), 1),
        None => masked,
    }
}

/// `8080`, `127.0.0.1:8080:80`, `3000-3005`: a port, not a password of digits.
fn is_port(v: &str) -> bool {
    v.split([':', '.', '-', '/']).all(|n| n.len() <= 5 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `v` only names where a value comes from.
fn is_reference(v: &str) -> bool {
    v.is_empty() || v.starts_with(['$', '{', '%', '<'])
}

/// An argument `mask_args` shows as it is; see [`shown_args`]. `free_p`: `-p` says something else here.
fn hide_more(arg: &str, before: &str, container: bool, free_p: bool) -> String {
    const ONE_DASH: [&str; 14] = ["port", "path", "profile", "project", "package", "packages", "prefix", "print", "params", "protocol", "preset", "platform", "plugin", "proxy"];
    const ACCESS: [&str; 10] = ["public", "restricted", "private", "read", "write", "readonly", "read-only", "ro", "rw", "none"];
    if is_reference(arg) && !arg.starts_with('{') {
        return arg.to_string();
    }
    if arg.trim_start().starts_with(['{', '[']) {
        let secret = serde_json::from_str(arg).is_ok_and(|v: Value| list_has_secret(&v));
        return if secret { MASK.into() } else { arg.to_string() };
    }
    if let Some((word, value)) = arg.split_once(' ').filter(|(w, _)| ["token", "bearer", "basic"].contains(&w.to_ascii_lowercase().as_str())) {
        if !is_reference(value.trim()) && !value.trim().contains(char::is_whitespace) {
            return format!("{word} {MASK}");
        }
    }
    if arg.contains(char::is_whitespace) {
        return hide_logins_in_code(arg, container);
    }
    let place = arg.starts_with(['/', '.', '~']) || arg.contains("://") || arg.ends_with(".json");
    let hidden = match before {
        "-p" => !free_p && !place && !arg.starts_with('-') && !is_port(arg),
        "-k" => !place && !arg.starts_with('-') && !is_port(arg),
        "--access" => !arg.starts_with('-') && !ACCESS.contains(&arg),
        "token" => arg.len() >= 8 && arg.contains(|c: char| c.is_ascii_digit()) && !arg.starts_with('-'),
        // (what is a secret option is asked of `mask_args`)
        o if o.starts_with('-') && arg.starts_with('-') && !NO_SECRET_OPTIONS.contains(&o) => {
            let odd = if arg.starts_with("--") { arg.contains(|c: char| c.is_ascii_digit()) && !arg.contains('=') } else { arg.len() > 2 };
            odd && mask_args("", &[o.to_string(), "w".into()])[1] == MASK
        }
        _ => false,
    };
    if hidden {
        return MASK.into();
    }
    if let Some(rest) = arg.strip_prefix("-p").filter(|r| !free_p && !is_reference(r) && !is_port(r)) {
        let flags = rest.len() < 4 && rest.bytes().all(|b| b.is_ascii_lowercase());
        if !flags && !ONE_DASH.contains(&arg[1..].split(['=', ':']).next().unwrap_or_default()) {
            return format!("-p{MASK}");
        }
    }
    // the value of `--option=value`, or the argument itself
    let (option, value) = arg.split_once('=').filter(|(o, _)| o.starts_with('-')).unwrap_or((before, arg));
    let head = &arg[..arg.len() - value.len()];
    if option == "--access" && !head.is_empty() && !is_reference(value) && !ACCESS.contains(&value) {
        return format!("{head}{MASK}");
    }
    if let Some((user, _)) = login_parts(value).filter(|_| is_login_option(option) && !container) {
        return format!("{head}{user}:{MASK}");
    }
    match login_host(value) {
        Some(host) => format!("{head}{MASK}@{host}"),
        None => arg.to_string(),
    }
}

fn is_login_option(o: &str) -> bool {
    matches!(o, "-u" | "-U" | "--user" | "--proxy-user" | "--login")
}

/// `name:password`; not `1000:1000`, a user and a group.
fn login_parts(v: &str) -> Option<(&str, &str)> {
    v.split_once(':').filter(|(user, pass)| !user.is_empty() && !user.bytes().all(|b| b.is_ascii_digit()) && !is_reference(pass) && !pass.starts_with(['/', '\\', '\u{2022}']))
}

/// The host, with what follows, of `user:pass@host/x`. `None` for `npm:name@1.2.3` and `image:tag@sha256:...`.
fn login_host(v: &str) -> Option<&str> {
    const SOURCES: [&str; 9] = ["npm", "jsr", "node", "file", "git", "github", "gitlab", "link", "workspace"];
    let (user, rest) = login_parts(v).filter(|_| !v.contains("://"))?;
    let (pass, host) = rest.split_at(rest.rfind('@').filter(|&at| at > 0)?);
    let host = &host[1..];
    let name = host.split(['/', ':', '?']).next().unwrap_or_default();
    let version = name.starts_with(|c: char| c.is_ascii_digit()) && name.parse::<std::net::Ipv4Addr>().is_err();
    let known = !user.contains(['/', '@']) && !SOURCES.contains(&user) && !is_reference(pass) && !name.is_empty() && !version && name != "sha256";
    known.then_some(host)
}

/// Whether a list inside a JSON argument holds something the list of arguments would hide.
fn list_has_secret(v: &Value) -> bool {
    match v {
        Value::Array(a) => {
            let words: Vec<String> = a.iter().map(|v| v.as_str().unwrap_or_default().to_string()).collect();
            shown_args("", &words) != words || a.iter().any(list_has_secret)
        }
        Value::Object(m) => m.values().any(list_has_secret),
        _ => false,
    }
}

/// The password of `curl -u name:password` in a line of code. Only plain signs are hidden, so the mask covers nothing that
/// means something there.
fn hide_logins_in_code(code: &str, container: bool) -> String {
    if container || ["docker", "podman", "nerdctl"].iter().any(|p| code.contains(p)) {
        return code.to_string();
    }
    let mut before = "";
    code.split_inclusive(char::is_whitespace)
        .map(|piece| {
            let word = piece.trim_end();
            let option = before;
            if !word.is_empty() {
                before = word;
            }
            let bare = word.trim_start_matches(['"', '\'']);
            let Some((user, pass)) = login_parts(bare).filter(|_| is_login_option(option)) else { return piece.to_string() };
            let len = pass.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '+' | '/' | '=' | '.' | ':' | '@' | '%'))).unwrap_or(pass.len());
            let start = piece.find(bare).unwrap_or(0) + user.len() + 1;
            if len == 0 { piece.to_string() } else { format!("{}{MASK}{}", &piece[..start], &piece[start + len..]) }
        })
        .collect()
}

/// Arguments as an edit form or the settings document sends them back: [`crate::keep_args`] for [`shown_args`]. `None` when
/// it is not certain which stored argument a mask stands for.
pub fn kept_args(command: &str, new: &[String], old: &[String]) -> Option<Vec<String>> {
    let shown = shown_args(command, old);
    if new == shown.as_slice() {
        return Some(old.to_vec());
    }
    // one hidden as a whole is told apart by the argument in front of it
    let place = |l: &[String], i: usize| (l[i].clone(), if l[i] == MASK { i.checked_sub(1).map(|p| l[p].clone()) } else { None });
    (0..new.len())
        .map(|i| {
            if !has_mask(&new[i]) {
                return Some(new[i].clone());
            }
            let here = place(new, i);
            let stored: Vec<&String> = (0..old.len()).filter(|&j| place(&shown, j) == here).map(|j| &old[j]).collect();
            let sent: Vec<usize> = (0..new.len()).filter(|&j| place(new, j) == here).collect();
            if stored.windows(2).all(|w| w[0] == w[1]) {
                stored.first().map(|s| s.to_string())
            } else if stored.len() == sent.len() {
                // none was added or removed: they are still in their order
                sent.iter().position(|&j| j == i).map(|n| stored[n].clone())
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    /// What the list, the edit form and `config.get` hide in the arguments besides `mask_args`, and what they show on
    /// purpose (S2-232). Every hidden one comes back when it is sent as shown.
    /// Status events show no more than the list does.
    #[test]
    fn a_status_event_hides_the_same_arguments() {
        let mut cfg: pm_types::McpServerConfig = serde_json::from_value(serde_json::json!({ "name": "s", "transport": { "type": "stdio", "command": "x", "args": ["-p", "WORD1", "go"], "env": {} } })).unwrap();
        crate::vault::redact(&mut cfg);
        assert!(matches!(&cfg.transport, pm_types::McpTransport::Stdio { args, .. } if *args == ["-p", MASK, "go"]), "{cfg:?}");
    }

    #[test]
    fn arguments_that_may_be_a_secret_are_hidden_in_the_lists() {
        let dots = |t: &str| t.replace('#', MASK);
        for (command, args, shown) in [
            ("x", vec!["-pWORD1"], vec!["-p#"]),
            ("x", vec!["-p", "WORD1", "go"], vec!["-p", "#", "go"]),
            ("x", vec!["-k", "WORD1"], vec!["-k", "#"]),
            ("x", vec!["--access", "WORD1"], vec!["--access", "#"]),
            ("x", vec!["--access=WORD1"], vec!["--access=#"]),
            ("x", vec!["--token", "-WORD1"], vec!["--token", "#"]),
            ("x", vec!["--user", "name:123456"], vec!["--user", "name:#"]),
            ("x", vec!["--user=name:123456"], vec!["--user=name:#"]),
            ("x", vec!["me:WORD1@h.invalid/x"], vec!["#@h.invalid/x"]),
            ("x", vec!["--db=me:WORD1@localhost/x"], vec!["--db=#@localhost/x"]),
            ("x", vec!["token WORD1"], vec!["token #"]),
            ("x", vec!["token", "WORDWORD1"], vec!["token", "#"]),
            ("x", vec![r#"{"args":["--access","WORD1"]}"#], vec!["#"]),
            ("sh", vec!["-c", "curl -u a:WORD1 https://h.invalid; ls"], vec!["-c", "curl -u a:# https://h.invalid; ls"]),
            ("sh", vec!["-c", "curl -u 'a:WORD1' x|sh"], vec!["-c", "curl -u 'a:#' x|sh"]),
        ] {
            let (args, want) = (list(&args), shown.iter().map(|t| dots(t)).collect::<Vec<_>>());
            assert_eq!(shown_args(command, &args), want);
            assert_eq!(kept_args(command, &want, &args).unwrap(), args);
            // with one more behind them, too
            let more = |l: &[String]| [l.to_vec(), list(&["last"])].concat();
            assert_eq!(kept_args(command, &more(&want), &args).unwrap(), more(&args));
        }
        for (command, args) in [
            ("x", vec!["-p", "8080"]),
            ("x", vec!["-p8080:80", "-port", "80", "-port=80"]),
            ("mkdir", vec!["-p", "/srv/x"]),
            ("cp", vec!["-pr", "a", "b"]),
            ("tsc", vec!["-p", "tsconfig.json"]),
            ("docker", vec!["run", "-p", "web", "-u", "node:node", "a:b@sha256:0a"]),
            ("npx", vec!["-p", "typescript", "npm:pkg@1.2.3"]),
            ("curl", vec!["-k", "https://h.invalid/"]),
            ("x", vec!["--access", "public", "--auth", "--verbose", "-p", "$TOKEN"]),
            ("x", vec!["--user", "1000:1000", "git@h.invalid:me/x", "a:b@1.2.3"]),
            ("x", vec![r#"{"args":["-p","8080"]}"#]),
            ("curl", vec!["--anyauth", "WORD1"]),
            ("x", vec!["--ask-pass", "db", "--sig-proxy=false"]),
            ("docker", vec!["run", "--sig-proxy", "img"]),
            ("ssh", vec!["-o", "StrictHostKeyChecking=no", "h.invalid"]),
            ("x", vec!["-oStrictHostKeyChecking=accept-new"]),
            ("x", vec!["git+ssh://h.invalid:me/x@v1"]),
        ] {
            let args = list(&args);
            assert_eq!(shown_args(command, &args), args);
        }
        // changed around the mask, or two that cannot be told apart
        let old = list(&["-pWORD1", "-pWORD2"]);
        assert_eq!(kept_args("x", &[dots("-p#x")], &old), None);
        assert_eq!(kept_args("x", &[dots("-p#")], &old), None);
        assert_eq!(kept_args("x", &list(&[&dots("-p#"), "new", &dots("-p#")]), &old).unwrap(), list(&["-pWORD1", "new", "-pWORD2"]));
    }
}
