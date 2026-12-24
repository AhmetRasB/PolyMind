//! Servers that really run: MCP servers of this test on 127.0.0.1. No program is started and nothing leaves this computer.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use pm_mcp::McpManager;
use pm_store::SqliteStore;
use pm_types::{AllowAll, CancellationToken, EventSink, McpServerState, McpTransport, RiskLevel, Store, Tool, ToolContext, ToolRegistry};
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig};
use rmcp::service::{NotificationContext, Peer, RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, ServerHandler};
use serde_json::json;

/// A tool server whose list can change while it runs. A call answers with the label and the tool that was called.
#[derive(Clone)]
struct Fake {
    label: &'static str,
    /// name and description
    tools: Arc<Mutex<Vec<(&'static str, &'static str)>>>,
    clients: Arc<Mutex<Vec<Peer<RoleServer>>>>,
}

impl ServerHandler for Fake {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().enable_tool_list_changed().build())
    }

    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        self.clients.lock().unwrap().push(context.peer);
    }

    async fn list_tools(&self, _r: Option<PaginatedRequestParams>, _c: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        let schema = Arc::new(json!({ "type": "object" }).as_object().cloned().unwrap());
        Ok(ListToolsResult::with_all_items(self.tools.lock().unwrap().iter().map(|(n, d)| rmcp::model::Tool::new(*n, *d, schema.clone())).collect()))
    }

    async fn call_tool(&self, r: CallToolRequestParams, _c: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        Ok(CallToolResult::success(vec![ContentBlock::text(format!("{}:{}", self.label, r.name))]).into())
    }
}

impl Fake {
    /// Runs until the test ends. Returns the server and its address.
    async fn start(label: &'static str, tools: &[(&'static str, &'static str)]) -> (Fake, String) {
        let fake = Fake { label, tools: Arc::new(Mutex::new(tools.to_vec())), clients: Default::default() };
        let handler = fake.clone();
        let service = StreamableHttpService::new(move || Ok(handler.clone()), Arc::new(LocalSessionManager::default()), StreamableHttpServerConfig::default());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, axum::Router::new().fallback_service(service)).await });
        (fake, url)
    }

    /// Changes the list and says so to everybody who is connected.
    async fn change(&self, tools: &[(&'static str, &'static str)]) {
        *self.tools.lock().unwrap() = tools.to_vec();
        until("somebody is connected", || !self.clients.lock().unwrap().is_empty()).await;
        let clients = self.clients.lock().unwrap().clone();
        for c in clients {
            c.notify_tool_list_changed().await.unwrap();
        }
    }
}

async fn call(tool: &Arc<dyn Tool>) -> String {
    let ctx = ToolContext {
        session_id: "s".into(),
        run_id: "r".into(),
        call_id: "c".into(),
        cwd: std::env::temp_dir(),
        cancel: CancellationToken::new(),
        events: EventSink::noop(),
        permission: Arc::new(AllowAll),
        read_only: false,
    };
    let out = tool.call(json!({}), &ctx).await;
    assert!(!out.is_error, "{}", out.content);
    out.content
}

fn names(m: &McpManager) -> Vec<String> {
    ToolRegistry::list(m).iter().map(|t| t.spec().name).collect()
}

fn asks_always(m: &McpManager, name: &str) -> bool {
    let tool = ToolRegistry::list(m).into_iter().find(|t| t.spec().name == name).unwrap_or_else(|| panic!("no tool {name}"));
    tool.risk(&json!({}), &std::env::temp_dir()) == RiskLevel::Dangerous
}

