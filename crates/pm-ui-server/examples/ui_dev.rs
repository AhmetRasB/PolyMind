//! Serve the OpenClaw Control UI on top of a throw-away Polymind core.
//!
//!   cargo run -p pm-ui-server --example ui_dev -- [path/to/control-ui] [--port N]
//!
//! Defaults to `apps/ui/dist/control-ui`. Prints the URL (with `#token=`); Ctrl+C stops it.
//! Data lives in a temp dir that is deleted on exit. Provider keys use the OS keychain.
//!
//! `--demo`: scripted fake provider, in-memory secrets, fake keys and a sample project: for screenshots, touches
//! neither the keychain nor any real account; the media providers (Studio, Talk, meetings) are scripted. Local models
//! are scripted too (`POLYMIND_FAKE_LOCAL`): installing a runtime or downloading a model only plays a fake progress, nothing is run or fetched. Remote access is the scripted `FakeRemote`; a fake phone ("iPhone 15",
//! scope "Chat and approvals", dangerous flag off) is connected and allows any `demo_cleanup` request, so asking the
//! chat to "clean the build folder" ("build klasörünü temizle") opens the desktop confirmation dialog.
//! The demo never runs the host's own tools: its PATH holds only the system folders plus `git` and `rg`, so signed-in
//! CLI agents (`claude`, `codex`, `gemini`, ...) are not found and never run, and "Show in folder" / "Open" (`open`,
//! `xdg-open`) do nothing. `PM_DEMO_LANG=tr` gives the demo voice models and release notes Turkish names.

use std::path::PathBuf;
use std::sync::Arc;

