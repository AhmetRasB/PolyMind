//! Config import (Claude Desktop / Cursor / Cline / VS Code), catalog parsing
//! and `{PLACEHOLDER}` substitution.

use std::collections::BTreeMap;

use pm_remote_proto::names::valid_name;
pub use pm_remote_proto::names::is_hidden_char;
use pm_types::{McpCatalogEntry, McpServerConfig, McpTransport, PmError, PmResult};
use serde_json::Value;

use crate::mask::{address_has_placeholder, args_have_placeholder, has_mask, is_placeholder};
use crate::naming::same_prefix;

const CATALOG_JSON: &str = include_str!("../../../catalog/mcp.json");

pub fn parse_catalog(json: &str) -> Vec<McpCatalogEntry> {
    match serde_json::from_str::<Vec<McpCatalogEntry>>(json) {
        Ok(v) => v,
        Err(e) => {
            tracing::error!("catalog/mcp.json is invalid: {e}");
            Vec::new()
        }
    }
}

pub fn builtin_catalog() -> Vec<McpCatalogEntry> {
    parse_catalog(CATALOG_JSON)
}

pub fn builtin_catalog_json() -> &'static str {
    CATALOG_JSON
}

// ------------------------------------------------------------ placeholders

/// Replace every declared `{PARAM}` in one pass: a value that itself contains `{OTHER}` is inserted literally and never
/// expanded again. Braces that do not name a declared param stay as they are.
fn subst(s: &str, params: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match tail[1..].find('}').map(|j| &tail[1..1 + j]).and_then(|k| params.get(k).map(|v| (k, v))) {
            Some((k, v)) => {
                out.push_str(v);
                rest = &tail[k.len() + 2..];
            }
            None => {
                out.push('{');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_optional(desc: &str) -> bool {
    desc.trim_start().to_ascii_lowercase().starts_with("(optional)")
}

/// Build a server config out of a catalog entry, substituting `{PARAM}` placeholders
/// in args / env values / url / headers. Missing required params are an error;
/// params whose description starts with "(optional)" become empty (and an argument
/// that is exactly an optional placeholder is dropped).
pub fn config_from_catalog(entry: &McpCatalogEntry, given: &BTreeMap<String, String>) -> PmResult<McpServerConfig> {
    let mut params: BTreeMap<String, String> = BTreeMap::new();
    for (k, desc) in &entry.params {
        match given.get(k).map(|v| v.trim()).filter(|v| !v.is_empty()) {
            Some(v) => {
                params.insert(k.clone(), v.to_string());
            }
            None if is_optional(desc) => {
                params.insert(k.clone(), String::new());
            }
            None => {
                return Err(PmError::Invalid(format!("missing parameter {k} ({desc})")));
            }
        }
    }
    let transport = match &entry.transport {
        McpTransport::Stdio { command, args, env } => {
            let args = args
                .iter()
                .filter_map(|a| {
                    let s = subst(a, &params);
                    // drop args that were nothing but an empty optional placeholder
                    if s.is_empty() && !a.is_empty() {
                        None
                    } else {
                        Some(s)
                    }
                })
                .collect();
            let env = env
                .iter()
                .map(|(k, v)| (k.clone(), subst(v, &params)))
                .filter(|(_, v)| !v.is_empty())
                .collect();
            McpTransport::Stdio { command: subst(command, &params), args, env }
        }
        McpTransport::StreamableHttp { url, headers } => McpTransport::StreamableHttp {
            url: subst(url, &params),
            headers: headers
                .iter()
                .map(|(k, v)| (k.clone(), subst(v, &params)))
                .filter(|(_, v)| !v.is_empty())
                .collect(),
        },
        McpTransport::Sse { url, headers } => McpTransport::Sse {
            url: subst(url, &params),
            headers: headers
                .iter()
                .map(|(k, v)| (k.clone(), subst(v, &params)))
                .filter(|(_, v)| !v.is_empty())
                .collect(),
        },
    };
    Ok(McpServerConfig {
        name: entry.id.clone(),
        transport,
        enabled: true,
        auto_approve: vec![],
        timeout_secs: None,
        catalog_id: Some(entry.id.clone()),
    })
}

// ------------------------------------------------------------------ import

fn str_map(v: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(Value::Object(m)) = v {
        for (k, val) in m {
            let s = match val {
                Value::String(s) => s.clone(),
                Value::Null => continue,
                other => other.to_string(),
            };
            out.insert(k.clone(), s);
        }
    }
    out
}

fn str_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| match x {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect(),
        _ => vec![],
    }
}

/// Why a server of an import cannot be used. The text is English and shows hidden characters escaped; [`Self::code`]
/// is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadServer {
    EmptyName,
    /// The name, as written in the JSON.
    HiddenName(String),
    NotAnObject(String),
    NoCommandOrUrl(String),
    /// The name, cut to [`SERVER_NAME_MAX`] characters.
    LongName(String),
    /// Another server has this name; spaces around a name do not count.
    DuplicateName(String),
    /// The tools of another server would have the same names: the two differ only in signs a tool name cannot have.
    SimilarName {
        name: String,
        other: String,
    },
    /// The address is not `http(s)://host`.
    BadAddress(String),
    /// The address is longer than [`ADDRESS_MAX`].
    LongAddress(String),
    /// A value is the mask Polymind shows instead of a secret, so the real one is missing.
    MaskedValue(String),
    /// The timeout is not between 1 and [`TIMEOUT_MAX`].
    BadTimeout(String),
    /// Not one server but a whole list of them that is not read, because the JSON has another list too.
    IgnoredList {
        ignored: &'static str,
        read: &'static str,
    },
}

/// Longest address of a server, in bytes.
pub const ADDRESS_MAX: usize = 4096;

/// Longest time one tool call may take, in seconds (a day).
pub const TIMEOUT_MAX: u64 = 86_400;

/// Longest name of a new server, in characters.
pub const SERVER_NAME_MAX: usize = 80;

impl BadServer {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyName => "server_name_empty",
            Self::HiddenName(_) => "server_name_hidden",
            Self::NotAnObject(_) => "server_not_object",
            Self::NoCommandOrUrl(_) => "server_no_command_or_url",
            Self::LongName(_) => "server_name_too_long",
            Self::DuplicateName(_) => "server_name_duplicate",
            Self::SimilarName { .. } => "server_name_similar",
            Self::BadAddress(_) => "server_bad_address",
            Self::LongAddress(_) => "server_address_too_long",
            Self::MaskedValue(_) => "MCP_VALUE_NEEDED",
            Self::BadTimeout(_) => "server_bad_timeout",
            Self::IgnoredList { .. } => "server_list_ignored",
        }
    }
}