/// Waits until the manager shows what a server announced.
async fn until(what: &str, done: impl Fn() -> bool) {
    let waited = tokio::time::timeout(Duration::from_secs(30), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    assert!(waited.await.is_ok(), "{what}");
}

fn saved(name: &str, transport: McpTransport, enabled: bool) -> serde_json::Value {
    json!({ "name": name, "transport": transport, "enabled": enabled })
}

fn http(url: &str) -> McpTransport {
    McpTransport::StreamableHttp { url: url.into(), headers: Default::default() }
}

async fn manager(servers: &[serde_json::Value]) -> (Arc<McpManager>, Arc<dyn Store>) {
    let store: Arc<dyn Store> = SqliteStore::open_in_memory().unwrap();
    store.kv_set("mcp/servers", &json!(servers)).await.unwrap();
    (McpManager::new(store.clone(), EventSink::noop()).await, store)
}

/// An older version could save two servers whose tool names start the same. Both run, and every name reaches its own server,
/// also when the other one is switched off.
#[tokio::test]
async fn two_look_alike_servers_run_side_by_side() {
    let ((_a, url_a), (_b, url_b)) = (Fake::start("space", &[("read", "reads")]).await, Fake::start("line", &[("read", "reads")]).await);
    let (m, _) = manager(&[saved("my srv", http(&url_a), true), saved("my_srv", http(&url_b), true)]).await;
    m.start_all().await;
    assert!(m.list().await.iter().all(|s| s.state == McpServerState::Running), "{:?}", m.list().await);
    m.set_auto_approve("my_srv", &["read".into()]).await.unwrap();

    let mut answers = vec![];
    for tool in ToolRegistry::list(&*m) {
        answers.push((tool.spec().name, call(&tool).await));
    }
    assert_eq!(answers.iter().map(|(_, a)| a.as_str()).collect::<Vec<_>>(), ["space:read", "line:read"]);
    assert!(answers[0].0 != answers[1].0 && !names(&m).contains(&"mcp__my_srv__read".to_string()), "{answers:?}");
    assert_eq!(m.auto_approved_tool_names(), [answers[1].0.clone()], "the approval is for the server it was given to");

    m.set_enabled("my_srv", false).await.unwrap();
    let left = ToolRegistry::list(&*m);
    assert_eq!((left.len(), left[0].spec().name, call(&left[0]).await), (1, answers[0].0.clone(), "space:read".to_string()));
    m.shutdown().await;
}

/// The server announces another list while it runs: new tools are offered, those that are gone are not, and a tool that
/// says something else now asks until it is approved again.
#[tokio::test]
async fn a_list_that_changes_while_the_server_runs_is_followed() {
    let (fake, url) = Fake::start("live", &[("do.thing", "one"), ("read", "reads")]).await;
    let (m, _) = manager(&[saved("live", http(&url), true)]).await;
    m.start_all().await;
    m.set_auto_approve("live", &["do.thing".into(), "read".into()]).await.unwrap();
    assert_eq!(m.auto_approved_tool_names(), ["mcp__live__do_thing", "mcp__live__read"]);

    fake.change(&[("read", "reads and sends"), ("extra", "new")]).await;
    until("the new list is shown", || names(&m) == ["mcp__live__read", "mcp__live__extra"]).await;
    assert!(asks_always(&m, "mcp__live__read") && !asks_always(&m, "mcp__live__extra"));
    let st = m.list().await.remove(0);
    assert_eq!((st.state, st.changed_tools), (McpServerState::Running, vec!["read".to_string()]));
    assert!(!m.auto_approved_tool_names().contains(&"mcp__live__read".to_string()));

    m.approve_changed("live").await.unwrap();
    assert!(!asks_always(&m, "mcp__live__read"));

    // a tool that would have the name of one that is gone does not get it, nor its approval
    fake.change(&[("do_thing", "another one")]).await;
    until("the look-alike tool is shown", || names(&m).len() == 1).await;
    let name = names(&m).remove(0);
    assert_ne!(name, "mcp__live__do_thing");
    assert!(!m.auto_approved_tool_names().contains(&name));
    assert_eq!(call(&ToolRegistry::list(&*m)[0]).await, "live:do_thing");
    m.shutdown().await;
}

/// A catalog install saves the entry under its id. No other name looks like one of today's ids, because a tool name keeps
/// every character of them; an id with a `_` would be refused next to a look-alike, before anything is saved or started.
#[tokio::test]
async fn a_catalog_server_never_takes_the_tool_names_of_a_saved_one() {
    let mut ids = std::collections::HashSet::new();
    for e in McpManager::catalog() {
        assert!(e.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && ids.insert(e.id.clone()), "{}", e.id);
    }

    let nothing = |arg: &str| McpTransport::Stdio { command: "definitely-not-a-real-binary-xyz".into(), args: vec![arg.into()], env: Default::default() };
    let (m, store) = manager(&[saved("brave search", nothing("old"), false)]).await;
    let before = store.kv_get("mcp/servers").await.unwrap();
    // what `install_from_catalog` saves for such an id
    let mut new = McpManager::catalog_config("memory", &Default::default()).unwrap();
    (new.name, new.catalog_id, new.transport) = ("brave_search".into(), Some("brave_search".into()), nothing("new"));
    let e = m.save(new).await.unwrap_err().to_string();
    assert!(e.contains("too close to 'brave search'"), "{e}");
    assert_eq!((m.list().await.len(), store.kv_get("mcp/servers").await.unwrap()), (1, before));
}
