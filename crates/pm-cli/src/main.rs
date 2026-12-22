//! `polymind`: minimal headless runner used to verify the Rust backend end-to-end against real
//! models (no UI). Wires SqliteStore + Router + tools + Engine exactly like the desktop app.
//!
//! ```text
//! polymind models [--free]
//! polymind chat [-m provider/model] "prompt"
//! polymind run --cwd <dir> [-m provider/model] [--plan] "task"
//! polymind ask <alias> "prompt"
//! polymind providers
//! polymind keys add <provider> [--label L]   (key read from stdin, never echoed)
//! polymind keys list [provider]
//! polymind keys rm <provider> [--label L]
//! ```

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use futures::StreamExt;
use pm_engine::{CreateSessionArgs, Engine, EngineConfig, EngineDeps, SendArgs};
use pm_router::{KeyringSecrets, Router};
use pm_store::SqliteStore;
use pm_tools::{builtin_tools, GitCheckpointer, ToolsConfig};
use pm_types::*;
use tokio::sync::mpsc;

#[derive(Parser)]
#[command(name = "polymind", version, about = "Polymind headless smoke runner")]
struct Cli {
    /// Where the SQLite database / checkpoints live (default: a folder in the OS temp dir).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List models of every usable provider.
    Models {
        /// Only free / subscription / local models.
        #[arg(long)]
        free: bool,
        /// Do not query providers for fresh model lists (catalog defaults only).
        #[arg(long)]
        offline: bool,
    },
    /// One plain chat turn (no tools); streams the answer to stdout.
    Chat {
        /// provider/model, @alias, `auto` or `free` (default: auto free).
        #[arg(short, long)]
        model: Option<String>,
        prompt: Vec<String>,
    },
    /// Agent mode with tools, scoped to a folder.
    Run {
        #[arg(long)]
        cwd: PathBuf,
        #[arg(short, long)]
        model: Option<String>,
        /// Plan mode (read-only exploration).
        #[arg(long)]
        plan: bool,
        task: Vec<String>,
    },
    /// Ask one model alias (claude, gpt, gemini, deepseek, llama, ...) a question.
    Ask { alias: String, prompt: Vec<String> },
    /// List providers with tier, enabled state, key status and signup URL.
    Providers,
    /// Manage API keys stored in the OS keychain (values are never printed).
    Keys {
        #[command(subcommand)]
        cmd: KeysCmd,
    },
}

#[derive(Subcommand)]
enum KeysCmd {
    /// Add or replace a key. Reads the key from the terminal without echo (or from piped stdin).
    Add {
        provider: String,
        #[arg(long, default_value = "default")]
        label: String,
    },
    /// List stored keys (masked), optionally for one provider.
    List { provider: Option<String> },
    /// Remove a stored key.
    Rm {
        provider: String,
        #[arg(long, default_value = "default")]
        label: String,
    },
}

/// Auto-allows everything inside the project folder (reads, edits, commands), refuses the rest.
struct FolderGate;

#[async_trait::async_trait]
impl PermissionGate for FolderGate {
    async fn request(&self, req: PermissionRequest) -> PermissionDecision {
        if is_allowed(req.risk) {
            PermissionDecision::Allow
        } else {
            PermissionDecision::Deny { reason: Some(format!("CLI smoke runner refuses {:?} actions outside the folder", req.risk)) }
        }
    }
}

fn is_allowed(risk: RiskLevel) -> bool {
    matches!(risk, RiskLevel::ReadOnly | RiskLevel::Write | RiskLevel::ExecuteSafe | RiskLevel::Execute | RiskLevel::Network | RiskLevel::Mcp)
}

struct App {
    router: Arc<Router>,
    engine: Arc<Engine>,
    rx: mpsc::UnboundedReceiver<AgentEvent>,
}