impl std::fmt::Display for BadServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("a server in the JSON has an empty name"),
            Self::HiddenName(n) => write!(f, "server '{}': the name contains hidden characters; rename it", escape_hidden(n)),
            Self::NotAnObject(n) => write!(f, "server '{n}': expected an object"),
            Self::NoCommandOrUrl(n) => write!(f, "server '{n}': needs either `command` or `url`"),
            Self::LongName(n) => write!(f, "the name of the server '{n}…' is too long ({SERVER_NAME_MAX} characters at most)"),
            Self::DuplicateName(n) => write!(f, "there is already a tool server named '{n}'"),
            Self::SimilarName { name, other } => {
                write!(f, "the name '{}' is too close to '{}': their tools would have the same names. Choose a name that differs in the letters a-z, digits or '-'", escape_hidden(name), escape_hidden(other))
            }
            Self::BadAddress(n) => write!(f, "server '{n}': the address must start with https:// or http:// and name a host"),
            Self::LongAddress(n) => write!(f, "server '{n}': the address is too long ({ADDRESS_MAX} characters at most)"),
            Self::MaskedValue(n) => write!(f, "server '{n}': a value is hidden ({MASK}); enter the real value"),
            Self::BadTimeout(n) => write!(f, "server '{n}': the timeout must be between 1 and {TIMEOUT_MAX} seconds"),
            Self::IgnoredList { ignored, read } => write!(f, "the servers in `{ignored}` are not imported: the JSON also has `{read}`, and only that list is read"),
        }
    }
}

impl From<BadServer> for PmError {
    fn from(e: BadServer) -> Self {
        PmError::Invalid(e.to_string())
    }
}

/// `s` with every hidden character written out (`\u{202E}`).
pub fn escape_hidden(s: &str) -> String {
    s.chars().map(|c| if is_hidden_char(c) { format!("\\u{{{:04X}}}", c as u32) } else { c.to_string() }).collect()
}

/// Refuse the name of a new server when it is empty, too long, or nobody can read it (the shared name rule,
/// `pm_remote_proto::names`). Spaces around the name do not count: saving removes them.
pub fn check_name(name: &str) -> Result<(), BadServer> {
    let name = name.trim();
    if name.is_empty() {
        return Err(BadServer::EmptyName);
    }
    if valid_name(name, usize::MAX).is_none() {
        return Err(BadServer::HiddenName(name.chars().take(SERVER_NAME_MAX).collect()));
    }
    if name.chars().count() > SERVER_NAME_MAX {
        return Err(BadServer::LongName(name.chars().take(SERVER_NAME_MAX).collect()));
    }
    Ok(())
}

/// Refuse the name of a new server when its tools would have the names of those of another one (`my srv` and `my_srv`): an
/// approval of a tool must never count for the tool of another server. `others` may contain the name itself.
pub fn check_distinct<'a>(name: &str, others: impl IntoIterator<Item = &'a str>) -> Result<(), BadServer> {
    let name = name.trim();
    match others.into_iter().map(str::trim).find(|o| *o != name && same_prefix(o, name)) {
        Some(other) => Err(BadServer::SimilarName { name: name.into(), other: other.into() }),
        None => Ok(()),
    }
}

/// Refuse settings that are never saved: the mask shown instead of a secret, and an address no server can have. What `old`,
/// the saved server of that name, has already may stay.
pub fn check_settings(new: &McpServerConfig, old: Option<&McpServerConfig>) -> Result<(), BadServer> {
    if holds_mask(&new.transport) && old.is_none_or(|o| o.transport != new.transport) {
        return Err(BadServer::MaskedValue(new.name.clone()));
    }
    if let McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. } = &new.transport {
        let kept = old.is_some_and(|o| matches!(&o.transport, McpTransport::StreamableHttp { url: u, .. } | McpTransport::Sse { url: u, .. } if u == url));
        if !kept {
            check_address(&new.name, url)?;
        }
    }
    Ok(())
}

/// Shown instead of a secret. A form that sends it back means "unchanged"; it is never saved as a value.
pub const MASK: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// Whether any setting of `t` holds the mask instead of its value (see [`has_mask`]).
fn holds_mask(t: &McpTransport) -> bool {
    match t {
        McpTransport::Stdio { command, args, env } => has_mask(command) || args.iter().chain(env.values()).any(|v| has_mask(v)),
        McpTransport::StreamableHttp { url, headers } | McpTransport::Sse { url, headers } => has_mask(url) || headers.values().any(|v| has_mask(v)),
    }
}

/// Whether an imported setting stands for a hidden value, in any way it is written ([`is_placeholder`]).
fn holds_placeholder(t: &McpTransport) -> bool {
    let values = match t {
        McpTransport::Stdio { env, .. } => env,
        McpTransport::StreamableHttp { headers, .. } | McpTransport::Sse { headers, .. } => headers,
    };
    holds_mask(t) || values.values().any(|v| is_placeholder(v)) || has_placeholder_argument(t)
}

/// Whether an argument or a part of the address stands for a hidden value (`--token ***`, `?token=[redacted]`).
pub fn has_placeholder_argument(t: &McpTransport) -> bool {
    match t {
        McpTransport::Stdio { args, .. } => args_have_placeholder(args),
        McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. } => address_has_placeholder(url),
    }
}

