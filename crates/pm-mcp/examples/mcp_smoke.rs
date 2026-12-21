//! Live smoke test for the MCP catalog: installs keyless servers (npx / uvx) through
//! `McpManager::install_from_catalog`, lists their tools and calls one tool on each.
//!
//! ```text
//! cargo run -p pm-mcp --example mcp_smoke -- [--probe] [catalog-id ...]
//! ```
//! Without arguments the default keyless set is used (start, list tools, call one tool).
//! `--probe` instead only starts a wider set of keyless catalog entries from major publishers
//! and checks that `tools/list` works (no tool is called). Needs Node (npx) and uv (uvx) on PATH
//! plus network access. Nothing here needs credentials.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use pm_mcp::McpManager;
use pm_types::{AllowAll, CancellationToken, EventSink, McpServerState, ToolContext};
use serde_json::{json, Value};

struct Case {
    id: &'static str,
    params: Vec<(&'static str, String)>,
    /// suffix of the registry tool name (`mcp__<server>__<tool>`), arguments
    tool: Option<&'static str>,
    args: Value,
    expect: &'static str,
}

#[tokio::main]
async fn main() {
    let mut only: Vec<String> = std::env::args().skip(1).collect();
    let probe = only.iter().any(|a| a == "--probe");
    only.retain(|a| a != "--probe");
    let scratch = std::env::temp_dir().join("polymind-mcp-smoke");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("scratch dir");
    std::fs::write(scratch.join("hello.txt"), "polymind smoke test").expect("write file");
    let scratch_s = scratch.to_string_lossy().to_string();

    let mut cases = vec![
        Case { id: "filesystem", params: vec![("ROOT_DIR", scratch_s.clone())], tool: Some("list_directory"), args: json!({"path": scratch_s}), expect: "hello.txt" },
        Case {
            id: "memory",
            params: vec![("MEMORY_FILE_PATH", scratch.join("memory.jsonl").to_string_lossy().to_string())],
            tool: Some("create_entities"),
            args: json!({"entities": [{"name": "Polymind", "entityType": "project", "observations": ["smoke"]}]}),
            expect: "Polymind",
        },
        Case {
            id: "sequential-thinking",
            params: vec![],
            tool: Some("sequentialthinking"),
            args: json!({"thought": "one step", "nextThoughtNeeded": false, "thoughtNumber": 1, "totalThoughts": 1}),
            expect: "thoughtNumber",
        },
        Case { id: "fetch", params: vec![], tool: Some("fetch"), args: json!({"url": "https://example.com"}), expect: "Example Domain" },
        Case { id: "time", params: vec![], tool: Some("get_current_time"), args: json!({"timezone": "Europe/Istanbul"}), expect: "Europe/Istanbul" },
    ];

    if probe {
        let repo = scratch.join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        let _ = std::process::Command::new("git").arg("init").arg("-q").arg(&repo).status();
        let p = |id: &'static str, params: Vec<(&'static str, String)>| Case { id, params, tool: None, args: Value::Null, expect: "" };
        cases = vec![
            p("everything", vec![]),
            p("context7", vec![]),
            p("deepwiki", vec![]),
            p("microsoft-learn", vec![]),
            p("playwright", vec![]),
            p("chrome-devtools", vec![]),
            p("git", vec![("REPO_PATH", repo.to_string_lossy().to_string())]),
            p("markitdown", vec![]),
            p("duckdb", vec![]),
            p("browser-use", vec![]),
            p("aws-documentation", vec![]),
            p("windows-mcp", vec![]),
            p("serena", vec![("PROJECT_DIR", repo.to_string_lossy().to_string())]),
        ];
    }

    let store = pm_store::SqliteStore::open_in_memory().expect("in-memory store");
    let mgr = McpManager::new(store, EventSink::noop()).await;
    let cat = McpManager::catalog();
    println!("catalog: {} entries", cat.len());

    let mut failures = 0;
    for case in cases.iter().filter(|c| only.is_empty() || only.iter().any(|o| o == c.id)) {
        let t0 = Instant::now();
        let params: BTreeMap<String, String> = case.params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        let st = match mgr.install_from_catalog(case.id, params).await {
            Ok(s) => s,
            Err(e) => {
                println!("[FAIL] {:<20} install error: {e}", case.id);
                failures += 1;
                continue;
            }
        };
        if st.state != McpServerState::Running {
            println!("[FAIL] {:<20} state {:?}: {:?} stderr={:?}", case.id, st.state, st.error, st.stderr_tail.last());
            failures += 1;
            continue;
        }
        let names: Vec<&str> = st.tools.iter().map(|t| t.name.as_str()).collect();
        let shown: Vec<&str> = names.iter().copied().take(12).collect();
        println!("[ ok ] {:<20} started in {:.1}s, {} tools: {}{}", case.id, t0.elapsed().as_secs_f32(), names.len(), shown.join(", "), if names.len() > 12 { ", ..." } else { "" });
        let tools = mgr.tools_for(&[case.id.to_string()]);
        let Some(tool_name) = case.tool else { continue };
        let suffix = format!("__{tool_name}");
        let Some(tool) = tools.iter().find(|t| t.spec().name.ends_with(&suffix)) else {
            println!("[FAIL] {:<20} tool '{}' not found", case.id, tool_name);
            failures += 1;
            continue;
        };
        let ctx = ToolContext {
            session_id: "smoke".into(),
            run_id: "smoke".into(),
            call_id: "smoke".into(),
            cwd: scratch.clone(),
            cancel: CancellationToken::new(),
            events: EventSink::noop(),
            permission: Arc::new(AllowAll),
            read_only: false,
        };
        let out = tool.call(case.args.clone(), &ctx).await;
        let preview: String = out.content.chars().take(110).collect::<String>().replace('\n', " ");
        if out.is_error || !out.content.contains(case.expect) {
            println!("[FAIL] {:<20} {} -> error={} {preview}", case.id, tool_name, out.is_error);
            failures += 1;
        } else {
            println!("[ ok ] {:<20} {} -> {preview}", case.id, tool_name);
        }
    }
    mgr.shutdown().await;
    println!("{}", if failures == 0 { "ALL OK" } else { "FAILURES" });
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