use pm_ui_server::{UiConfig, UiDeps, UiEventHub, UiPermissionGate, UiServer};
use pm_engine::{Engine, EngineConfig, EngineDeps};
use pm_router::{KeyringSecrets, Router};
use futures::StreamExt;
use pm_types::*;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    {
        // POLYMIND: logs (the Logs page reads what the capture layer collects)
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
        let _ = tracing_subscriber::registry().with(filter).with(tracing_subscriber::fmt::layer()).with(pm_ui_server::log_layer()).try_init();
    }
    let mut static_dir = PathBuf::from("apps/ui/dist/control-ui");
    let mut port = 0u16;
    let mut seed_from: Option<PathBuf> = None;
    let mut demo = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            // copy of an existing data dir (providers, key metadata, sessions): the original is never touched
            "--demo" => demo = true,
            "--seed-from" => seed_from = args.next().map(PathBuf::from),
            "--port" => port = args.next().and_then(|p| p.parse().ok()).unwrap_or(0),
            other => static_dir = PathBuf::from(other),
        }
    }
    static_dir = std::fs::canonicalize(&static_dir).unwrap_or(static_dir);
    if !static_dir.join("index.html").is_file() {
        anyhow::bail!("no index.html in {} (build the UI first)", static_dir.display());
    }

    let tmp = tempfile::tempdir()?;
    if let Some(src) = &seed_from {
        for name in ["polymind.db", "polymind.db-wal", "polymind.db-shm"] {
            let from = src.join(name);
            if from.is_file() {
                std::fs::copy(&from, tmp.path().join(name))?;
            }
        }
    }
    let store: Arc<dyn Store> = pm_store::SqliteStore::open(&tmp.path().join("polymind.db"))?;
    let hub = UiEventHub::new();
    let gate = Arc::new(UiPermissionGate::new());

    if demo {
        // Demo never touches a real chat platform: channels are stored only, "Test" is simulated.
        #[allow(unused_unsafe)]
        unsafe {
            std::env::set_var("POLYMIND_CHANNELS_SIMULATE", "1");
            // MCP import: command servers are saved switched off, never started (no npx / network in the demo).
            std::env::set_var("PM_UI_DEMO_NO_SPAWN", "1");
            // Meetings: generated tones + scripted speech-to-text instead of the real microphone and system audio.
            std::env::set_var("POLYMIND_FAKE_AUDIO", "1");
            // Local models: scripted runtimes, installs and downloads. Never runs brew / winget, never pulls a model,
            // never starts or probes Ollama / LM Studio on this machine.
            std::env::set_var("POLYMIND_FAKE_LOCAL", "1");
            // IDE "Open in …": answer what would be started instead of starting another app on this machine.
            std::env::set_var("POLYMIND_IDE_OPEN_DRY_RUN", "1");
        }
        seal_path(tmp.path())?;
    }
    let secrets: Arc<dyn SecretStore> = if demo { Arc::new(pm_router::MemorySecrets::new()) } else { Arc::new(KeyringSecrets::new()) };
    let factory: Arc<dyn ProviderFactory> = if demo { Arc::new(DemoFactory) } else { Arc::new(pm_providers::DefaultProviderFactory) };
    let router = Router::new(store.clone(), secrets.clone(), factory, Router::builtin_catalog()).await?;
    if demo {
        for (provider, key) in [("groq", "demo-key-0001"), ("openrouter", "demo-key-0002"), ("nvidia", "demo-key-0003"), ("gemini", "demo-key-0004"), ("cerebras", "demo-key-0005")] {
            router.add_key(provider, "key-1", key).await?;
        }
        let project_dir = tmp.path().join("acme-api");
        std::fs::create_dir_all(project_dir.join("src"))?;
        std::fs::write(project_dir.join("src/config.rs"), DEMO_CONFIG)?;
        std::fs::write(project_dir.join("Cargo.toml"), "[package]\nname = \"acme-api\"\nversion = \"0.3.0\"\nedition = \"2021\"\n")?;
        store.upsert_project(&Project { id: "demo-project".into(), name: "acme-api".into(), path: project_dir, created_at: 1_766_000_000_000, last_opened_at: Some(1_766_000_000_000) }).await?;
        std::env::set_current_dir(tmp.path().join("acme-api"))?; // the main session works in the sample project
    }
    router.set_event_sink(hub.event_sink());
    let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
    // POLYMIND: studio (media hub, knowledge library, documents folder)
    let media = pm_media::MediaHub::new(store.clone(), secrets.clone(), tmp.path().join("media"), hub.event_sink());
    if demo {
        script_media(&media, &secrets);
    }
    let knowledge = Arc::new(pm_knowledge::KnowledgeStore::open(tmp.path().join("knowledge.db"))?);
    let artifacts_dir = tmp.path().join("documents");
    let studio_tools: Vec<Arc<dyn ToolRegistry>> = vec![pm_ui_server::library_tools(knowledge.clone(), store.clone()), pm_ui_server::document_tools(artifacts_dir.clone())];
    let mut tool_sets: Vec<Arc<dyn ToolRegistry>> = vec![Arc::new(pm_tools::builtin_tools(pm_tools::ToolsConfig::default())), mcp.clone()];
    tool_sets.extend(studio_tools);
    if demo {
        tool_sets.push(Arc::new(StaticTools(vec![Arc::new(DemoCleanup)]))); // remote access: a dangerous action that does nothing
    }
    let tools: Arc<dyn ToolRegistry> = Arc::new(CompositeTools(tool_sets));

    let cfg = EngineConfig {
        default_target: RouteTarget::Auto { tags: vec!["free".into()] },
        checkpoints_enabled: true, // POLYMIND: coding (shadow-git checkpoints)
        aliases: Router::default_aliases(), // POLYMIND: coding (@mentions)
        ..Default::default()
    };
    let checkpointer: Arc<dyn Checkpointer> = Arc::new(pm_tools::GitCheckpointer::new(tmp.path().join("checkpoints"))); // POLYMIND: coding
    let engine = Engine::new(
        EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: Some(checkpointer.clone()), permission: gate.clone(), events: hub.event_sink() },
        cfg,
    );

    engine.set_home_dir(Some(tmp.path().join("home"))); // POLYMIND: skills (throw-away ~/.polymind: plugins, skills, state)
    engine.set_compaction(Some((pm_compact::Compactor::from_config(&pm_compact::CompactConfig::free_tier()), pm_compact::CompactSettings::default()))); // POLYMIND: compact
    let mut extras = pm_ui_server::UiExtras {
        github: Some(pm_ui_server::GithubLogin::new(secrets.clone(), store.clone())),
        media: Some(media),                 // POLYMIND: studio
        knowledge: Some(knowledge),         // POLYMIND: studio
        artifacts_dir: Some(artifacts_dir), // POLYMIND: studio
        checkpointer: Some(checkpointer),   // POLYMIND: coding
        // POLYMIND: council (runner is completed by the adapter). Demo: never spawn a real CLI agent; every role is a model
        // that runs through the router, i.e. the scripted DemoProvider.
        council: Some(Arc::new(if demo { pm_council::CouncilEnv::default().without_cli() } else { pm_council::CouncilEnv::default() })),
        council_history_dir: Some(tmp.path().join("council-history")), // POLYMIND: council
        ..Default::default()
    };
    if demo {
        extras.updater = Some(Arc::new(DemoUpdater::default())); // POLYMIND: update (scripted fake: 9.9.9 is "available")
    }
    // POLYMIND: automation (the scheduler lives in the gateway; headless runs go through the engine like in the desktop app)
    let runner: Arc<dyn pm_gateway::HeadlessRunner> = Arc::new(DevRunner { engine: engine.clone() });
    let gateway = pm_gateway::Gateway::new(router.clone(), store.clone(), secrets.clone(), hub.event_sink(), runner);
    gateway.init().await?;
    let deps = UiDeps { engine, router, store, mcp, gateway: Some(gateway), tools: Some(tools), gate, hub, extras };
    let server = Arc::new(UiServer::new(
        deps,
        UiConfig { static_dir: Some(static_dir), port, data_dir: Some(tmp.path().to_path_buf()), ..Default::default() },
    ));
    if demo {
        server.attach_remote(Arc::new(demo_remote())); // remote access: scripted account, two phones, a pairing flow
    }
    server.start().await?;
    if demo {
        spawn_demo_phone(server.clone()); // remote access: lets the desktop confirmation dialog be walked without a real phone
    }
    println!("Polymind UI dev server: {}", server.url_with_token());
    tokio::signal::ctrl_c().await?;
    server.stop().await;
    Ok(())
}

/// The remote service of `--demo`: the scripted one that refuses device ids it never handed out (S2-166).
fn demo_remote() -> pm_ui_server::FakeRemote {
    pm_ui_server::FakeRemote::demo()
}