/// `http(s)://` with a host (and a port that exists), and no space or hidden character.
fn is_web_address(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://").filter(|(s, _)| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https")) else { return false };
    let authority = &rest[..rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len())];
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (known, port) = match host.strip_prefix('[') {
        Some(v6) => match v6.split_once(']') {
            Some((ip, port)) => (ip.parse::<std::net::Ipv6Addr>().is_ok(), port),
            None => (false, ""),
        },
        None => {
            let (name, port) = host.split_at(host.find(':').unwrap_or(host.len()));
            (!name.is_empty() && !name.contains(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric() && !matches!(c, '-' | '.' | '_')), port)
        }
    };
    let port_ok = port.is_empty() || port.strip_prefix(':').is_some_and(|p| p.is_empty() || (p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok()));
    known && port_ok && !url.chars().any(|c| c.is_whitespace() || is_hidden_char(c))
}

/// Refuse an address no server can have. `name` is the server it is for.
pub fn check_address(name: &str, url: &str) -> Result<(), BadServer> {
    if url.len() > ADDRESS_MAX {
        Err(BadServer::LongAddress(name.into()))
    } else if !is_web_address(url) {
        Err(BadServer::BadAddress(name.into()))
    } else {
        Ok(())
    }
}

/// The settings of an import entry that `parse_one` does not use for a server of this kind, so that a review can name
/// them (`cwd`, `envFile`, a `url` beside a `command`, `disabled: "yes"`, `type: "stdio"` with only an address). Empty ones
/// do not count, but a variable or header with the value `null` does (`env.KEY`): it is left out. The approvals of the
/// entry are not named: a review lists them on their own.
fn ignored_settings(v: &Value, t: &McpTransport) -> Vec<String> {
    let Some(obj) = v.as_object() else { return vec![] };
    let mut used: Vec<&str> = vec![];
    // the first of these names that is there is the one that is read
    let mut first = |names: &[&'static str], fits: &dyn Fn(&Value) -> bool| {
        if let Some((k, v)) = names.iter().find_map(|k| obj.get(*k).map(|v| (*k, v))) {
            if fits(v) {
                used.push(k);
            }
        }
    };
    let kinds: &[&str] = match t {
        McpTransport::Stdio { .. } => &["stdio", "local"],
        McpTransport::StreamableHttp { .. } => &WEB_KINDS,
        McpTransport::Sse { .. } => &["sse"],
    };
    first(&["type", "transport", "transportType"], &|v| v.as_str().is_some_and(|k| kinds.contains(&kind_of(k).as_str())));
    first(&["autoApprove", "alwaysAllow"], &|_| true);
    first(&["disabled"], &Value::is_boolean);
    first(&["enabled"], &Value::is_boolean);
    first(&["timeout"], &Value::is_u64);
    match t {
        McpTransport::Stdio { .. } => {
            first(&["command"], &|_| true);
            first(&["args"], &Value::is_array);
            first(&["env", "environment"], &Value::is_object);
        }
        McpTransport::StreamableHttp { .. } | McpTransport::Sse { .. } => {
            first(&["url", "serverUrl", "httpUrl"], &|_| true);
            first(&["headers"], &Value::is_object);
        }
    }
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    };
    let unused = obj.iter().filter(|(k, v)| !used.contains(&k.as_str()) && !empty(v)).map(|(k, _)| k.clone());
    let left_out = used.iter().filter(|k| ["env", "environment", "headers"].contains(k)).flat_map(|k| {
        let names = obj[*k].as_object().into_iter().flatten().filter(|(_, v)| v.is_null());
        names.map(move |(name, _)| format!("{k}.{name}"))
    });
    unused.chain(left_out).collect()
}

/// The names of the HTTP transport, as [`kind_of`] gives them.
const WEB_KINDS: [&str; 4] = ["streamablehttp", "http", "streamable", "remote"];

/// A `type` as it is compared: `streamable-http`, `streamableHttp` and `streamable_http` are the same.
fn kind_of(ty: &str) -> String {
    ty.to_ascii_lowercase().replace(['-', '_'], "")
}