async fn build(data_dir: Option<PathBuf>) -> PmResult<App> {
    let dir = data_dir.unwrap_or_else(|| std::env::temp_dir().join("polymind-cli"));
    std::fs::create_dir_all(&dir)?;
    let store = SqliteStore::open(&dir.join("polymind.db"))?;
    let store_dyn: Arc<dyn Store> = store;
    let secrets: Arc<dyn SecretStore> = Arc::new(KeyringSecrets::new());
    let factory: Arc<dyn ProviderFactory> = Arc::new(pm_providers::DefaultProviderFactory);
    let router = Router::new(store_dyn.clone(), secrets, factory, Router::builtin_catalog()).await?;
    let (tx, rx) = mpsc::unbounded_channel();
    let events = EventSink::new(move |e| {
        let _ = tx.send(e);
    });
    router.set_event_sink(events.clone());
    let router_dyn: Arc<dyn ModelRouter> = router.clone();
    let tools: Arc<dyn ToolRegistry> = Arc::new(builtin_tools(ToolsConfig::default()));
    let checkpointer = Arc::new(GitCheckpointer::new(dir.clone()));

    let mut cfg = EngineConfig::default();
    cfg.aliases = Router::default_aliases();
    cfg.auto_approve.edit_project = true;
    cfg.auto_approve.execute_safe = true;
    cfg.auto_approve.execute_all = true;
    cfg.auto_approve.notify = false;
    let engine = Engine::new(
        EngineDeps {
            router: router_dyn,
            tools,
            store: store_dyn,
            checkpointer: Some(checkpointer as Arc<dyn Checkpointer>),
            permission: Arc::new(FolderGate),
            events,
        },
        cfg,
    );
    // Token saver (terse replies, compacted tool output): the CLI is mostly used on small free quotas.
    engine.set_compaction(Some((pm_compact::Compactor::from_config(&pm_compact::CompactConfig::free_tier()), pm_compact::CompactSettings::default())));
    Ok(App { router, engine, rx })
}

fn join(words: &[String]) -> String {
    words.join(" ")
}

fn one_line(s: &str, n: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > n {
        let mut t: String = flat.chars().take(n).collect();
        t.push_str("...");
        t
    } else {
        flat
    }
}

/// First 8 characters of an id (char-safe: never slices inside a multi-byte character).
fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// Joins positional words into the prompt; refuses an empty / whitespace-only prompt instead of
/// sending a blank turn to the model.
fn require_text(words: &[String], what: &str) -> Result<String, String> {
    let text = join(words);
    if text.trim().is_empty() {
        return Err(format!("{what} is empty"));
    }
    Ok(text)
}

fn parse_target(s: Option<&str>, aliases: &[ModelAlias]) -> Result<RouteTarget, String> {
    let Some(raw) = s else { return Ok(RouteTarget::Auto { tags: vec!["free".into()] }) };
    let h = raw.trim().trim_start_matches('@');
    if let Some(a) = aliases.iter().find(|a| a.handle.trim_start_matches('@').eq_ignore_ascii_case(h)) {
        return Ok(a.target.clone());
    }
    match h.to_lowercase().as_str() {
        "auto" => return Ok(RouteTarget::Auto { tags: vec![] }),
        "free" => return Ok(RouteTarget::Auto { tags: vec!["free".into()] }),
        _ => {}
    }
    let m: ModelRef = h.parse()?;
    Ok(RouteTarget::Model { model: m, fallbacks: vec![] })
}

async fn cmd_models(app: &App, free: bool, offline: bool) -> Result<(), String> {
    if !offline {
        // A slow or failing refresh must not hide the catalog defaults: warn and list what we have.
        match tokio::time::timeout(Duration::from_secs(40), app.router.refresh()).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("warning: refresh failed: {e}"),
            Err(_) => eprintln!("warning: refresh timed out after 40s, showing cached / catalog models"),
        }
    }
    let mut models = app.router.list_models().await;
    if free {
        models.retain(|m| m.free);
    }
    models.sort_by(|a, b| (&a.provider, &a.id).cmp(&(&b.provider, &b.id)));
    for m in &models {
        println!(
            "{}/{}\t{}{}{}",
            m.provider,
            m.id,
            if m.capabilities.tools { "tools " } else { "" },
            if m.capabilities.vision { "vision " } else { "" },
            if m.free { "free" } else { "" }
        );
    }
    eprintln!("{} model(s)", models.len());
    Ok(())
}