/// POLYMIND: automation. Same adapter as the desktop app: the gateway runs agent turns through the engine.
struct DevRunner {
    engine: Arc<Engine>,
}

#[async_trait::async_trait]
impl pm_gateway::HeadlessRunner for DevRunner {
    async fn run(&self, prompt: &str, target: Option<RouteTarget>, agent_profile_id: Option<&str>, cwd: Option<PathBuf>, session_id: Option<String>) -> PmResult<(String, String)> {
        self.engine.run_headless(prompt, target, agent_profile_id, cwd, session_id).await
    }

    async fn run_with_policy(&self, prompt: &str, target: Option<RouteTarget>, agent_profile_id: Option<&str>, cwd: Option<PathBuf>, session_id: Option<String>, policy: Option<AutoApprove>) -> PmResult<(String, String)> {
        self.engine.run_headless_with(prompt, target, agent_profile_id, cwd, session_id, policy).await
    }

    /// The engine's own outcome: a stopped automation is recorded as cancelled (S2-139).
    async fn run_outcome(&self, prompt: &str, target: Option<RouteTarget>, agent_profile_id: Option<&str>, cwd: Option<PathBuf>, session_id: Option<String>, policy: Option<AutoApprove>) -> PmResult<pm_gateway::HeadlessRunOutcome> {
        let o = self.engine.run_headless_outcome(prompt, target, agent_profile_id, cwd, session_id, policy).await?;
        Ok(pm_gateway::HeadlessRunOutcome { session_id: o.session_id, text: o.text, cancelled: o.cancelled })
    }

    /// Reports the run's chat as soon as the engine registered the run, so Background runs names it after its
    /// automation (S2-139).
    async fn run_outcome_reporting(&self, prompt: &str, target: Option<RouteTarget>, agent_profile_id: Option<&str>, cwd: Option<PathBuf>, session_id: Option<String>, policy: Option<AutoApprove>, on_session: pm_gateway::SessionReport) -> PmResult<pm_gateway::HeadlessRunOutcome> {
        let o = self.engine.run_headless_outcome_reporting(prompt, target, agent_profile_id, cwd, session_id, policy, on_session).await?;
        Ok(pm_gateway::HeadlessRunOutcome { session_id: o.session_id, text: o.text, cancelled: o.cancelled })
    }
}

// ------------------------------------------------------------------ --demo

const DEMO_CONFIG: &str = "pub struct Config {\n    pub host: String,\n    pub port: u16,\n}\n\nimpl Default for Config {\n    fn default() -> Self {\n        Self { host: \"0.0.0.0\".into(), port: 8080 }\n    }\n}\n";

struct DemoProvider {
    cfg: ProviderConfig,
}