fn parse_one(name: &str, v: &Value) -> Result<McpServerConfig, BadServer> {
    // Checked here, before anything is saved: a blank name failing later would leave half of the import applied.
    let name = name.trim();
    check_name(name)?;
    let obj = v.as_object().ok_or_else(|| BadServer::NotAnObject(name.into()))?;
    let ty = obj
        .get("type")
        .or_else(|| obj.get("transport"))
        .or_else(|| obj.get("transportType"))
        .and_then(|t| t.as_str())
        .map(kind_of);

    // `command` may be a string, or (opencode style) an array [cmd, ...args].
    let (command, mut args) = match obj.get("command") {
        Some(Value::String(s)) if !s.trim().is_empty() => (Some(s.trim().to_string()), str_list(obj.get("args"))),
        Some(Value::Array(a)) if !a.is_empty() => {
            let all = str_list(Some(&Value::Array(a.clone())));
            let mut it = all.into_iter();
            let c = it.next();
            let mut rest: Vec<String> = it.collect();
            rest.extend(str_list(obj.get("args")));
            (c, rest)
        }
        _ => (None, str_list(obj.get("args"))),
    };
    let url = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .or_else(|| obj.get("httpUrl"))
        .and_then(|u| u.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let transport = match (ty.as_deref(), command, url) {
        (Some("stdio"), Some(command), _) | (None, Some(command), _) => {
            McpTransport::Stdio { command, args: std::mem::take(&mut args), env: str_map(obj.get("env").or_else(|| obj.get("environment"))) }
        }
        (Some("sse"), _, Some(url)) => McpTransport::Sse { url, headers: str_map(obj.get("headers")) },
        (Some("streamablehttp" | "http" | "streamable" | "remote"), _, Some(url)) | (None, None, Some(url)) => {
            McpTransport::StreamableHttp { url, headers: str_map(obj.get("headers")) }
        }
        (Some(other), Some(command), _) if other != "sse" => {
            // unknown type (opencode `local`, ...) but a command is present: treat as stdio
            McpTransport::Stdio { command, args: std::mem::take(&mut args), env: str_map(obj.get("env").or_else(|| obj.get("environment"))) }
        }
        (Some(_), None, Some(url)) => McpTransport::StreamableHttp { url, headers: str_map(obj.get("headers")) },
        _ => {
            return Err(BadServer::NoCommandOrUrl(name.into()));
        }
    };
    if holds_placeholder(&transport) {
        return Err(BadServer::MaskedValue(name.into()));
    }
    if let McpTransport::StreamableHttp { url, .. } | McpTransport::Sse { url, .. } = &transport {
        check_address(name, url)?;
    }

    let disabled = obj.get("disabled").and_then(|d| d.as_bool()).unwrap_or(false);
    let enabled_flag = obj.get("enabled").and_then(|d| d.as_bool()).unwrap_or(true);
    // Cline: timeout in seconds. Some tools use milliseconds (>= 1000 and not obviously seconds).
    let timeout_secs = obj.get("timeout").and_then(|t| t.as_u64()).map(|t| if t >= 10_000 { t / 1000 } else { t });
    if timeout_secs.is_some_and(|t| !(1..=TIMEOUT_MAX).contains(&t)) {
        return Err(BadServer::BadTimeout(name.into()));
    }
    Ok(McpServerConfig {
        name: name.to_string(),
        transport,
        enabled: !disabled && enabled_flag,
        auto_approve: str_list(obj.get("autoApprove").or_else(|| obj.get("alwaysAllow"))),
        timeout_secs,
        catalog_id: None,
    })
}

/// Parse the common `{"mcpServers": {...}}` / `{"servers": {...}}` formats
/// (also `{"mcp": {...}}`, `{"mcp": {"servers": {...}}}` and a bare name -> config map). One server that cannot be used fails the whole import.
pub fn parse_import(json: &str) -> PmResult<Vec<McpServerConfig>> {
    Ok(parse_import_each(json)?.into_iter().map(|(_, r)| r).collect::<Result<Vec<_>, _>>()?)
}

type Servers = serde_json::Map<String, Value>;

/// Where the servers of an import may be, in the order in which they count.
const LISTS: [&str; 6] = ["mcpServers", "servers", "mcp_servers", "mcp.servers", "mcp.mcpServers", "mcp"];

/// Whether a server is described here, and not a list of servers: it says what to run or where to connect to.
fn describes_server(o: &Servers) -> bool {
    ["command", "url", "serverUrl", "httpUrl"].iter().any(|k| o.get(*k).is_some_and(|v| v.is_string() || v.is_array()))
}

/// The list at `place` (one of [`LISTS`]), as far as it is one.
fn list_at(root: &Value, place: &str) -> Option<Servers> {
    let nested = |k: &str| root.get("mcp")?.get(k)?.as_object().filter(|o| !describes_server(o));
    if let Some(k) = place.strip_prefix("mcp.") {
        return nested(k).cloned();
    }
    let mut list = root.get(place)?.as_object()?.clone();
    let inner: Vec<&str> = ["servers", "mcpServers"].into_iter().filter(|k| place == "mcp" && nested(k).is_some()).collect();
    if !inner.is_empty() {
        // beside a list of its own, `mcp` holds other settings; only what describes a server is one
        list.retain(|k, v| !inner.contains(&k.as_str()) && v.as_object().is_some_and(describes_server));
    }
    Some(list)
}

/// Every list with something in it, the one that is read first.
fn filled_lists(root: &Value) -> impl Iterator<Item = (&'static str, Servers)> + '_ {
    LISTS.into_iter().filter_map(|k| list_at(root, k).filter(|l| !l.is_empty()).map(|l| (k, l)))
}

/// The list of servers an import reads, and where it is: the first one that has something in it. `None`: there is none, or
/// the whole JSON is the list.
pub fn server_list(root: &Value) -> Option<(&'static str, Servers)> {
    filled_lists(root).next()
}

/// The lists of servers that an import does not read, because another one counts first.
pub fn ignored_lists(root: &Value) -> Vec<BadServer> {
    let mut there = filled_lists(root).map(|(k, _)| k);
    let Some(read) = there.next() else { return vec![] };
    there.map(|ignored| BadServer::IgnoredList { ignored, read }).collect()
}

/// One server of an import.
#[derive(Debug, Clone)]
pub struct ImportedServer {
    /// The name as written.
    pub name: String,
    /// The config, or what is wrong with it.
    pub config: Result<McpServerConfig, BadServer>,
    /// Names of its settings that have no effect here.
    pub ignored: Vec<String>,
}

/// [`parse_import`], with each server judged on its own: its name as written and the config or what is wrong with it.
pub fn parse_import_each(json: &str) -> PmResult<Vec<(String, Result<McpServerConfig, BadServer>)>> {
    Ok(parse_import_full(json)?.into_iter().map(|s| (s.name, s.config)).collect())
}

/// [`parse_import_each`], with the settings the import ignores.
pub fn parse_import_full(json: &str) -> PmResult<Vec<ImportedServer>> {
    let root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}'))?;
    let obj = root
        .as_object()
        .ok_or_else(|| PmError::Invalid("expected a JSON object".into()))?;
    let servers: Servers = if let Some((_, list)) = server_list(&root) {
        list
    } else if LISTS.iter().any(|k| list_at(&root, k).is_some()) {
        // (they are all empty)
        Servers::new()
    } else if obj.values().all(|v| v.is_object()) && !obj.is_empty() {
        obj.clone()
    } else {
        return Err(PmError::Invalid("no `mcpServers` / `servers` object found".into()));
    };
    let mut out: Vec<ImportedServer> = servers
        .iter()
        .map(|(name, v)| {
            let config = parse_one(name, v);
            let ignored = config.as_ref().map(|c| ignored_settings(v, &c.transport)).unwrap_or_default();
            ImportedServer { name: name.clone(), config, ignored }
        })
        .collect();
    // Two names that differ only by the spaces around them are one server: the one written without spaces counts, else
    // the first.
    for i in 0..out.len() {
        let Ok(c) = &out[i].config else { continue };
        let name = c.name.clone();
        let same = |o: &ImportedServer| o.config.as_ref().is_ok_and(|c| c.name == name);
        let kept = out.iter().position(|o| same(o) && o.name == name).or_else(|| out.iter().position(same));
        if kept != Some(i) {
            out[i].config = Err(BadServer::DuplicateName(name));
        }
    }
    // Of two names that give the same tool names only the first is taken.
    for i in 1..out.len() {
        let Ok(c) = &out[i].config else { continue };
        let earlier = out[..i].iter().filter_map(|o| o.config.as_ref().ok()).map(|c| c.name.as_str());
        if let Err(why) = check_distinct(&c.name, earlier) {
            out[i].config = Err(why);
        }
    }
    if out.is_empty() {
        return Err(PmError::Invalid("no servers found in JSON".into()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mask_url, mask_urls_in};

    #[test]
    fn secrets_in_addresses_are_masked() {
        let m = MASK;
        for (raw, shown) in [
            ("https://user:pw@example.test/mcp?api_key=zzz&x=1", format!("https://{m}@example.test/mcp?api_key={m}&x=1")),
            ("https://only-a-token@example.test", format!("https://{m}@example.test")),
            ("https://a:b@c@example.test/", format!("https://{m}@example.test/")),
            ("https://example.test/mcp?x=1#access_token=zzz", format!("https://example.test/mcp?x=1#access_token={m}")),
            ("https://example.test/a?api%5Fkey=zzz&sig=q", format!("https://example.test/a?api%5Fkey={m}&sig={m}")),
            ("https://example.test/@scope/pkg?project_ref=abc", "https://example.test/@scope/pkg?project_ref=abc".into()),
            ("http://127.0.0.1:9/mcp", "http://127.0.0.1:9/mcp".into()),
        ] {
            assert_eq!(mask_url(raw), shown);
            assert_eq!(mask_url(&shown), shown, "masking twice changes nothing");
        }
        assert_eq!(mask_urls_in("error for url (https://u:p@h/x?token=t): refused, see http://h/y"), format!("error for url (https://{m}@h/x?token={m}): refused, see http://h/y"));
        assert_eq!(mask_urls_in("curl https://h/?token=a;rm -rf x"), format!("curl https://h/?token={m};rm -rf x"), "a mask never hides a second command");
        assert_eq!(mask_urls_in("no address: a@b"), "no address: a@b");
    }

    #[test]
    fn one_bad_server_does_not_hide_the_others() {
        let j = serde_json::json!({ "mcpServers": { "good": { "command": "echo" }, "b\u{202E}d": { "command": "echo" }, "none": {}, "text": 5 } }).to_string();
        let each = parse_import_each(&j).unwrap();
        let of = |n: &str| each.iter().find(|(k, _)| k == n).unwrap().1.clone();
        assert_eq!(of("good").unwrap().name, "good");
        assert_eq!(of("b\u{202E}d").unwrap_err().code(), "server_name_hidden");
        assert_eq!(of("none").unwrap_err().code(), "server_no_command_or_url");
        assert_eq!(of("text").unwrap_err().code(), "server_not_object");
        assert!(parse_import(&j).is_err());
    }

    #[test]
    fn names_with_hidden_characters_are_refused() {
        let fine = "\u{2764}\u{FE0F} notlar";
        assert_eq!(check_name(fine), Ok(()), "an emoji is no hidden character");
        assert!(check_name("\u{0301}").is_err(), "an accent alone is no name");
        assert_eq!(check_name("  "), Err(BadServer::EmptyName));
        for bad in ["evil\u{202E}exe.txt", "ctl\u{7}name", "zero\u{200B}width", "a\u{3164}b", "a\u{AD}b", "a\u{34F}b", "a\u{2028}b", "a\u{E0020}b", "a\u{E0041}b", "a\u{FE0F}b"] {
            let j = serde_json::json!({ "mcpServers": { bad: { "command": "echo" } } }).to_string();
            let e = parse_import(&j).unwrap_err().to_string();
            assert!(e.contains("hidden characters") && !e.chars().any(is_hidden_char), "{e}");
        }
        assert_eq!(parse_import(r#"{"mcpServers":{"İstanbul ışık":{"command":"echo"}}}"#).unwrap()[0].name, "İstanbul ışık");
    }

    /// The list used to be a copy that missed some characters.
    #[test]
    fn names_follow_the_shared_rule() {
        for c in ['\u{FFFC}', '\u{1D173}', '\u{FDD0}', '\u{13430}', '\u{1BCA0}', '\u{200C}'] {
            assert!(is_hidden_char(c));
            for name in [format!("a{c}b"), c.to_string()] {
                assert_eq!(check_name(&name), Err(BadServer::HiddenName(name.clone())), "{name:?}");
            }
        }
        assert_eq!(check_name("👩\u{200D}💻 notlar"), Ok(()));
        assert_eq!(check_name(&"ş".repeat(SERVER_NAME_MAX)), Ok(()));
        assert_eq!(check_name(&"ş".repeat(SERVER_NAME_MAX + 1)).unwrap_err().code(), "server_name_too_long");
    }

    #[test]
    fn names_that_differ_by_spaces_are_one_server() {
        for doc in [r#"{"mcpServers":{"dup":{"command":"one"}," dup ":{"command":"two"}}}"#, r#"{"mcpServers":{" dup ":{"command":"two"},"dup":{"command":"one"}}}"#] {
            let each = parse_import_each(doc).unwrap();
            let of = |n: &str| each.iter().find(|(k, _)| k == n).unwrap().1.clone();
            assert!(matches!(of("dup").unwrap().transport, McpTransport::Stdio { command, .. } if command == "one"));
            assert_eq!(of(" dup "), Err(BadServer::DuplicateName("dup".into())));
            assert!(parse_import(doc).is_err());
        }
        let each = parse_import_each(r#"{"mcpServers":{" d":{"command":"x"},"d ":{"command":"y"}}}"#).unwrap();
        assert_eq!(each.iter().filter(|(_, r)| r.is_ok()).count(), 1);
    }

    #[test]
    fn names_that_give_the_same_tool_names_are_refused() {
        let similar = |name: &str, other: &str| Err(BadServer::SimilarName { name: name.into(), other: other.into() });
        assert_eq!(check_distinct("my_srv", ["x", "my srv"]), similar("my_srv", "my srv"));
        assert_eq!(check_distinct(" şay ", ["çay"]), similar("şay", "çay"));
        for (name, others) in [("my srv", vec!["my srv", " my srv "]), ("my-srv", vec!["my srv"]), ("fs", vec!["Fs", "fs (work)", "fs2"]), ("a", vec![])] {
            assert_eq!(check_distinct(name, others), Ok(()), "{name}");
        }
        let r = parse_import_each(r#"{"mcpServers":{"a b":{"command":"x"},"a_b":{"command":"y"},"c":{"command":"z"}}}"#).unwrap();
        let bad: Vec<_> = r.iter().filter_map(|(_, r)| r.as_ref().err()).collect();
        assert_eq!((bad.len(), bad[0].code(), r.len()), (1, "server_name_similar", 3));
    }

    #[test]
    fn a_mask_or_a_wrong_address_is_not_imported() {
        let code = |server: Value| parse_import_each(&serde_json::json!({ "mcpServers": { "a": server } }).to_string()).unwrap().remove(0).1.unwrap_err().code();
        for masked in [
            serde_json::json!({ "command": "x", "args": ["--token", MASK] }),
            serde_json::json!({ "command": "x", "env": { "K": &MASK[3..] } }),
            serde_json::json!({ "url": format!("https://{MASK}@h/") }),
            // what the settings page and others write for a hidden value, and the mark of the saved list
            serde_json::json!({ "command": "x", "env": { "K": "__OPENCLAW_REDACTED__" } }),
            serde_json::json!({ "command": "x", "args": ["--token=__OPENCLAW_REDACTED__"] }),
            serde_json::json!({ "command": "x", "env": { "K": "[redacted]" } }),
            serde_json::json!({ "url": "https://h/", "headers": { "Authorization": "Bearer ***" } }),
            serde_json::json!({ "command": "x", "env": { "API_KEY": "@keychain" } }),
        ] {
            assert_eq!(code(masked), "MCP_VALUE_NEEDED");
        }
        for url in [
            "file:///etc/passwd", "junk", "https://", "http:///x", "https://a b/", "https://a\u{202E}b/", "https://ex\u{AD}ample.test/", "https://:443/", "https://user@/x", "https://u:p@:1/", "https://x.test:99999/",
            "https://x.test:a/", "https://[::1", "https://[zz]/", "https://%zz/", "https://{HOST}/",
        ] {
            assert_eq!(code(serde_json::json!({ "url": url })), "server_bad_address", "{url}");
        }
        let long = format!("https://{}.test/", "a".repeat(ADDRESS_MAX));
        assert_eq!(code(serde_json::json!({ "url": long })), "server_address_too_long");
        for url in ["HTTPS://X.test/", "http://[::1]:80/x", "https://u:p@x.test:8443?a=1", "http://my_host:1", "https://örnek.test/", "https://x.test:/"] {
            assert_eq!(check_address("a", url), Ok(()), "{url}");
        }
    }

    #[test]
    fn claude_desktop_format() {
        let j = r#"{"mcpServers":{
            "fs":{"command":"npx","args":["-y","@modelcontextprotocol/server-filesystem","C:/x"],"env":{"A":"1"}},
            "remote":{"url":"https://example.com/mcp"}
        }}"#;
        let v = parse_import(j).unwrap();
        assert_eq!(v.len(), 2);
        let fs = v.iter().find(|c| c.name == "fs").unwrap();
        match &fs.transport {
            McpTransport::Stdio { command, args, env } => {
                assert_eq!(command, "npx");
                assert_eq!(args.len(), 3);
                assert_eq!(env["A"], "1");
            }
            _ => panic!("stdio expected"),
        }
        let r = v.iter().find(|c| c.name == "remote").unwrap();
        assert!(matches!(r.transport, McpTransport::StreamableHttp { .. }));
        assert!(r.enabled);
    }

    #[test]
    fn cline_format() {
        let j = r#"{"mcpServers":{
            "a":{"command":"uvx","args":["x"],"disabled":true,"autoApprove":["t1","t2"],"timeout":60,"type":"stdio"},
            "b":{"url":"http://localhost:1/sse","type":"sse","headers":{"Authorization":"Bearer k"}},
            "c":{"url":"http://localhost:2/mcp","type":"streamableHttp"}
        }}"#;
        let v = parse_import(j).unwrap();
        let a = v.iter().find(|c| c.name == "a").unwrap();
        assert!(!a.enabled);
        assert_eq!(a.auto_approve, vec!["t1", "t2"]);
        assert_eq!(a.timeout_secs, Some(60));
        let b = v.iter().find(|c| c.name == "b").unwrap();
        match &b.transport {
            McpTransport::Sse { url, headers } => {
                assert!(url.ends_with("/sse"));
                assert_eq!(headers["Authorization"], "Bearer k");
            }
            _ => panic!("sse expected"),
        }
        let c = v.iter().find(|c| c.name == "c").unwrap();
        assert!(matches!(c.transport, McpTransport::StreamableHttp { .. }));
    }

    #[test]
    fn vscode_and_cursor_format() {
        let j = r#"{"servers":{"gh":{"type":"http","url":"https://api.githubcopilot.com/mcp/","headers":{"X":"y"}},
                    "loc":{"type":"stdio","command":"node","args":["a.js"]}}, "inputs":[]}"#;
        let v = parse_import(j).unwrap();
        assert_eq!(v.len(), 2);
        assert!(matches!(v.iter().find(|c| c.name == "gh").unwrap().transport, McpTransport::StreamableHttp { .. }));
        assert!(matches!(v.iter().find(|c| c.name == "loc").unwrap().transport, McpTransport::Stdio { .. }));
        // cursor: same as claude desktop with url only
        let c = parse_import(r#"{"mcpServers":{"x":{"url":"http://127.0.0.1:9/mcp"}}}"#).unwrap();
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn opencode_format() {
        let j = r#"{"mcp":{"loc":{"type":"local","command":["npx","-y","pkg"],"environment":{"K":"v"},"enabled":false},
                    "rem":{"type":"remote","url":"https://example.com/mcp","headers":{"X":"1"}}}}"#;
        let v = parse_import(j).unwrap();
        let loc = v.iter().find(|c| c.name == "loc").unwrap();
        assert!(!loc.enabled);
        match &loc.transport {
            McpTransport::Stdio { command, args, env } => {
                assert_eq!(command, "npx");
                assert_eq!(args, &vec!["-y".to_string(), "pkg".to_string()]);
                assert_eq!(env["K"], "v");
            }
            _ => panic!("stdio expected"),
        }
        assert!(matches!(v.iter().find(|c| c.name == "rem").unwrap().transport, McpTransport::StreamableHttp { .. }));
    }

    #[test]
    fn settings_without_an_effect_are_named() {
        let ignored = |server: Value| {
            let mut v = parse_import_full(&serde_json::json!({ "mcpServers": { "a": server } }).to_string()).unwrap().remove(0).ignored;
            v.sort();
            v.join(",")
        };
        for (server, want) in [
            (serde_json::json!({ "command": "x", "args": ["a"], "env": { "K": "v" }, "type": "stdio", "disabled": true, "timeout": 5, "alwaysAllow": ["t"] }), ""),
            (serde_json::json!({ "command": "x", "cwd": "/srv", "envFile": ".env", "url": "https://h.invalid/", "headers": { "A": "b" } }), "cwd,envFile,headers,url"),
            (serde_json::json!({ "command": "x", "url": "", "headers": {}, "cwd": null }), ""),
            (serde_json::json!({ "command": ["x", "a"], "environment": { "K": "v" }, "enabled": false }), ""),
            (serde_json::json!({ "type": "sse", "url": "https://h.invalid/", "command": "x", "args": ["a"], "env": { "K": "v" } }), "args,command,env"),
            // read by nobody: another name counts first, or it has the wrong form
            (serde_json::json!({ "command": "x", "env": { "K": "v" }, "environment": { "K": "w" } }), "environment"),
            (serde_json::json!({ "command": "x", "args": "--read-only", "disabled": "true", "timeout": "5" }), "args,disabled,timeout"),
            // a type that does not fit what is there
            (serde_json::json!({ "type": "stdio", "url": "https://h.invalid/" }), "type"),
            (serde_json::json!({ "transport": "websocket", "url": "https://h.invalid/" }), "transport"),
            (serde_json::json!({ "type": "http", "command": "x" }), "type"),
            (serde_json::json!({ "type": "local", "command": "x" }), ""),
            (serde_json::json!({ "type": "streamable-http", "url": "https://h.invalid/" }), ""),
            (serde_json::json!({ "type": "sse", "url": "https://h.invalid/" }), ""),
            // a variable without a value is left out
            (serde_json::json!({ "command": "x", "env": { "K": null, "L": "v", "M": "" } }), "env.K"),
            (serde_json::json!({ "command": "x", "environment": { "K": null } }), "environment.K"),
            (serde_json::json!({ "url": "https://h.invalid/", "headers": { "A": null }, "env": { "K": null } }), "env,headers.A"),
        ] {
            assert_eq!(ignored(server.clone()), want, "{server}");
        }
    }

    #[test]
    fn a_second_list_of_servers_is_named() {
        let of = |v: Value| ignored_lists(&v);
        let one = serde_json::json!({ "a": { "command": "x" } });
        assert_eq!(of(serde_json::json!({ "servers": one, "mcpServers": one })), [BadServer::IgnoredList { ignored: "servers", read: "mcpServers" }]);
        assert_eq!(of(serde_json::json!({ "servers": one, "mcp": one, "mcp_servers": {} })), [BadServer::IgnoredList { ignored: "mcp", read: "servers" }]);
        for fine in [serde_json::json!({ "mcpServers": one, "servers": {}, "other": one }), one.clone(), serde_json::json!({ "mcpServers": 5, "servers": one }), serde_json::json!([])] {
            assert_eq!(of(fine.clone()), [], "{fine}");
        }
    }

    #[test]
    fn the_list_with_servers_in_it_is_read() {
        let one = serde_json::json!({ "s": { "command": "x" } });
        let names = |v: &Value| parse_import(&v.to_string()).map(|l| l.into_iter().map(|c| c.name).collect::<Vec<_>>().join(","));
        for doc in [
            serde_json::json!({ "mcpServers": {}, "servers": one }),
            serde_json::json!({ "mcpServers": null, "servers": one }),
            serde_json::json!({ "mcpServers": [], "servers": one }),
            serde_json::json!({ "mcpServers": "x", "servers": {}, "mcp": one }),
            serde_json::json!({ "mcp": { "servers": one } }),
            serde_json::json!({ "mcp": { "inputs": [], "servers": one, "extra": {} } }),
            serde_json::json!({ "mcp": { "mcpServers": one }, "mcpServers": {} }),
            serde_json::json!({ "mcp": one }),
        ] {
            assert_eq!(names(&doc).unwrap(), "s", "{doc}");
            assert_eq!(ignored_lists(&doc), [], "{doc}");
        }
        // a server may be called like a list
        assert_eq!(names(&serde_json::json!({ "mcp": { "servers": { "command": "x" }, "t": { "url": "https://h.invalid/" } } })).unwrap(), "servers,t");
        assert_eq!(names(&serde_json::json!({ "mcp": { "servers": { "command": { "command": "x" } } } })).unwrap(), "command");
        // two filled lists: the one that is not read is named
        for (doc, ignored, read) in [
            (serde_json::json!({ "mcp": { "servers": one }, "servers": one }), "mcp.servers", "servers"),
            (serde_json::json!({ "mcp": { "servers": one, "t": { "command": "y" } } }), "mcp", "mcp.servers"),
        ] {
            assert_eq!(names(&doc).unwrap(), "s");
            assert_eq!(ignored_lists(&doc), [BadServer::IgnoredList { ignored, read }]);
        }
        for empty in [serde_json::json!({ "mcpServers": {}, "servers": {} }), serde_json::json!({ "mcp": { "servers": {} } })] {
            assert!(names(&empty).unwrap_err().to_string().contains("no servers found"), "{empty}");
        }
        assert!(names(&serde_json::json!({ "mcpServers": [], "servers": 5 })).is_err());
    }

    #[test]
    fn a_timeout_follows_the_rule_of_the_settings_document() {
        let of = |t: Value| parse_import_each(&serde_json::json!({ "mcpServers": { "a": { "command": "x", "timeout": t } } }).to_string()).unwrap().remove(0).1;
        for bad in [0, (TIMEOUT_MAX + 1) * 1000] {
            assert_eq!(of(bad.into()).unwrap_err().code(), "server_bad_timeout", "{bad}");
        }
        for (given, secs) in [(1, 1), (60, 60), (60_000, 60), (TIMEOUT_MAX * 1000, TIMEOUT_MAX)] {
            assert_eq!(of(given.into()).unwrap().timeout_secs, Some(secs));
        }
    }

    #[test]
    fn substitution_is_single_pass() {
        let mut p = BTreeMap::new();
        p.insert("A".to_string(), "{B}".to_string());
        p.insert("B".to_string(), "secret".to_string());
        assert_eq!(subst("x={A} y={B} z={C} {", &p), "x={B} y=secret z={C} {");
        assert_eq!(subst("{A}{B}", &p), "{B}secret");
        assert_eq!(subst("ü{B}ü", &p), "üsecretü");
    }

    #[test]
    fn import_errors() {
        assert!(parse_import("[]").is_err());
        assert!(parse_import(r#"{"mcpServers":{}}"#).is_err());
        assert!(parse_import(r#"{"mcpServers":{"x":{"foo":1}}}"#).is_err());
        assert!(parse_import("not json").is_err());
        // a blank name fails the whole import up front instead of after the first servers were saved
        assert!(parse_import(r#"{"mcpServers":{"ok":{"command":"x"},"  ":{"command":"y"}}}"#).is_err());
        // names are trimmed, Unicode names stay as they are
        let v = parse_import(r#"{"mcpServers":{" dosya sunucusu ":{"command":"x"},"ağ":{"url":"http://localhost:1/mcp"}}}"#).unwrap();
        assert!(v.iter().any(|c| c.name == "dosya sunucusu") && v.iter().any(|c| c.name == "ağ"));
    }

    #[test]
    fn placeholder_substitution() {
        let entry: McpCatalogEntry = serde_json::from_value(serde_json::json!({
            "id":"t","name":"T","description":"d","category":"files","free":true,
            "transport":{"type":"stdio","command":"npx","args":["-y","pkg","--root={ROOT}","{EXTRA}"],"env":{"KEY":"{API_KEY}","OPT":"{OPT}"}},
            "params":{"ROOT":"folder","API_KEY":"key","EXTRA":"(optional) extra arg","OPT":"(optional) thing"}
        })).unwrap();
        let mut p = BTreeMap::new();
        p.insert("ROOT".to_string(), "C:/proj".to_string());
        p.insert("API_KEY".to_string(), "sk-1".to_string());
        let cfg = config_from_catalog(&entry, &p).unwrap();
        match cfg.transport {
            McpTransport::Stdio { args, env, .. } => {
                assert_eq!(args, vec!["-y", "pkg", "--root=C:/proj"]);
                assert_eq!(env["KEY"], "sk-1");
                assert!(!env.contains_key("OPT"));
            }
            _ => panic!(),
        }
        assert_eq!(cfg.catalog_id.as_deref(), Some("t"));
        p.remove("ROOT");
        assert!(config_from_catalog(&entry, &p).is_err());
    }

    #[test]
    fn builtin_catalog_is_valid() {
        let c = builtin_catalog();
        assert!(c.len() >= 40, "catalog has {} entries", c.len());
        let mut ids = std::collections::HashSet::new();
        for e in &c {
            assert!(ids.insert(e.id.clone()), "duplicate id {}", e.id);
            assert!(!e.name.is_empty() && !e.description.is_empty() && !e.category.is_empty(), "{}", e.id);
            assert!(e.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'), "{}", e.id);
            // every {PLACEHOLDER} used must be declared in params and vice versa
            let mut used = std::collections::BTreeSet::new();
            let mut scan = |s: &str| {
                let mut rest = s;
                while let Some(i) = rest.find('{') {
                    if let Some(j) = rest[i..].find('}') {
                        used.insert(rest[i + 1..i + j].to_string());
                        rest = &rest[i + j + 1..];
                    } else {
                        break;
                    }
                }
            };
            match &e.transport {
                McpTransport::Stdio { command, args, env } => {
                    scan(command);
                    args.iter().for_each(|a| scan(a));
                    env.values().for_each(|a| scan(a));
                }
                McpTransport::StreamableHttp { url, headers } | McpTransport::Sse { url, headers } => {
                    scan(url);
                    headers.values().for_each(|a| scan(a));
                }
            }
            let declared: std::collections::BTreeSet<String> = e.params.keys().cloned().collect();
            assert_eq!(used, declared, "placeholder mismatch in {}", e.id);
            // installing with dummy values must work
            let given: BTreeMap<String, String> = e.params.keys().map(|k| (k.clone(), "x".to_string())).collect();
            config_from_catalog(e, &given).unwrap();
        }
        assert!(c.iter().any(|e| e.id == "polymind-self" && e.category == "ai"));
    }
}