/// Stream one request through the router and print text deltas. Returns (model, text).
async fn stream_to_stdout(app: &App, target: &RouteTarget, prompt: &str) -> Result<(), String> {
    let model = match target {
        RouteTarget::Model { model, .. } => model.model.clone(),
        _ => String::new(),
    };
    let req = ChatRequest { model, messages: vec![Message::user_text(prompt)], ..Default::default() };
    let router: Arc<dyn ModelRouter> = app.router.clone();
    let cancel = CancellationToken::new();
    let (used, mut stream) = router
        .chat_stream(target, &RoutingPrefs::default(), req, cancel.clone())
        .await
        .map_err(|e| format!("{e}"))?;
    eprintln!("[model: {used}]");
    let mut out = std::io::stdout();
    let mut err: Option<String> = None;
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        let item = tokio::select! {
            _ = &mut interrupt => {
                cancel.cancel();
                err = Some("interrupted".into());
                break;
            }
            item = stream.next() => match item { Some(i) => i, None => break },
        };
        match item {
            Ok(StreamEvent::TextDelta { text }) => {
                let _ = write!(out, "{text}");
                let _ = out.flush();
            }
            Ok(StreamEvent::Usage { usage }) => eprintln!("\n[usage: in {} out {}]", usage.input_tokens, usage.output_tokens),
            Ok(_) => {}
            Err(e) => {
                err = Some(e.to_string());
                break;
            }
        }
    }
    println!();
    match err {
        Some(e) => Err(format!("stream error: {e}")),
        None => Ok(()),
    }
}

