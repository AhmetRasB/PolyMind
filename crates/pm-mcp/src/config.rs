//! Config import (Claude Desktop / Cursor / Cline / VS Code), catalog parsing
//! and `{PLACEHOLDER}` substitution.

use std::collections::BTreeMap;

use pm_types::{McpCatalogEntry, McpServerConfig, McpTransport, PmError, PmResult};
use serde_json::Value;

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

/// Characters nobody can see, or that change how the text around them is drawn (controls, bidi overrides and isolates,
/// zero-width marks). A server or tool name with one of them can look like another name.
pub fn is_hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}' | '\u{061C}' | '\u{180E}')
}

/// Refuse a server name with hidden characters (see [`is_hidden_char`]). The error shows them escaped.
pub(crate) fn check_name(name: &str) -> PmResult<()> {
    if !name.chars().any(is_hidden_char) {
        return Ok(());
    }
    let shown: String = name.chars().map(|c| if is_hidden_char(c) { format!("\\u{{{:04X}}}", c as u32) } else { c.to_string() }).collect();
    Err(PmError::Invalid(format!("server '{shown}': the name contains hidden characters; rename it")))
}

fn parse_one(name: &str, v: &Value) -> PmResult<McpServerConfig> {
    // Checked here, before anything is saved: a blank name failing later would leave half of the import applied.
    let name = name.trim();
    if name.is_empty() {
        return Err(PmError::Invalid("a server in the JSON has an empty name".into()));
    }
    check_name(name)?;
    let obj = v
        .as_object()
        .ok_or_else(|| PmError::Invalid(format!("server '{name}': expected an object")))?;
    let ty = obj
        .get("type")
        .or_else(|| obj.get("transport"))
        .or_else(|| obj.get("transportType"))
        .and_then(|t| t.as_str())
        .map(|t| t.to_ascii_lowercase().replace(['-', '_'], ""));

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
            return Err(PmError::Invalid(format!("server '{name}': needs either `command` or `url`")));
        }
    };

    let disabled = obj.get("disabled").and_then(|d| d.as_bool()).unwrap_or(false);
    let enabled_flag = obj.get("enabled").and_then(|d| d.as_bool()).unwrap_or(true);
    // Cline: timeout in seconds. Some tools use milliseconds (>= 1000 and not obviously seconds).
    let timeout_secs = obj.get("timeout").and_then(|t| t.as_u64()).map(|t| if t >= 10_000 { t / 1000 } else { t });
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
/// (also `{"mcp": {...}}` and a bare name -> config map).
pub fn parse_import(json: &str) -> PmResult<Vec<McpServerConfig>> {
    let root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}'))?;
    let obj = root
        .as_object()
        .ok_or_else(|| PmError::Invalid("expected a JSON object".into()))?;
    let servers: &serde_json::Map<String, Value> = if let Some(Value::Object(m)) = obj
        .get("mcpServers")
        .or_else(|| obj.get("servers"))
        .or_else(|| obj.get("mcp_servers"))
        .or_else(|| obj.get("mcp"))
    {
        m
    } else if obj.values().all(|v| v.is_object()) && !obj.is_empty() {
        obj
    } else {
        return Err(PmError::Invalid("no `mcpServers` / `servers` object found".into()));
    };
    let mut out = Vec::new();
    for (name, v) in servers {
        out.push(parse_one(name, v)?);
    }
    if out.is_empty() {
        return Err(PmError::Invalid("no servers found in JSON".into()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_hidden_characters_are_refused() {
        for bad in ["evil\u{202E}exe.txt", "ctl\u{7}name", "zero\u{200B}width"] {
            let j = serde_json::json!({ "mcpServers": { bad: { "command": "echo" } } }).to_string();
            let e = parse_import(&j).unwrap_err().to_string();
            assert!(e.contains("hidden characters") && !e.chars().any(is_hidden_char), "{e}");
        }
        assert_eq!(parse_import(r#"{"mcpServers":{"İstanbul ışık":{"command":"echo"}}}"#).unwrap()[0].name, "İstanbul ışık");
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
