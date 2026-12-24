//! Which tool calls ask, with real runs against small MCP servers on the loopback address (S2-223, S2-289, S2-305).

mod t19b_common;

use std::sync::atomic::Ordering;

use pm_types::*;
use serde_json::{json, Value};
use t19b_common::*;

const ALPHA: &str = "mcp__live__alpha";
const BETA: &str = "mcp__live__beta";

/// S2-289: a server that is replaced by another one with the very same tools. "Always allow" in a chat and the global list
/// were about the old one: the next run asks for both.
#[tokio::test]
async fn the_tools_of_a_replaced_server_ask_although_a_chat_and_the_global_list_allowed_them() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    for how in ["update", "import", "delete", "document"] {
        let (old, new) = (tool_server().await, tool_server().await);
        c.add("live", &old).await;
        let (key, _) = c.chat(json!({})).await;
        assert!(c.asks_and(&key, ALPHA, "allow-always").await, "{how}: nothing is allowed yet");
        c.never_ask(&[BETA]).await;
        assert!(!c.asks_on(&key, &old, ALPHA).await && !c.asks_on(&key, &old, BETA).await, "{how}");
        match how {
            "update" => {
                let mut edit = json!({ "name": "live", "url": new.url });
                let review = c.request("polymind.mcp.updatePreview", edit.clone()).await;
                (edit["confirmed"], edit["confirmedCommand"]) = (json!(true), review["commandLine"].clone());
                c.request("polymind.mcp.update", edit).await;
            }
            "import" => c.add("live", &new).await,
            "delete" => {
                c.request("polymind.mcp.delete", json!({ "name": "live" })).await;
                c.add("live", &new).await;
            }
            _ => {
                let doc = json!({ "mcp": { "servers": { "live": { "url": new.url } } } });
                c.request("config.patch", json!({ "raw": doc.to_string() })).await;
                let on = c.request("polymind.mcp.setEnabled", json!({ "name": "live", "enabled": true })).await;
                assert_eq!(on["server"]["state"], "running", "{on}");
            }
        }
        let before = old.ran.load(Ordering::SeqCst);
        assert!(c.asks_on(&key, &new, ALPHA).await, "{how}: always allowed in the chat");
        assert!(c.asks_on(&key, &new, BETA).await, "{how}: in the global list");
        assert_eq!((old.ran.load(Ordering::SeqCst), new.ran.load(Ordering::SeqCst)), (before, 0), "{how}");
        c.request("polymind.mcp.delete", json!({ "name": "live" })).await;
    }
    h.server.stop().await;
}

/// S2-289: a window that still shows the settings from before a server was deleted sends them. No approval comes back.
#[tokio::test]
async fn an_old_document_does_not_bring_back_the_approvals_of_a_deleted_server() {
    let h = harness().await;
    let s = tool_server().await;
    let mut c = Client::open(&h, "en").await;
    c.add("live", &s).await;
    c.approve("live", &["alpha"]).await;
    c.never_ask(&[BETA]).await;
    let (key, _) = c.chat(json!({})).await;
    let old = c.request("config.get", json!({})).await;
    assert_eq!(old["config"]["mcp"]["servers"]["live"]["autoApprove"], json!(["alpha"]), "{old}");
    c.request("polymind.mcp.delete", json!({ "name": "live" })).await;

    // as it is: refused, because the settings changed meanwhile
    let set = |doc: &Value, hash: &Value| json!({ "raw": doc.to_string(), "baseHash": hash });
    c.refused("config.set", set(&old["config"], &old["hash"])).await;
    // sent again over the new settings: the list names a tool that nobody lists
    let hash = c.request("config.get", json!({})).await["hash"].clone();
    assert_eq!(c.refused("config.set", set(&old["config"], &hash)).await.0, "MCP_UNKNOWN_TOOL");
    assert!(h.mcp.list().await.is_empty() && h.approved().is_empty(), "nothing was saved");

    // without that list: the server is a new one, switched off and without approvals
    let mut doc = old["config"].clone();
    doc["polymind"]["autoApprove"]["mcpToolAllowlist"] = json!([]);
    c.request("config.set", set(&doc, &hash)).await;
    let saved = h.mcp.list().await.remove(0).config;
    assert_eq!((saved.enabled, saved.auto_approve.len(), h.approved().len()), (false, 0, 0));
    c.request("polymind.mcp.setEnabled", json!({ "name": "live", "enabled": true })).await;
    assert!(c.asks_on(&key, &s, ALPHA).await && c.asks_on(&key, &s, BETA).await);
    h.server.stop().await;
}

/// Sends the notification until the list of tools is taken over (the stream it goes through opens a moment after the start).
async fn changes(h: &Harness, s: &ToolServer, done: impl Fn(&McpServerStatus) -> bool) {
    for _ in 0..500 {
        s.say_changed();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        if done(&h.mcp.list().await[0]) {
            return;
        }
    }
    panic!("the change did not arrive");
}