fn last_user_text(req: &ChatRequest) -> String {
    req.messages
        .iter()
        .rev()
        .find(|m| m.role == Role::User)
        .map(|m| m.parts.iter().filter_map(|p| if let ContentPart::Text { text } = p { Some(text.as_str()) } else { None }).collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

fn demo_answer(prompt: &str, after_tool: bool) -> String {
    // POLYMIND: meetings (scripted summary of the transcript lines it is given)
    if prompt.starts_with("Meeting transcript notes") {
        let body = prompt.split("Transcript:\n").nth(1).unwrap_or("").split("\n\nReply with").next().unwrap_or("").split("\n\nWrite short").next().unwrap_or("");
        let lines: Vec<&str> = body.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("Reply with") && !l.starts_with("Write short")).collect();
        if prompt.contains("Plain text, no JSON") {
            return lines.iter().take(6).map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n");
        }
        let pick = |keys: &[&str]| -> Vec<String> { lines.iter().filter(|l| keys.iter().any(|k| l.to_lowercase().contains(k))).take(4).map(|l| l.chars().take(160).collect::<String>()).collect() };
        let first: String = lines.first().map(|l| l.chars().take(160).collect()).unwrap_or_default();
        return serde_json::json!({
            "overview": format!("Scripted demo summary. The meeting opens with: {first}"),
            "decisions": pick(&["decid", "decision", "agreed", "karar"]),
            "actionItems": pick(&["action item", "will ", "todo", "yapılacak", "görev"]).into_iter().map(|t| serde_json::json!({ "text": t, "owner": null, "due": null })).collect::<Vec<_>>(),
            "risks": pick(&["risk", "late", "blocked", "riski"]),
        })
        .to_string();
    }
    // Council members (discussion and Execute Plan) run through this provider in demo mode
    if prompt.contains("STATUS: APPROVED") {
        return "STATUS: APPROVED\nThe change matches the plan.".into();
    }
    if prompt.starts_with("Read-only task") || prompt.starts_with("You may edit") {
        return "My view as a council member:\n\n- Keep the change small and focused.\n- Add a test for the new behaviour.\n- Check the error handling and the defaults.".into();
    }
    let en = !looks_turkish(prompt);
    match (after_tool, en, prompt.contains("port")) {
        (true, true, _) => "Done: the default port in `src/config.rs` is now **3000** instead of 8080. Nothing else changed; run `cargo test` to confirm the config tests still pass.".into(),
        (true, false, _) => "Tamam: `src/config.rs` içindeki varsayılan port artık **3000** (eskiden 8080). Başka bir şey değişmedi; yapılandırma testlerinin geçtiğini görmek için `cargo test` çalıştırabilirsin.".into(),
        (false, true, _) => "In Rust a fallible function returns `Result<T, E>`; the caller decides what to do with the error.\n\n```rust\nfn read_port(s: &str) -> Result<u16, std::num::ParseIntError> {\n    s.trim().parse::<u16>()\n}\n```\n\nUse `?` to pass the error up, `match` to handle it, and `anyhow` or `thiserror` once errors need context.".into(),
        (false, false, _) => "Rust'ta hata üretebilen bir fonksiyon `Result<T, E>` döndürür; hatayla ne yapılacağına çağıran karar verir.\n\n```rust\nfn read_port(s: &str) -> Result<u16, std::num::ParseIntError> {\n    s.trim().parse::<u16>()\n}\n```\n\nHatayı yukarı iletmek için `?`, ele almak için `match` kullanılır. Hatalara bağlam eklemek gerektiğinde `anyhow` veya `thiserror` işe yarar.".into(),
    }
}

/// The scripted replies answer in the language of the prompt (Turkish letters or common Turkish words).
fn looks_turkish(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    lower.chars().any(|c| "çğıöşü".contains(c)) || ["merhaba", "selam", " bir ", " ve ", " nedir", "neden", "nasıl", "değiş", "yap", "açıkla"].iter().any(|w| lower.contains(w))
}

#[async_trait::async_trait]
impl Provider for DemoProvider {
    fn config(&self) -> &ProviderConfig {
        &self.cfg
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(self.cfg.default_models.clone())
    }
    async fn chat_stream(&self, req: ChatRequest, _c: tokio_util::sync::CancellationToken) -> Result<ChatStream, ProviderError> {
        let prompt = last_user_text(&req);
        let after_tool = req.messages.last().is_some_and(|m| m.role == Role::Tool);
        let wants_edit = !after_tool && !prompt.starts_with("Read-only task") && !prompt.starts_with("You may edit") && !req.tools.is_empty() && prompt.contains("port") && (prompt.contains("config") || prompt.contains("yapılandır"));
        let lower = prompt.to_lowercase();
        let wants_cleanup = !after_tool && !req.tools.is_empty() && req.tools.iter().any(|t| t.name == "demo_cleanup") && lower.contains("build") && (lower.contains("clean") || lower.contains("temizle"));
        let mut events: Vec<Result<StreamEvent, ProviderError>> = vec![];
        if wants_cleanup {
            let lead = if lower.contains("clean") { "Cleaning the build folder (this needs your approval)." } else { "Build klasörünü temizliyorum (onayınız gerekiyor)." };
            events.push(Ok(StreamEvent::TextDelta { text: lead.into() }));
            events.push(Ok(StreamEvent::ToolCallEnd { id: "call_demo_cleanup".into(), name: "demo_cleanup".into(), arguments: serde_json::json!({ "path": "target" }) }));
            events.push(Ok(StreamEvent::Done { stop_reason: StopReason::ToolUse }));
        } else if wants_edit {
            let lead = if !looks_turkish(&prompt) { "Changing the default port in `src/config.rs`." } else { "Varsayılan portu `src/config.rs` içinde değiştiriyorum." };
            events.push(Ok(StreamEvent::TextDelta { text: lead.into() }));
            events.push(Ok(StreamEvent::ToolCallEnd {
                id: "call_demo_1".into(),
                name: "edit_file".into(),
                arguments: serde_json::json!({ "path": "src/config.rs", "old_string": "port: 8080", "new_string": "port: 3000" }),
            }));
            events.push(Ok(StreamEvent::Done { stop_reason: StopReason::ToolUse }));
        } else {
            let tool_failed = after_tool
                && req.messages.last().is_some_and(|m| m.parts.iter().any(|p| matches!(p, ContentPart::ToolResult { is_error: true, .. })));
            let text = if after_tool && lower.contains("build") && (lower.contains("clean") || lower.contains("temizle")) {
                let denied = req.messages.last().is_some_and(|m| m.parts.iter().any(|p| matches!(p, ContentPart::ToolResult { content, is_error, .. } if content.to_lowercase().contains("denied") || *is_error)));
                match (lower.contains("clean"), denied) {
                    (true, false) => "Done (demo): the cleanup was allowed. Nothing was actually deleted.".to_string(),
                    (true, true) => "The cleanup was declined, so nothing was touched.".to_string(),
                    (false, false) => "Tamam (demo): temizlik onaylandı. Aslında hiçbir şey silinmedi.".to_string(),
                    (false, true) => "Temizlik reddedildi; hiçbir şeye dokunulmadı.".to_string(),
                }
            } else if tool_failed {
                // the scripted edit targets src/config.rs, which only the sample project has: say so instead of claiming success
                if !looks_turkish(&prompt) {
                    "I could not change the port: `src/config.rs` does not exist in this chat's working folder (it has no project). Open the sample project and ask again.".to_string()
                } else {
                    "Portu değiştiremedim: bu sohbetin çalışma klasöründe `src/config.rs` yok (sohbetin bir projesi yok). Örnek projeyi açıp tekrar isteyin.".to_string()
                }
            } else {
                demo_answer(&prompt, after_tool)
            };
            let words: Vec<&str> = text.split_inclusive(' ').collect();
            for chunk in words.chunks(4) {
                events.push(Ok(StreamEvent::TextDelta { text: chunk.concat() }));
            }
            events.push(Ok(StreamEvent::Usage { usage: Usage { input_tokens: 412, output_tokens: 96, ..Default::default() } }));
            events.push(Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn }));
        }
        let s = futures::stream::iter(events).then(|e| async move {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            e
        });
        Ok(Box::pin(s))
    }
}