async fn cmd_run(app: &mut App, cwd: &Path, model: Option<&str>, plan: bool, task: &str) -> Result<(), String> {
    let cwd = std::fs::canonicalize(cwd).map_err(|e| format!("cwd {}: {e}", cwd.display()))?;
    let cwd = PathBuf::from(cwd.display().to_string().trim_start_matches(r"\\?\"));
    let cfg = app.engine.config();
    let target = parse_target(model, &cfg.aliases)?;
    let session = app
        .engine
        .create_session(CreateSessionArgs {
            title: Some(one_line(task, 50)),
            target: Some(target),
            cwd: Some(cwd.display().to_string()),
            ..Default::default()
        })
        .await
        .map_err(|e| e.to_string())?;
    let mut args = SendArgs::text(session.id.clone(), task.to_string());
    args.mode = Some(if plan { AgentMode::Plan } else { AgentMode::Act });
    let run_id = app.engine.send(args).await.map_err(|e| e.to_string())?;

    let mut out = std::io::stdout();
    let mut failure: Option<String> = None;
    let deadline = tokio::time::sleep(Duration::from_secs(900));
    tokio::pin!(deadline);
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        let ev = tokio::select! {
            _ = &mut deadline => { app.engine.cancel(&run_id); return Err("timed out after 15 minutes".into()); }
            _ = &mut interrupt => { app.engine.cancel(&run_id); return Err("interrupted".into()); }
            e = app.rx.recv() => match e { Some(e) => e, None => break },
        };
        match ev {
            AgentEvent::RunStarted { model, run_id: r, parent_run_id, .. } => {
                let tag = if parent_run_id.is_some() { "sub-run" } else { "run" };
                eprintln!("[{tag} {} model={}]", short_id(&r),model.map(|m| m.to_string()).unwrap_or_else(|| "auto".into()));
            }
            AgentEvent::TextDelta { text, .. } => {
                let _ = write!(out, "{text}");
                let _ = out.flush();
            }
            AgentEvent::ToolCallStarted { name, summary, input, .. } => {
                println!("\n> {name}: {}", one_line(&summary, 120));
                if summary == name {
                    println!("  input: {}", one_line(&input.to_string(), 160));
                }
            }
            AgentEvent::ToolCallFinished { output, is_error, .. } => {
                println!("  {} {}", if is_error { "ERR" } else { "ok " }, one_line(&output, 200));
            }
            AgentEvent::ModelFallback { from, to, reason, .. } => eprintln!("[fallback {from} -> {to}: {}]", one_line(&reason, 100)),
            AgentEvent::SubAgentSpawned { agent, task, .. } => eprintln!("[sub-agent {agent}: {}]", one_line(&task, 80)),
            AgentEvent::Notice { level, message } => eprintln!("[{level:?}] {message}"),
            AgentEvent::PermissionRequested { request } => eprintln!("[permission asked: {} {:?}]", request.tool, request.risk),
            AgentEvent::RunFinished { run_id: r, stop_reason, error, usage, .. } => {
                if r == run_id {
                    println!();
                    eprintln!("[finished: {stop_reason:?}{}]", usage.map(|u| format!(", tokens in {} out {}", u.input_tokens, u.output_tokens)).unwrap_or_default());
                    failure = error;
                    break;
                }
            }
            _ => {}
        }
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn read_secret(provider: &str) -> Result<String, String> {
    use std::io::{BufRead, IsTerminal};
    let raw = if std::io::stdin().is_terminal() {
        rpassword::prompt_password(format!("API key for {provider} (input hidden): ")).map_err(|e| format!("reading key: {e}"))?
    } else {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).map_err(|e| format!("reading key: {e}"))?;
        line
    };
    let key = raw.trim().to_string();
    if key.is_empty() {
        return Err("empty key, nothing stored".into());
    }
    Ok(key)
}

async fn cmd_providers(app: &App) -> Result<(), String> {
    let list = app.router.list_providers().await;
    println!("{:<18} {:<13} {:<8} {:<16} {}", "ID", "TIER", "ENABLED", "KEYS", "SIGNUP");
    for p in &list {
        let c = &p.config;
        let tier = format!("{:?}", c.tier).to_lowercase();
        let keys = match c.auth {
            AuthMethod::ApiKey => {
                if p.keys.is_empty() { "missing".to_string() } else { format!("{} stored", p.keys.len()) }
            }
            AuthMethod::None => {
                if p.keys.is_empty() { "none needed".to_string() } else { format!("{} (optional)", p.keys.len()) }
            }
            AuthMethod::CliLogin => "cli login".to_string(),
        };
        println!(
            "{:<18} {:<13} {:<8} {:<16} {}",
            c.id,
            tier,
            if p.enabled { "yes" } else { "no" },
            keys,
            c.signup_url.as_deref().unwrap_or("-")
        );
    }
    eprintln!("{} provider(s)", list.len());
    Ok(())
}

async fn ensure_provider(app: &App, provider: &str) -> Result<(), String> {
    let ids: Vec<String> = app.router.list_providers().await.into_iter().map(|p| p.config.id).collect();
    check_provider(provider, &ids)
}

fn check_provider(provider: &str, ids: &[String]) -> Result<(), String> {
    if ids.iter().any(|id| id == provider) {
        Ok(())
    } else {
        Err(format!("unknown provider '{provider}'. Known: {}", ids.join(", ")))
    }
}

async fn cmd_keys(app: &App, cmd: KeysCmd) -> Result<(), String> {
    match cmd {
        KeysCmd::Add { provider, label } => {
            // Check the provider before asking for the secret, so a typo does not waste a paste.
            ensure_provider(app, &provider).await?;
            let key = read_secret(&provider)?;
            let info = app.router.add_key(&provider, &label, &key).await.map_err(|e| e.to_string())?;
            println!("stored key '{}' for {provider}: {}", info.label, info.masked);
            Ok(())
        }
        KeysCmd::List { provider } => {
            if let Some(p) = provider.as_deref() {
                ensure_provider(app, p).await?;
            }
            let mut n = 0;
            for p in app.router.list_providers().await {
                if provider.as_deref().is_some_and(|w| w != p.config.id) {
                    continue;
                }
                for k in &p.keys {
                    n += 1;
                    println!(
                        "{}\t{}\t{}\t{}{}",
                        p.config.id,
                        k.label,
                        k.masked,
                        if k.enabled { "enabled" } else { "disabled" },
                        k.last_error.as_deref().map(|e| format!("\tlast error: {}", one_line(e, 80))).unwrap_or_default()
                    );
                }
            }
            eprintln!("{n} key(s)");
            Ok(())
        }
        KeysCmd::Rm { provider, label } => {
            // `keys add` stores the label trimmed; match that here.
            let label = label.trim().to_string();
            app.router.remove_key(&provider, &label).await.map_err(|e| e.to_string())?;
            println!("removed key '{label}' of {provider}");
            Ok(())
        }
    }
}

async fn real_main() -> Result<(), String> {
    let cli = Cli::parse();
    let mut app = build(cli.data_dir).await.map_err(|e| e.to_string())?;
    let aliases = app.engine.config().aliases;
    match cli.cmd {
        Cmd::Models { free, offline } => cmd_models(&app, free, offline).await,
        Cmd::Chat { model, prompt } => {
            let prompt = require_text(&prompt, "prompt")?;
            let target = parse_target(model.as_deref(), &aliases)?;
            stream_to_stdout(&app, &target, &prompt).await
        }
        Cmd::Ask { alias, prompt } => {
            let prompt = require_text(&prompt, "prompt")?;
            let h = alias.trim().trim_start_matches('@');
            if !aliases.iter().any(|a| a.handle.trim_start_matches('@').eq_ignore_ascii_case(h)) {
                let known: Vec<_> = aliases.iter().map(|a| a.handle.clone()).collect();
                return Err(format!("unknown alias '{alias}'. Known: {}", known.join(", ")));
            }
            let target = parse_target(Some(h), &aliases)?;
            stream_to_stdout(&app, &target, &prompt).await
        }
        Cmd::Providers => cmd_providers(&app).await,
        Cmd::Keys { cmd } => cmd_keys(&app, cmd).await,
        Cmd::Run { cwd, model, plan, task } => {
            let task = require_text(&task, "task")?;
            cmd_run(&mut app, &cwd, model.as_deref(), plan, &task).await
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match real_main().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &[&str]) -> Vec<String> {
        s.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn short_id_is_char_safe() {
        assert_eq!(short_id("abcdefghijkl"), "abcdefgh");
        assert_eq!(short_id("abc"), "abc");
        assert_eq!(short_id("ççççççççç"), "çççççççç");
        assert_eq!(short_id(""), "");
    }

    #[test]
    fn one_line_flattens_and_truncates_on_chars() {
        assert_eq!(one_line("a\n  b\tc", 10), "a b c");
        assert_eq!(one_line("ğğğğ", 2), "ğğ...");
        assert_eq!(one_line("abc", 3), "abc");
    }

    #[test]
    fn require_text_rejects_blank_prompts() {
        assert!(require_text(&[], "prompt").is_err());
        assert!(require_text(&words(&["  ", ""]), "prompt").is_err());
        assert_eq!(require_text(&words(&["hello", "world"]), "prompt").unwrap(), "hello world");
    }

    #[test]
    fn parse_target_handles_defaults_keywords_aliases_and_models() {
        let aliases = Router::default_aliases();
        assert!(matches!(parse_target(None, &aliases).unwrap(), RouteTarget::Auto { tags } if tags == vec!["free".to_string()]));
        assert!(matches!(parse_target(Some("AUTO"), &aliases).unwrap(), RouteTarget::Auto { tags } if tags.is_empty()));
        assert!(matches!(parse_target(Some(" free "), &aliases).unwrap(), RouteTarget::Auto { tags } if tags == vec!["free".to_string()]));
        if let Some(a) = aliases.first() {
            let h = format!("@{}", a.handle.trim_start_matches('@').to_uppercase());
            assert_eq!(format!("{:?}", parse_target(Some(&h), &aliases).unwrap()), format!("{:?}", a.target));
        }
        match parse_target(Some("openrouter/some-model"), &[]).unwrap() {
            RouteTarget::Model { model, fallbacks } => {
                assert_eq!(model.model, "some-model");
                assert!(fallbacks.is_empty());
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(parse_target(Some(""), &[]).is_err());
    }

    #[test]
    fn check_provider_lists_known_ids() {
        let ids = words(&["groq", "openai"]);
        assert!(check_provider("groq", &ids).is_ok());
        let e = check_provider("gorq", &ids).unwrap_err();
        assert!(e.contains("gorq") && e.contains("groq, openai"), "{e}");
    }

    #[test]
    fn folder_gate_refuses_external_and_dangerous() {
        for risk in [RiskLevel::ReadExternal, RiskLevel::WriteExternal, RiskLevel::Browser, RiskLevel::Dangerous] {
            assert!(!is_allowed(risk));
        }
        for risk in [RiskLevel::ReadOnly, RiskLevel::Write, RiskLevel::ExecuteSafe, RiskLevel::Execute] {
            assert!(is_allowed(risk));
        }
    }
}