/// S2-305: a server says that its tools changed while it runs (`tools/list_changed`). An approval in the server, in a chat or
/// in the global list counts again only for the tool it was given to, and a tool that is new asks.
#[tokio::test]
async fn a_tool_that_changes_while_its_server_runs_asks_again() {
    let h = harness().await;
    let s = tool_server().await;
    let mut c = Client::open(&h, "en").await;
    c.add("live", &s).await;
    let ((one, _), (two, _)) = (c.chat(json!({})).await, c.chat(json!({})).await);
    assert!(c.asks_and(&two, ALPHA, "allow-always").await);
    c.never_ask(&[BETA]).await;
    c.approve("live", &["alpha"]).await;
    for (version, asks) in [(2, true), (1, false), (3, true)] {
        s.version.store(version, Ordering::SeqCst);
        changes(&h, &s, |st| st.tools[0].description == format!("alpha {version}")).await;
        for (key, tool) in [(&one, ALPHA), (&two, ALPHA), (&one, BETA)] {
            assert_eq!(c.asks_on(key, &s, tool).await, asks, "{tool}, version {version}");
        }
    }
    c.request("polymind.mcp.approveChanged", json!({ "name": "live" })).await;
    assert!(!c.asks_on(&one, &s, ALPHA).await && !c.asks_on(&one, &s, BETA).await);

    *s.more.lock().unwrap() = Some("gamma".into());
    changes(&h, &s, |st| st.tools.len() == 3).await;
    assert!(c.asks_on(&one, &s, "mcp__live__gamma").await, "nobody has seen it");
    assert!(!c.asks_on(&one, &s, ALPHA).await, "the others stay as they were");

    // a new tool takes the plain name of an approved one, which gets another name: the engine hears of it without a change
    // in the panel
    *s.more.lock().unwrap() = Some("x.y".into());
    changes(&h, &s, |st| st.tools.iter().any(|t| t.name == "x.y")).await;
    c.approve("live", &["alpha", "x.y"]).await;
    assert!(h.approved().contains(&"mcp__live__x_y".to_string()));
    *s.more.lock().unwrap() = Some("x_y".into());
    changes(&h, &s, |st| st.tools.iter().any(|t| t.name == "x_y")).await;
    until(|| !h.approved().contains(&"mcp__live__x_y".to_string()) && h.approved() == h.mcp.auto_approved_tool_names()).await;
    assert_eq!(h.approved().len(), 2, "{:?}", h.approved());
    h.server.stop().await;
}

/// S2-305: an older version saved two servers whose names give the same tool names. Both run: each tool has a name of its
/// own, a call reaches its own server, and an approval counts for one of them.
#[tokio::test]
async fn two_running_servers_with_look_alike_names_keep_their_tools_apart() {
    let (a, b) = (tool_server().await, tool_server().await);
    b.version.store(5, Ordering::SeqCst);
    let saved = |name: &str, s: &ToolServer| McpServerConfig {
        name: name.into(), transport: McpTransport::StreamableHttp { url: s.url.clone(), headers: Default::default() }, enabled: true, auto_approve: vec![], timeout_secs: None, catalog_id: None,
    };
    let h = harness_with(&[saved("my srv", &a), saved("my_srv", &b)]).await;
    h.mcp.start_all().await;
    let named = |what: &str| {
        let all = ToolRegistry::list(&*h.mcp);
        all.iter().map(|t| t.spec()).find(|t| t.description.ends_with(what)).unwrap_or_else(|| panic!("no tool '{what}': {:?}", all.iter().map(|t| t.spec()).collect::<Vec<_>>())).name
    };
    let (a1, b1, a2, b2) = (named("alpha 1"), named("alpha 5"), named("beta 1"), named("beta 5"));
    let all = std::collections::HashSet::from([&a1, &b1, &a2, &b2]);
    assert!(all.len() == 4 && !all.contains(&pm_mcp::tool_name("my_srv", "alpha")), "{all:?}");

    let mut c = Client::open(&h, "en").await;
    let (key, _) = c.chat(json!({})).await;
    assert!(c.asks_on(&key, &a, &a1).await && c.asks_on(&key, &b, &b1).await);
    c.approve("my srv", &["alpha"]).await;
    assert_eq!(h.approved(), std::slice::from_ref(&a1));
    assert!(!c.asks_on(&key, &a, &a1).await, "the approved one");
    assert!(c.asks_on(&key, &b, &b1).await, "its look-alike");
    c.never_ask(&[&b2]).await;
    assert!(!c.asks_on(&key, &b, &b2).await && c.asks_on(&key, &a, &a2).await, "the global list");
    // the names, and what was approved for them, do not depend on which of the two runs
    c.request("polymind.mcp.setEnabled", json!({ "name": "my_srv", "enabled": false })).await;
    assert_eq!((named("alpha 1"), named("beta 1")), (a1.clone(), a2));
    assert!(!c.asks_on(&key, &a, &a1).await);
    h.server.stop().await;
}

/// S2-223: a name of only a combining accent shows nothing. It is not approved, also when a server lists such a tool.
#[tokio::test]
async fn a_tool_name_of_only_an_accent_is_never_approved() {
    let h = harness().await;
    let s = tool_server().await;
    *s.more.lock().unwrap() = Some("\u{0301}".into());
    let mut texts = vec![];
    for locale in ["en", "tr"] {
        let mut c = Client::open(&h, locale).await;
        c.add("live", &s).await;
        assert_eq!(h.mcp.list().await[0].tools.len(), 3, "the server lists it");
        let (code, text) = c.refused("polymind.mcp.setAutoApprove", json!({ "name": "live", "tools": ["alpha", "\u{0301}"] })).await;
        assert_eq!(code, "MCP_UNKNOWN_TOOL");
        texts.push(text);
        let (code, _) = c.refused("polymind.autoApprove.set", json!({ "scope": "global", "patch": { "mcpToolAllowlist": ["\u{0301}"] } })).await;
        assert_eq!(code, "bad_allowlist");
        assert!(h.approved().is_empty() && h.engine.config().auto_approve.mcp_tool_allowlist.is_empty(), "the rest of the list is not saved either");
    }
    assert_ne!(texts[0], texts[1], "both languages");
    h.server.stop().await;
}