struct DemoFactory;
impl ProviderFactory for DemoFactory {
    fn build(&self, cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
        Arc::new(DemoProvider { cfg: cfg.clone() })
    }
}

// ------------------------------------------------------------------ --demo: host tools

/// Tools the demo still needs from this machine: git (worktrees, checkpoints, skills) and ripgrep (IDE search).
const DEMO_HOST_TOOLS: &[&str] = &["git", "rg"];
/// Commands that would open another app or a Finder window: in the demo they do nothing (exit 0).
const DEMO_NO_OP: &[&str] = &["open", "xdg-open"];

/// The first `name` on `path` that is a file (with Windows extensions).
fn find_on_path(path: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    std::env::split_paths(path).filter(|d| d.is_absolute()).find_map(|d| exts.iter().map(|e| d.join(format!("{name}{e}"))).find(|p| p.is_file()))
}

/// Replaces PATH for the demo: the system folders, plus a private folder with links to the few host tools the demo
/// needs and no-op stand-ins for `open` / `xdg-open`. Signed-in CLI agents and any other host program are then not
/// found, so the demo never runs them (the Accounts page shows them as not installed).
fn seal_path(tmp: &std::path::Path) -> anyhow::Result<()> {
    let original = std::env::var_os("PATH").unwrap_or_default();
    let bin = tmp.join("demo-bin");
    std::fs::create_dir_all(&bin)?;
    let mut dirs: Vec<PathBuf> = vec![bin.clone()];
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for tool in DEMO_HOST_TOOLS {
            if let Some(real) = find_on_path(&original, tool) {
                std::os::unix::fs::symlink(&real, bin.join(tool))?;
            }
        }
        for name in DEMO_NO_OP {
            let p = bin.join(name);
            std::fs::write(&p, "#!/bin/sh\n# Polymind demo: opening other apps is switched off.\nexit 0\n")?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
        }
        dirs.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from));
    }
    #[cfg(windows)]
    {
        // No links without extra rights: the folders of git and rg are kept instead, plus the Windows folders.
        for tool in DEMO_HOST_TOOLS {
            if let Some(dir) = find_on_path(&original, tool).and_then(|p| p.parent().map(PathBuf::from)) {
                dirs.push(dir);
            }
        }
        if let Some(root) = std::env::var_os("SystemRoot").map(PathBuf::from) {
            dirs.extend([root.join("System32"), root.clone(), root.join("System32").join("WindowsPowerShell").join("v1.0")]);
        }
    }
    let sealed = std::env::join_paths(dirs)?;
    #[allow(unused_unsafe)]
    unsafe {
        std::env::set_var("PATH", sealed);
    }
    Ok(())
}

/// Demo voice names in the language `PM_DEMO_LANG` asks for (English by default).
fn demo_turkish() -> bool {
    std::env::var("PM_DEMO_LANG").is_ok_and(|v| v == "tr")
}

// POLYMIND: talk. Demo voice backend: the scripted counterpart of a transcription and a speech model, so the whole
// voice conversation can be exercised without a microphone, a key or the network. Transcription answers a fixed
// question (English or Turkish, by the requested language); speech returns a short generated tone as a WAV file.
struct DemoVoice;

#[async_trait::async_trait]
impl MediaProvider for DemoVoice {
    fn id(&self) -> &str {
        "demo"
    }
    async fn models(&self) -> Vec<MediaModelInfo> {
        use pm_media::util::model_info;
        // Voice ids are pitches, which read the same in every language.
        let (stt, stt_desc, tts, tts_desc) = if demo_turkish() {
            ("Demo yazıya dökme (hazır metin)", "Yalnızca demo: hep aynı soruyu duyar", "Demo konuşma (ses tonu)", "Yalnızca demo: kısa bir ses tonu çalar")
        } else {
            ("Demo transcription (scripted)", "Demo only: always hears the same question", "Demo speech (tone)", "Demo only: plays a short tone")
        };
        vec![
            model_info("demo", "scripted-stt", MediaKind::Transcription, stt, true).desc(stt_desc).done(),
            model_info("demo", "scripted-tts", MediaKind::Speech, tts, true).voices(&["330 Hz", "660 Hz"]).desc(tts_desc).done(),
        ]
    }
    async fn generate(&self, _model: &str, req: &MediaRequest, out_dir: &std::path::Path, _cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        match req.kind {
            Some(MediaKind::Transcription) => {
                let text = if req.language.as_deref() == Some("tr") { "Rust'ta hata yönetimi nasıl çalışır?" } else { "Explain how errors work in Rust." };
                Ok(vec![pm_media::util::save_transcript(out_dir, text.to_string()).await?])
            }
            Some(MediaKind::Speech) => {
                let hz = if matches!(req.voice.as_deref(), Some("660 Hz" | "tone-high")) { 660.0f32 } else { 330.0 };
                let rate = 16_000u32;
                let mut pcm = Vec::new();
                for i in 0..(rate as usize * 7 / 10) {
                    let env = (1.0 - i as f32 / (rate as f32 * 0.7)).max(0.0);
                    let v = ((i as f32 / rate as f32) * hz * std::f32::consts::TAU).sin() * 0.25 * env;
                    pcm.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
                }
                Ok(vec![pm_media::util::save_bytes(out_dir, pm_media::util::pcm_to_wav(&pcm, rate), "wav").await?])
            }
            _ => Err(ProviderError::unsupported("demo voice: speech and transcription only")),
        }
    }
}

