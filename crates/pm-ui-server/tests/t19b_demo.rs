//! What an import and a catalog install do to the approvals, in demo mode (`PM_UI_DEMO_NO_SPAWN=1`): servers are saved
//! switched off, so a catalog entry can be installed here without its program or address (S2-223, S2-275, S2-305). This file
//! is its own test process, so the variable changes no other test.

mod t19b_common;

use pm_types::*;
use serde_json::{json, Value};
use t19b_common::*;

fn demo() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY of the test: every test of this process calls it first, before it starts a server
    ONCE.call_once(|| unsafe { std::env::set_var("PM_UI_DEMO_NO_SPAWN", "1") });
}

fn saved(name: &str, approved: &[&str]) -> McpServerConfig {
    McpServerConfig {
        name: name.into(),
        transport: McpTransport::StreamableHttp { url: "http://127.0.0.1:9/mcp".into(), headers: Default::default() },
        enabled: false,
        auto_approve: approved.iter().map(|t| t.to_string()).collect(),
        timeout_secs: None,
        catalog_id: None,
    }
}

/// S2-275: the review of an import says that every server will be off, also one the document has on. So it is saved.
#[tokio::test]
async fn the_import_review_says_that_a_demo_server_stays_off() {
    demo();
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let servers = json!({
        "on": { "command": "definitely-not-installed" },
        "said-on": { "url": "http://127.0.0.1:9/mcp", "disabled": false },
        "off": { "command": "definitely-not-installed", "disabled": true },
    });
    let review = c.request("polymind.mcp.importPreview", json!({ "json": json!({ "mcpServers": servers }).to_string() })).await;
    let done = c.import(servers).await;
    for (what, list) in [("review", &review), ("import", &done)] {
        let list = list["servers"].as_array().unwrap();
        assert_eq!(list.len(), 3, "{what}");
        assert!(list.iter().all(|s| s["enabled"] == false), "{what}: {list:?}");
    }
    assert!(h.mcp.list().await.iter().all(|s| !s.config.enabled && s.state == McpServerState::Disabled));
    h.server.stop().await;
}

/// Reviews and installs a catalog entry without parameters.
async fn install(c: &mut Client, id: &str) -> (Value, Value) {
    let review = c.request("polymind.mcp.installPreview", json!({ "catalogId": id })).await;
    let done = c.request("polymind.mcp.install", json!({ "catalogId": id, "confirmed": true, "confirmedCommand": review["commandLine"] })).await;
    (review, done)
}

/// S2-305: a catalog entry takes the place of a server with its name. The engine and the global list lose what was approved
/// for the old one, those of another server stay.
#[tokio::test]
async fn a_catalog_install_takes_the_approvals_of_the_server_it_replaces() {
    demo();
    let h = harness_with(&[saved("deepwiki", &["alpha"]), saved("other", &["alpha"])]).await;
    let list = |tools: &[&str]| tools.iter().map(|t| t.to_string()).collect::<Vec<_>>();
    let mut cfg = h.engine.config();
    cfg.auto_approve.mcp_tool_allowlist = list(&["mcp__deepwiki__beta", "mcp__other__beta"]);
    h.engine.update_config(cfg);
    assert_eq!(h.approved(), ["mcp__deepwiki__alpha", "mcp__other__alpha"], "as after a start");

    let mut c = Client::open(&h, "en").await;
    let (review, done) = install(&mut c, "deepwiki").await;
    assert_eq!(review["replaces"], true, "{review}");
    assert_eq!((&done["server"]["autoApprove"], &done["server"]["enabled"]), (&json!([]), &json!(false)), "{done}");
    assert_eq!((&done["notices"][0]["code"], &done["notices"][0]["servers"]), (&json!("MCP_APPROVALS_CLEARED"), &json!(["deepwiki"])), "{done}");
    assert_eq!(h.approved(), ["mcp__other__alpha"]);
    assert_eq!(h.engine.config().auto_approve.mcp_tool_allowlist, ["mcp__other__beta"]);
    h.server.stop().await;
}

/// S2-305: two names look alike when they differ only in signs that a tool name cannot have. No entry of the catalog has such
/// a sign or the `_` that stands for it, so no saved server can be a look-alike of one; a near name is another server.
/// When this fails, the new entry can be refused for a look-alike: add a test of that refusal here (review and install).
#[tokio::test]
async fn no_catalog_entry_can_be_a_look_alike_of_a_saved_server() {
    demo();
    for e in pm_mcp::McpManager::catalog() {
        assert!(!e.id.contains('_') && pm_mcp::sanitize_segment(&e.id) == e.id, "{}", e.id);
    }
    let h = harness_with(&[saved("sequential_thinking", &["alpha"]), saved("sequential thinking (old)", &[])]).await;
    let mut c = Client::open(&h, "en").await;
    let (review, done) = install(&mut c, "sequential-thinking").await;
    assert_eq!((&review["replaces"], &done["notices"]), (&json!(false), &Value::Null), "{done}");
    assert_eq!(h.approved(), ["mcp__sequential_thinking__alpha"], "the approvals of the near name stay");
    assert_eq!(h.mcp.list().await.len(), 3);
    h.server.stop().await;
}

/// S2-223: a server that came with a plugin has no catalog entry behind it, so it cannot be edited with the catalog's
/// parameters, also when it has the name of an entry. Its own settings can.
#[tokio::test]
async fn the_server_of_a_plugin_takes_no_catalog_parameters() {
    demo();
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let src = h.folder("pack");
    std::fs::create_dir(src.join(".claude-plugin")).unwrap();
    std::fs::write(src.join(".claude-plugin/plugin.json"), json!({ "name": "pack" }).to_string()).unwrap();
    std::fs::write(src.join(".mcp.json"), json!({ "mcpServers": { "filesystem": { "command": "definitely-not-installed", "args": ["a"] } } }).to_string()).unwrap();
    c.request("polymind.skills.install", json!({ "path": src })).await;
    let review = c.request("polymind.skills.mcpPreview", json!({ "plugin": "pack" })).await;
    let confirm = json!({ "plugin": "pack", "names": ["filesystem"], "confirmed": true, "confirmedCommands": [review["servers"][0]["commandLine"]] });
    c.request("polymind.skills.mcpImport", confirm).await;
    let before = h.mcp.list().await.remove(0).config;
    assert_eq!(before.catalog_id.as_deref(), Some("plugin:pack"));

    let params = json!({ "name": "filesystem", "params": { "ROOT_DIR": "/x" } });
    let (_, text) = c.refused("polymind.mcp.updatePreview", params.clone()).await;
    assert!(text.contains("not installed from the catalog"), "{text}");
    let mut confirmed = params;
    (confirmed["confirmed"], confirmed["confirmedCommand"]) = (json!(true), json!("definitely-not-installed a"));
    c.refused("polymind.mcp.update", confirmed).await;
    assert_eq!(h.mcp.list().await.remove(0).config, before);

    let mut edit = json!({ "name": "filesystem", "args": ["b"] });
    let review = c.request("polymind.mcp.updatePreview", edit.clone()).await;
    assert_eq!(review["commandLine"], "definitely-not-installed b", "{review}");
    (edit["confirmed"], edit["confirmedCommand"]) = (json!(true), review["commandLine"].clone());
    c.request("polymind.mcp.update", edit).await;
    assert_eq!(h.mcp.list().await[0].config.catalog_id, before.catalog_id, "it is still the plugin's");
    h.server.stop().await;
}