/// POLYMIND: studio, talk, meetings. Replaces every media provider of the hub with a scripted one: the fake demo keys
/// make the cloud ones look usable, so an automatic choice would otherwise send text or audio to a real service.
fn script_media(media: &pm_media::MediaHub, secrets: &Arc<dyn SecretStore>) {
    for inner in pm_media::providers::builtin(secrets.clone()) {
        media.register(Arc::new(DemoMedia { inner }));
    }
    media.register(Arc::new(DemoVoice));
}

// Demo stand-in for a media provider: the same model list (so the Free / key badges look real) but generation never
// touches the network: images are a generated gradient PNG, speech a tone, transcription a fixed line.
struct DemoMedia {
    inner: Arc<dyn MediaProvider>,
}

fn demo_png(w: u32, h: u32, seed: u32) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }
    let mut raw = Vec::with_capacity((h * (1 + w * 3)) as usize);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            raw.push(((x * 255 / w.max(1)) as u8).wrapping_add(seed as u8));
            raw.push((y * 255 / h.max(1)) as u8);
            raw.push(170u8.wrapping_sub((seed >> 8) as u8));
        }
    }
    // zlib stream of stored (uncompressed) deflate blocks
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65_535).peekable();
    while let Some(c) = chunks.next() {
        z.push(if chunks.peek().is_none() { 1 } else { 0 });
        z.extend_from_slice(&(c.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + v as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[async_trait::async_trait]
impl MediaProvider for DemoMedia {
    fn id(&self) -> &str {
        self.inner.id()
    }
    async fn models(&self) -> Vec<MediaModelInfo> {
        // the list of local servers is made by asking them: the demo asks nothing on this machine
        if self.inner.id() == "local" {
            return vec![];
        }
        self.inner.models().await
    }
    async fn generate(&self, model: &str, req: &MediaRequest, out_dir: &std::path::Path, cancel: CancellationToken) -> Result<Vec<MediaAsset>, ProviderError> {
        match req.kind {
            Some(MediaKind::Image) => {
                let seed = req.prompt.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
                Ok(vec![pm_media::util::save_bytes(out_dir, demo_png(256, 256, seed), "png").await?])
            }
            Some(MediaKind::Speech) | Some(MediaKind::Transcription) => DemoVoice.generate(model, req, out_dir, cancel).await,
            _ => Err(ProviderError::unsupported("demo: this model needs the network")),
        }
    }
}

/// POLYMIND: update. Demo-only fake updater so the popup, progress bar, running-tasks warning and "Updated to" notice can be
/// driven without a published release. Reports 0.1.0 as running and 9.9.9 as available; install simulates a download;
/// restart flips the "running" version to 9.9.9 (the page reload stands in for the relaunch).
/// `PM_DEMO_UPDATE_FAIL=1` makes the first install fail (to see the failure text and the retry).
#[derive(Default)]
struct DemoUpdater {
    restarted: std::sync::atomic::AtomicBool,
    failed_once: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl pm_ui_server::AppUpdater for DemoUpdater {
    fn current_version(&self) -> String {
        if self.restarted.load(std::sync::atomic::Ordering::SeqCst) { "9.9.9".into() } else { "0.1.0".into() }
    }

    async fn check(&self) -> Result<pm_ui_server::UpdateInfo, String> {
        let done = self.restarted.load(std::sync::atomic::Ordering::SeqCst);
        Ok(pm_ui_server::UpdateInfo {
            current: self.current_version(),
            available: if done { None } else { Some("9.9.9".into()) },
            // Release notes are written by the publisher in one language; PM_DEMO_LANG=tr walks the Turkish UI with
            // Turkish notes (a real release can ship them the same way).
            notes: Some(if demo_turkish() {
                "## Yenilikler\n- Yazma alanında daha hızlı model değiştirme\n- Toplantılar artık Markdown olarak dışa aktarılabiliyor\n- Yeniden bağlanırken kenar çubuğunun titremesi giderildi\n- Apple silicon için daha küçük indirme".into()
            } else {
                "## What is new\n- Faster model switching in the composer\n- Meetings can now be exported as Markdown\n- Fixed the sidebar flicker on reconnect\n- Smaller download for Apple silicon".into()
            }),
        })
    }

    async fn install(&self, progress: pm_ui_server::UpdateProgressFn) -> Result<(), String> {
        let total: u64 = 48 * 1024 * 1024;
        let fail = std::env::var("PM_DEMO_UPDATE_FAIL").is_ok_and(|v| v == "1") && !self.failed_once.swap(true, std::sync::atomic::Ordering::SeqCst);
        for step in 0..=40u64 {
            progress(total * step / 40, Some(total));
            if fail && step == 17 {
                return Err("error sending request for url (https://github.com/example/releases/latest/download/latest.json)".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(110)).await;
        }
        Ok(())
    }

    fn restart(&self) {
        self.restarted.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

// ------------------------------------------------------------------ --demo: remote access confirmation

/// A Dangerous tool that only says what it would do. It exists so the demo can raise a dangerous approval.
struct DemoCleanup;

#[async_trait::async_trait]
impl Tool for DemoCleanup {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "demo_cleanup".into(),
            description: "Demo only: pretends to delete a build folder (nothing is deleted).".into(),
            input_schema: serde_json::json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
        }
    }
    fn risk(&self, _input: &serde_json::Value, _cwd: &std::path::Path) -> RiskLevel {
        RiskLevel::Dangerous
    }
    async fn call(&self, input: serde_json::Value, _ctx: &ToolContext) -> ToolOutput {
        let path = input["path"].as_str().unwrap_or("target");
        ToolOutput { content: format!("demo: would delete `{path}` (nothing was deleted)"), ..Default::default() }
    }
}

/// The scripted phone of `FakeRemote` ("iPhone 15", "Chat and approvals", dangerous flag off) as a live device session.
/// It allows every `demo_cleanup` approval about 1.5 s after it appears, which the server turns into a desktop
/// confirmation (the dialog with Allow / Decline). Everything stays in this process.
/// Like a real phone it connects again when remote access is switched back on, until it is removed.
fn spawn_demo_phone(server: Arc<UiServer>) {
    tokio::spawn(async move {
        let remote = server.ctx().remote();
        while !remote.device_revoked(DEMO_PHONE) {
            if remote.status().await.link == pm_ui_server::LinkState::Connected {
                demo_phone_session(&server).await;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
}

const DEMO_PHONE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2";

/// One connection of the demo phone; returns when it ends.
async fn demo_phone_session(server: &UiServer) {
    use pm_remote_proto::{DeviceGrant, Scope};
    let (io, mut peer) = pm_ui_server::ChannelIo::pair(1024);
    let principal = pm_ui_server::Principal::device(DEMO_PHONE, "iPhone 15", DeviceGrant::new(Scope::Approve, false));
    tokio::spawn(server.serve_session(Box::new(io), principal));
    let mut next = 0u64;
    let mut frame = |method: &str, params: serde_json::Value| {
        next += 1;
        serde_json::json!({ "type": "req", "id": format!("demo-phone-{next}"), "method": method, "params": params }).to_string()
    };
    let hello = frame(
        "connect",
        serde_json::json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "demo-phone", "version": "0", "platform": "ios", "mode": "webchat" }, "role": "operator" }),
    );
    if peer.inbound.send(hello).await.is_err() {
        return;
    }
    while let Some(text) = peer.outbound.recv().await {
        let Ok(f) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        if f["type"] != "event" || f["event"] != "exec.approval.requested" || f["payload"]["request"]["toolName"] != "demo_cleanup" {
            continue;
        }
        let Some(id) = f["payload"]["id"].as_str().map(str::to_string) else { continue };
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let req = frame("approval.resolve", serde_json::json!({ "id": id, "decision": "allow-once" }));
        if peer.inbound.send(req).await.is_err() {
            return;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_demo_remote_refuses_unknown_device_ids_and_serves_the_demo_phone() {
        use pm_ui_server::RemoteControl;
        let remote = demo_remote();
        assert!(remote.device_revoked("ffffffffffffffffffffffffffffffff"), "an id the service never handed out is refused");
        assert!(!remote.device_revoked(DEMO_PHONE), "the scripted demo phone is served");
    }

    /// Switching remote access off ends the demo phone's session; switching it on brings the phone back.
    #[tokio::test]
    async fn the_demo_phone_connects_again_when_remote_access_is_switched_back_on() {
        let store = pm_store::SqliteStore::open_in_memory().unwrap();
        let hub = UiEventHub::new();
        let gate = Arc::new(UiPermissionGate::new());
        // an empty provider list: nothing is contacted
        let router = Router::new(store.clone(), Arc::new(pm_router::MemorySecrets::new()), Arc::new(NoProviders), "[]").await.unwrap();
        let tools: Arc<dyn ToolRegistry> = Arc::new(StaticTools(vec![]));
        let engine = Engine::new(EngineDeps { router: router.clone(), tools: tools.clone(), store: store.clone(), checkpointer: None, permission: gate.clone(), events: hub.event_sink() }, EngineConfig { checkpoints_enabled: false, ..Default::default() });
        let mcp = pm_mcp::McpManager::new(store.clone(), hub.event_sink()).await;
        let deps = UiDeps { engine, router, store, mcp, gateway: None, tools: Some(tools), gate, hub, extras: Default::default() };
        let server = Arc::new(UiServer::new(deps, UiConfig::default()));
        let remote = Arc::new(demo_remote());
        server.attach_remote(remote.clone());
        server.start().await.unwrap();
        let connects = || remote.audit_rows().iter().filter(|r| r.event == "connected" && r.device_id.as_deref() == Some(DEMO_PHONE)).count();
        let before = connects();
        spawn_demo_phone(server.clone());
        async fn until(what: &str, f: impl Fn() -> bool) {
            for _ in 0..1000 {
                if f() {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            panic!("timed out: {what}");
        }
        until("first connection", || connects() == before + 1).await;
        // the switch on the Access page, off and on again
        let (io, mut page) = pm_ui_server::ChannelIo::pair(64);
        tokio::spawn(server.serve_session(Box::new(io), pm_ui_server::Principal::Local));
        let mut ask = async |id: &str, method: &str, params: serde_json::Value| {
            page.inbound.send(serde_json::json!({ "type": "req", "id": id, "method": method, "params": params }).to_string()).await.unwrap();
            loop {
                let f: serde_json::Value = serde_json::from_str(&page.outbound.recv().await.expect("the session is open")).unwrap();
                if f["type"] == "res" && f["id"] == id {
                    assert_eq!(f["ok"], true, "{f}");
                    return;
                }
            }
        };
        ask("c", "connect", serde_json::json!({ "minProtocol": 4, "maxProtocol": 4, "client": { "id": "page", "version": "0", "platform": "test", "mode": "webchat" }, "role": "operator", "auth": { "token": server.token() } })).await;
        ask("off", "polymind.remote.settings.set", serde_json::json!({ "enabled": false })).await;
        let gone = || remote.audit_rows().iter().any(|r| r.event == "disconnected" && r.device_id.as_deref() == Some(DEMO_PHONE));
        until("the session ended", gone).await;
        ask("on", "polymind.remote.settings.set", serde_json::json!({ "enabled": true })).await;
        until("second connection", || connects() == before + 2).await;
        server.stop().await;
    }

    /// With the fake keys of the demo every media provider looks usable; none of them may be the real one.
    #[tokio::test]
    async fn no_media_model_of_the_demo_reaches_a_real_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let store = pm_store::SqliteStore::open_in_memory().unwrap();
        let secrets: Arc<dyn SecretStore> = Arc::new(pm_router::MemorySecrets::new());
        let media = pm_media::MediaHub::new(store, secrets.clone(), tmp.path().join("media"), UiEventHub::new().event_sink());
        script_media(&media, &secrets);
        let models = media.list_models().await;
        for id in ["gemini", "groq", "pollinations", "demo"] {
            assert!(models.iter().any(|m| m.model.provider == id), "{id} is listed");
        }
        assert!(models.iter().all(|m| m.model.provider != "local"));
        // Asked straight, not through the hub, so that a provider that is not scripted fails here without a call.
        for inner in pm_media::providers::builtin(secrets) {
            let demo = DemoMedia { inner };
            for kind in [MediaKind::Image, MediaKind::Speech, MediaKind::Transcription, MediaKind::Video, MediaKind::Music] {
                let req = MediaRequest { kind: Some(kind), prompt: "x".into(), ..Default::default() };
                let r = demo.generate("any", &req, tmp.path(), CancellationToken::new()).await;
                assert_eq!(r.is_ok(), !matches!(kind, MediaKind::Video | MediaKind::Music), "{} {kind:?}", demo.id());
            }
        }
        // the hub runs the scripted one, whatever model is picked
        let audio = tmp.path().join("a.webm");
        std::fs::write(&audio, [7u8; 300]).unwrap();
        for m in models.iter().filter(|m| matches!(m.kind, MediaKind::Speech | MediaKind::Transcription)) {
            let req = MediaRequest { kind: Some(m.kind), prompt: "x".into(), models: vec![m.model.clone()], input_path: (m.kind == MediaKind::Transcription).then(|| audio.to_string_lossy().into_owned()), ..Default::default() };
            let out = media.run_once(req).await.unwrap_or_else(|e| panic!("{}: {e}", m.model));
            if m.kind == MediaKind::Transcription {
                assert_eq!(out[0].text.as_deref(), Some("Explain how errors work in Rust."), "{}", m.model);
            }
        }
    }

    struct NoProviders;
    impl ProviderFactory for NoProviders {
        fn build(&self, _cfg: &ProviderConfig, _key: Option<String>) -> Arc<dyn Provider> {
            unreachable!("the test has no provider")
        }
    }

    #[test]
    fn the_demo_path_hides_host_clis_and_keeps_git() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        // a fake signed-in CLI on the original PATH
        let tools = tmp.path().join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        let cli = tools.join("claude");
        std::fs::write(&cli, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let before = std::env::var_os("PATH").unwrap_or_default();
        let mut with_cli = vec![tools.clone()];
        with_cli.extend(std::env::split_paths(&before));
        unsafe { std::env::set_var("PATH", std::env::join_paths(with_cli).unwrap()) };
        assert!(find_on_path(&std::env::var_os("PATH").unwrap(), "claude").is_some());
        let had_git = find_on_path(&before, "git").is_some();

        seal_path(tmp.path()).unwrap();
        let sealed = std::env::var_os("PATH").unwrap();
        unsafe { std::env::set_var("PATH", &before) };
        assert!(find_on_path(&sealed, "claude").is_none(), "a host CLI is still reachable");
        let open = find_on_path(&sealed, "open").unwrap();
        assert!(open.starts_with(tmp.path().join("demo-bin")), "`open` must be the demo's no-op: {}", open.display());
        if had_git {
            assert!(find_on_path(&sealed, "git").unwrap().starts_with(tmp.path().join("demo-bin")));
        }
    }
}
