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
//! polymind doctor providers [--send] [--provider P]... [--free] [--delay-ms N] [--limit N]
//! ```

mod doctor;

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
    /// Health checks.
    Doctor {
        #[command(subcommand)]
        cmd: DoctorCmd,
    },
}

#[derive(Subcommand)]
enum DoctorCmd {
    /// Check which models of the enabled providers answer. Lists the checks only, unless --send is given: then one
    /// tiny prompt goes to each model, one at a time. Prints a redacted table (status, error kind, latency); keys are
    /// never printed.
    Providers {
        /// Really send one tiny prompt per model (uses the stored keys and counts against their limits).
        #[arg(long)]
        send: bool,
        /// Only this provider (repeatable).
        #[arg(long = "provider")]
        providers: Vec<String>,
        /// Only models labelled free.
        #[arg(long)]
        free: bool,
        /// Pause before each request, in milliseconds.
        #[arg(long, default_value_t = 3000)]
        delay_ms: u64,
        /// At most this many models.
        #[arg(long, default_value_t = 60)]
        limit: usize,
        /// Seconds to wait for one model's answer.
        #[arg(long, default_value_t = 60)]
        timeout_s: u64,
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

    let mut cfg = EngineConfig { aliases: Router::default_aliases(), ..Default::default() };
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

/// Error text for "the reader of stdout went away" (`polymind models | head`). `main` exits quietly on it.
const STDOUT_CLOSED: &str = "stdout closed";

/// Writes and flushes without panicking: `println!` panics on a broken pipe, this reports it as
/// `STDOUT_CLOSED` so the caller can stop (and cancel a running model) cleanly.
fn write_to(w: &mut impl Write, args: std::fmt::Arguments) -> Result<(), String> {
    w.write_fmt(args).and_then(|_| w.flush()).map_err(|e| {
        if e.kind() == std::io::ErrorKind::BrokenPipe {
            STDOUT_CLOSED.to_string()
        } else {
            format!("writing output: {e}")
        }
    })
}

fn out(args: std::fmt::Arguments) -> Result<(), String> {
    write_to(&mut std::io::stdout().lock(), args)
}

macro_rules! outln {
    () => { out(format_args!("\n")) };
    ($($t:tt)*) => { out(format_args!("{}\n", format_args!($($t)*))) };
}

/// Router / engine side notes worth showing on stderr in every mode (key failover, model fallback).
fn side_note(ev: &AgentEvent) -> Option<String> {
    match ev {
        AgentEvent::ModelFallback { from, to, reason, .. } => Some(format!("[fallback {from} -> {to}: {}]", one_line(reason, 100))),
        AgentEvent::Notice { level, message } => Some(format!("[{level:?}] {message}")),
        _ => None,
    }
}

/// Maps the end of a run to the command result: an error message wins; a cancelled or failed run
/// without one is still a failure (exit code 1), not a silent success.
fn run_outcome(stop: StopReason, error: Option<String>) -> Result<(), String> {
    match (error, stop) {
        (Some(e), _) if !e.trim().is_empty() => Err(e),
        (_, StopReason::Cancelled) => Err("run was cancelled".into()),
        (_, StopReason::Error) => Err("run failed (no error message)".into()),
        _ => Ok(()),
    }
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
        outln!(
            "{}/{}\t{}{}{}",
            m.provider,
            m.id,
            if m.capabilities.tools { "tools " } else { "" },
            if m.capabilities.vision { "vision " } else { "" },
            if m.free { "free" } else { "" }
        )?;
    }
    eprintln!("{} model(s)", models.len());
    Ok(())
}

/// Stream one request through the router and print text deltas. Returns (model, text).
async fn stream_to_stdout(app: &mut App, target: &RouteTarget, prompt: &str) -> Result<(), String> {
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
    let mut result: Result<(), String> = Ok(());
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        let item = tokio::select! {
            _ = &mut interrupt => {
                cancel.cancel();
                result = Err("interrupted".into());
                break;
            }
            // Key failover / fallback notices from the router (the branch switches off if the channel closes).
            Some(ev) = app.rx.recv() => {
                if let Some(note) = side_note(&ev) {
                    eprintln!("{note}");
                }
                continue;
            }
            item = stream.next() => match item { Some(i) => i, None => break },
        };
        match item {
            Ok(StreamEvent::TextDelta { text }) => {
                if let Err(e) = out(format_args!("{text}")) {
                    cancel.cancel();
                    return Err(e);
                }
            }
            Ok(StreamEvent::Usage { usage }) => eprintln!("\n[usage: in {} out {}]", usage.input_tokens, usage.output_tokens),
            Ok(StreamEvent::Done { stop_reason: StopReason::MaxTokens }) => eprintln!("\n[stopped: output length limit reached]"),
            Ok(_) => {}
            Err(e) => {
                result = Err(format!("stream error: {e}"));
                break;
            }
        }
    }
    let newline = outln!();
    result.and(newline)
}

/// How long `run` waits, after cancelling, for the engine to stop and save the session.
const CANCEL_GRACE: Duration = Duration::from_secs(10);

/// Cancels `run_id` and waits (bounded) for its `RunFinished`, so the engine can finish writing the
/// partial turn to the store instead of being killed mid-save. A second Ctrl-C exits at once.
async fn cancel_and_wait(app: &mut App, run_id: &str) {
    app.engine.cancel(run_id);
    let grace = tokio::time::sleep(CANCEL_GRACE);
    tokio::pin!(grace);
    let again = tokio::signal::ctrl_c();
    tokio::pin!(again);
    loop {
        tokio::select! {
            _ = &mut grace => {
                eprintln!("[run did not stop within {}s, exiting anyway]", CANCEL_GRACE.as_secs());
                return;
            }
            _ = &mut again => return,
            ev = app.rx.recv() => match ev {
                Some(AgentEvent::RunFinished { run_id: r, .. }) if r == run_id => return,
                Some(_) => {}
                None => return,
            },
        }
    }
}

/// Prints one engine event of `run_id`. `Ok(Some(outcome))` when the run has finished; `Err` when
/// stdout can no longer be written.
fn show_event(ev: AgentEvent, run_id: &str) -> Result<Option<Result<(), String>>, String> {
    if let Some(note) = side_note(&ev) {
        eprintln!("{note}");
        return Ok(None);
    }
    match ev {
        AgentEvent::RunStarted { model, run_id: r, parent_run_id, .. } => {
            let tag = if parent_run_id.is_some() { "sub-run" } else { "run" };
            eprintln!("[{tag} {} model={}]", short_id(&r), model.map(|m| m.to_string()).unwrap_or_else(|| "auto".into()));
        }
        AgentEvent::TextDelta { text, .. } => out(format_args!("{text}"))?,
        AgentEvent::ToolCallStarted { name, summary, input, .. } => {
            outln!("\n> {name}: {}", one_line(&summary, 120))?;
            if summary == name {
                outln!("  input: {}", one_line(&input.to_string(), 160))?;
            }
        }
        AgentEvent::ToolCallFinished { output, is_error, .. } => {
            outln!("  {} {}", if is_error { "ERR" } else { "ok " }, one_line(&output, 200))?;
        }
        AgentEvent::SubAgentSpawned { agent, task, .. } => eprintln!("[sub-agent {agent}: {}]", one_line(&task, 80)),
        AgentEvent::PermissionRequested { request } => eprintln!("[permission asked: {} {:?}]", request.tool, request.risk),
        AgentEvent::RunFinished { run_id: r, stop_reason, error, usage, .. } if r == run_id => {
            let newline = outln!();
            eprintln!("[finished: {stop_reason:?}{}]", usage.map(|u| format!(", tokens in {} out {}", u.input_tokens, u.output_tokens)).unwrap_or_default());
            return Ok(Some(run_outcome(stop_reason, error).and(newline)));
        }
        _ => {}
    }
    Ok(None)
}

async fn cmd_run(app: &mut App, cwd: &Path, model: Option<&str>, plan: bool, task: &str) -> Result<(), String> {
    let cwd = std::fs::canonicalize(cwd).map_err(|e| format!("cwd {}: {e}", cwd.display()))?;
    let cwd = PathBuf::from(cwd.display().to_string().trim_start_matches(r"\\?\"));
    if !cwd.is_dir() {
        return Err(format!("cwd {} is not a folder", cwd.display()));
    }
    let cfg = app.engine.config();
    let target = parse_target(model, &cfg.aliases)?;
    let session = app
        .engine
        .create_session(CreateSessionArgs {
            title: pm_engine::safe_title(task),
            target: Some(target),
            cwd: Some(cwd.display().to_string()),
            ..Default::default()
        })
        .await
        .map_err(|e| e.to_string())?;
    let mut args = SendArgs::text(session.id.clone(), task.to_string());
    args.mode = Some(if plan { AgentMode::Plan } else { AgentMode::Act });
    let run_id = app.engine.send(args).await.map_err(|e| e.to_string())?;

    #[allow(clippy::large_enum_variant)] // one short-lived value per loop turn; boxing the event buys nothing
    enum Step {
        Event(AgentEvent),
        Closed,
        Stop(&'static str),
    }
    let deadline = tokio::time::sleep(Duration::from_secs(900));
    tokio::pin!(deadline);
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        let step = tokio::select! {
            _ = &mut deadline => Step::Stop("timed out after 15 minutes"),
            _ = &mut interrupt => Step::Stop("interrupted"),
            e = app.rx.recv() => match e { Some(e) => Step::Event(e), None => Step::Closed },
        };
        let ev = match step {
            Step::Event(ev) => ev,
            Step::Closed => return Err("engine event stream closed before the run finished".into()),
            Step::Stop(why) => {
                cancel_and_wait(app, &run_id).await;
                return Err(why.into());
            }
        };
        match show_event(ev, &run_id) {
            Ok(None) => {}
            Ok(Some(outcome)) => return outcome,
            Err(e) => {
                // Nobody reads the output any more: stop the agent instead of letting it keep working.
                cancel_and_wait(app, &run_id).await;
                return Err(e);
            }
        }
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
    outln!("{:<18} {:<13} {:<8} {:<16} {}", "ID", "TIER", "ENABLED", "KEYS", "SIGNUP")?;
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
        outln!(
            "{:<18} {:<13} {:<8} {:<16} {}",
            c.id,
            tier,
            if p.enabled { "yes" } else { "no" },
            keys,
            c.signup_url.as_deref().unwrap_or("-")
        )?;
    }
    eprintln!("{} provider(s)", list.len());
    Ok(())
}

/// Resolves a provider id typed by the user to the configured id (see `check_provider`).
async fn ensure_provider(app: &App, provider: &str) -> Result<String, String> {
    let ids: Vec<String> = app.router.list_providers().await.into_iter().map(|p| p.config.id).collect();
    check_provider(provider, &ids)
}

/// Returns the configured id matching `provider`: exact first, then ignoring case and surrounding
/// spaces (`Groq` -> `groq`), so keys are never stored under a provider id the router does not know.
fn check_provider(provider: &str, ids: &[String]) -> Result<String, String> {
    let want = provider.trim();
    if let Some(id) = ids.iter().find(|id| id.as_str() == want).or_else(|| ids.iter().find(|id| id.eq_ignore_ascii_case(want))) {
        Ok(id.clone())
    } else {
        Err(format!("unknown provider '{provider}'. Known: {}", ids.join(", ")))
    }
}

/// Most characters in a key label, as in the app (pm-ui-server auth.rs, `KEY_LABEL_MAX`).
const KEY_LABEL_MAX: usize = 40;

/// The label of a key to store, by the shared name rule the app uses too; checked before asking for the key. "env" is
/// the name of the key read from the environment.
fn check_label(label: &str) -> Result<String, String> {
    pm_remote_proto::names::valid_name(label, KEY_LABEL_MAX)
        .filter(|l| !l.eq_ignore_ascii_case("env"))
        .ok_or_else(|| format!("a key label needs 1 to {KEY_LABEL_MAX} characters, no invisible characters, and cannot be \"env\""))
}

/// `keys add`: a label that looks like a saved one replaces that key (the router compares them). Returns what to print.
async fn store_key(router: &Router, provider: &str, label: &str, key: &str) -> Result<String, String> {
    let info = router.add_key(provider, label, key).await.map_err(|e| e.to_string())?;
    Ok(format!("stored key '{}' for {provider}: {}", info.label, info.masked))
}

/// `keys rm`: the label may be written another way than the saved one. Returns what to print.
async fn delete_key(router: &Router, provider: &str, label: &str) -> Result<String, String> {
    let keys = router.list_providers().await.into_iter().find(|p| p.config.id == provider).map(|p| p.keys).unwrap_or_default();
    let label = pm_router::saved_label(&keys, label).unwrap_or(label);
    router.remove_key(provider, label).await.map_err(|e| e.to_string())?;
    Ok(format!("removed key '{label}' of {provider}"))
}

async fn cmd_keys(app: &App, cmd: KeysCmd) -> Result<(), String> {
    match cmd {
        KeysCmd::Add { provider, label } => {
            // Check provider and label before asking for the secret, so a typo does not waste a paste.
            let provider = ensure_provider(app, &provider).await?;
            let label = check_label(&label)?;
            let key = read_secret(&provider)?;
            outln!("{}", store_key(&app.router, &provider, &label, &key).await?)
        }
        KeysCmd::List { provider } => {
            let provider = match provider.as_deref() {
                Some(p) => Some(ensure_provider(app, p).await?),
                None => None,
            };
            let mut n = 0;
            for p in app.router.list_providers().await {
                if provider.as_deref().is_some_and(|w| w != p.config.id) {
                    continue;
                }
                for k in &p.keys {
                    n += 1;
                    outln!(
                        "{}\t{}\t{}\t{}{}",
                        p.config.id,
                        k.label,
                        k.masked,
                        if k.enabled { "enabled" } else { "disabled" },
                        k.last_error.as_deref().map(|e| format!("\tlast error: {}", one_line(e, 80))).unwrap_or_default()
                    )?;
                }
            }
            eprintln!("{n} key(s)");
            Ok(())
        }
        KeysCmd::Rm { provider, label } => {
            // `keys add` stores provider and label normalised; match that here.
            let provider = ensure_provider(app, &provider).await?;
            // Not `check_label`: a label an older version stored must stay removable.
            outln!("{}", delete_key(&app.router, &provider, label.trim()).await?)
        }
    }
}

async fn cmd_doctor(app: &App, cmd: DoctorCmd) -> Result<(), String> {
    let DoctorCmd::Providers { send, providers, free, delay_ms, limit, timeout_s } = cmd;
    let opts = doctor::DoctorOpts {
        send,
        providers,
        free_only: free,
        delay: Duration::from_millis(delay_ms),
        limit: limit.max(1),
        timeout: Duration::from_secs(timeout_s.clamp(5, 600)),
    };
    let models = doctor::pick_models(app.router.list_models().await, &opts);
    if models.is_empty() {
        return Err("no enabled model matches (add a key or enable a provider first)".into());
    }
    let cancel = CancellationToken::new();
    let c = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            c.cancel();
        }
    });
    outln!("{}", doctor::header())?;
    let mut write_err: Option<String> = None;
    let rows = doctor::check(&*app.router, &models, &opts, &cancel, |r| {
        if write_err.is_none() {
            if let Err(e) = outln!("{}", doctor::render_row(r)) {
                write_err = Some(e);
                cancel.cancel();
            }
        }
    })
    .await;
    if let Some(e) = write_err {
        return Err(e);
    }
    if !send {
        eprintln!("{} model(s) would be checked. Nothing was sent: add --send to send one tiny prompt to each.", rows.len());
        return Ok(());
    }
    let ok = rows.iter().filter(|r| r.status == doctor::Status::Ok).count();
    eprintln!("{ok} of {} model(s) answered.", rows.len());
    let refused = doctor::free_but_refused(&rows);
    if !refused.is_empty() {
        let list: Vec<String> = refused.iter().map(|r| r.model.to_string()).collect();
        return Err(format!("{} model(s) labelled free were refused (401/402): {}", refused.len(), list.join(", ")));
    }
    Ok(())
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
            stream_to_stdout(&mut app, &target, &prompt).await
        }
        Cmd::Ask { alias, prompt } => {
            let prompt = require_text(&prompt, "prompt")?;
            let h = alias.trim().trim_start_matches('@');
            if !aliases.iter().any(|a| a.handle.trim_start_matches('@').eq_ignore_ascii_case(h)) {
                let known: Vec<_> = aliases.iter().map(|a| a.handle.clone()).collect();
                return Err(format!("unknown alias '{alias}'. Known: {}", known.join(", ")));
            }
            let target = parse_target(Some(h), &aliases)?;
            stream_to_stdout(&mut app, &target, &prompt).await
        }
        Cmd::Providers => cmd_providers(&app).await,
        Cmd::Keys { cmd } => cmd_keys(&app, cmd).await,
        Cmd::Doctor { cmd } => cmd_doctor(&app, cmd).await,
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
        // The reader closed the pipe (`polymind models | head`): stop quietly like other CLI tools.
        Err(e) if e == STDOUT_CLOSED => ExitCode::SUCCESS,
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
        assert_eq!(check_provider("groq", &ids).unwrap(), "groq");
        let e = check_provider("gorq", &ids).unwrap_err();
        assert!(e.contains("gorq") && e.contains("groq, openai"), "{e}");
    }

    #[test]
    fn check_provider_resolves_case_and_spaces_to_the_configured_id() {
        let ids = words(&["groq", "openai"]);
        assert_eq!(check_provider(" Groq ", &ids).unwrap(), "groq");
        assert_eq!(check_provider("OPENAI", &ids).unwrap(), "openai");
        assert!(check_provider("", &ids).is_err());
        assert!(check_provider("groq", &[]).is_err());
    }

    #[test]
    fn check_label_trims_and_refuses_blank() {
        assert_eq!(check_label("  work ").unwrap(), "work");
        assert_eq!(check_label("iş anahtarı").unwrap(), "iş anahtarı");
        assert!(check_label("   ").is_err());
        assert!(check_label("").is_err());
    }

    #[test]
    fn check_label_follows_the_shared_name_rule() {
        for bad in ["wo\u{200B}rk", "\u{202E}krow", "\u{3164}", "\u{301}", "a\nb", "env", "ENV"] {
            assert!(check_label(bad).is_err(), "{bad:?}");
        }
        assert!(check_label(&"ş".repeat(40)).is_ok(), "40 letters, not 40 bytes");
        assert!(check_label(&"ş".repeat(41)).is_err());
    }

    /// Every provider it builds has no models and answers nothing, so no test reaches the network.
    struct NoProviders;
    struct NoProvider(ProviderConfig);

    #[async_trait::async_trait]
    impl Provider for NoProvider {
        fn config(&self) -> &ProviderConfig {
            &self.0
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(vec![])
        }
        async fn chat_stream(&self, _: ChatRequest, _: CancellationToken) -> Result<ChatStream, ProviderError> {
            Err(ProviderError::network("no network in tests"))
        }
    }

    impl ProviderFactory for NoProviders {
        fn build(&self, cfg: &ProviderConfig, _: Option<String>) -> Arc<dyn Provider> {
            Arc::new(NoProvider(cfg.clone()))
        }
    }

    /// S2-229: another spelling of a saved label is that key, in the command line tool too.
    #[tokio::test]
    async fn keys_add_and_rm_find_a_label_in_another_spelling() {
        // one hosted provider: nothing on this machine is looked for
        let catalog = r#"[{ "id": "lab", "displayName": "Lab", "kind": "openai_compatible", "tier": "free", "auth": "api_key" }]"#;
        let router = Router::new(SqliteStore::open_in_memory().unwrap(), Arc::new(pm_router::MemorySecrets::new()), Arc::new(NoProviders), catalog).await.unwrap();
        let labels = || async { router.list_providers().await.into_iter().flat_map(|p| p.keys).map(|k| k.label).collect::<Vec<_>>() };
        store_key(&router, "lab", "iş ğ", "fake-one").await.unwrap();
        let said = store_key(&router, "lab", "is\u{327}\u{A0}g\u{306}", "fake-two").await.unwrap();
        assert!(said.starts_with("stored key 'iş ğ' for lab") && !said.contains("fake-two"), "{said}");
        assert_eq!(labels().await, ["iş ğ"], "replaced, not added");
        store_key(&router, "lab", "is g", "fake-three").await.unwrap();
        assert_eq!(delete_key(&router, "lab", "is\u{327} g\u{306}").await.unwrap(), "removed key 'iş ğ' of lab");
        assert_eq!(labels().await, ["is g"]);
        assert!(delete_key(&router, "lab", "iş ğ").await.is_err());
    }

    /// Answers every request with a word.
    struct OneWord(ProviderConfig);

    #[async_trait::async_trait]
    impl Provider for OneWord {
        fn config(&self) -> &ProviderConfig {
            &self.0
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(vec![])
        }
        async fn chat_stream(&self, _: ChatRequest, _: CancellationToken) -> Result<ChatStream, ProviderError> {
            Ok(Box::pin(futures::stream::iter(vec![Ok(StreamEvent::TextDelta { text: "Done".into() }), Ok(StreamEvent::Done { stop_reason: StopReason::EndTurn })])))
        }
    }

    struct OneWordFactory;
    impl ProviderFactory for OneWordFactory {
        fn build(&self, cfg: &ProviderConfig, _: Option<String>) -> Arc<dyn Provider> {
            Arc::new(OneWord(cfg.clone()))
        }
    }

    /// S2-255: `polymind run` with a secret in its task. The chat the app shows later has no part of it in its name, also
    /// after the run; the task itself is sent as it was typed.
    #[tokio::test]
    async fn a_run_with_a_secret_in_its_task_gives_the_chat_no_name_with_it() {
        let catalog = r#"[{ "id": "lab", "displayName": "Lab", "kind": "openai_compatible", "tier": "free", "auth": "none", "baseUrl": "http://127.0.0.1:9/v1",
            "defaultModels": [{ "id": "m", "provider": "lab", "displayName": "M" }] }]"#;
        let store = SqliteStore::open_in_memory().unwrap();
        let router = Router::new(store.clone(), Arc::new(pm_router::MemorySecrets::new()), Arc::new(OneWordFactory), catalog).await.unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let events = EventSink::new(move |e| {
            let _ = tx.send(e);
        });
        let deps = EngineDeps { router: router.clone(), tools: Arc::new(StaticTools(vec![])), store: store.clone(), checkpointer: None, permission: Arc::new(FolderGate), events };
        let engine = Engine::new(deps, EngineConfig { checkpoints_enabled: false, ..Default::default() });
        let mut app = App { router, engine, rx };
        let dir = std::env::temp_dir();
        for (task, title) in [
            ("connect with the password fake-one and list the tables", "New chat"),
            ("list the tables, my API key is fake-one", "New chat"),
            ("tabloları listele, şifre: fake-one", "New chat"),
            ("list the tables of the project", "list the tables of the project"),
        ] {
            cmd_run(&mut app, &dir, Some("lab/m"), false, task).await.unwrap();
            let chat = store.list_sessions(None, true).await.unwrap().remove(0);
            assert_eq!(chat.title, title, "{task}");
            assert_eq!(store.list_messages(&chat.id).await.unwrap()[0].text(), task);
            store.delete_session(&chat.id).await.unwrap();
        }
    }

    struct ClosedPipe;
    impl Write for ClosedPipe {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn write_to_reports_a_closed_pipe_instead_of_panicking() {
        assert_eq!(write_to(&mut ClosedPipe, format_args!("x\n")).unwrap_err(), STDOUT_CLOSED);
        let mut buf = Vec::new();
        write_to(&mut buf, format_args!("ğ {}\n", 1)).unwrap();
        assert_eq!(buf, "ğ 1\n".as_bytes());
    }

    #[test]
    fn run_outcome_never_reports_a_failed_run_as_success() {
        assert!(run_outcome(StopReason::EndTurn, None).is_ok());
        assert!(run_outcome(StopReason::MaxTokens, None).is_ok());
        assert_eq!(run_outcome(StopReason::EndTurn, Some("boom".into())).unwrap_err(), "boom");
        assert_eq!(run_outcome(StopReason::Error, Some("rate limited".into())).unwrap_err(), "rate limited");
        assert!(run_outcome(StopReason::Error, None).is_err());
        assert!(run_outcome(StopReason::Error, Some("  ".into())).is_err());
        assert!(run_outcome(StopReason::Cancelled, None).is_err());
    }

    fn finished(run_id: &str, stop_reason: StopReason, error: Option<&str>) -> AgentEvent {
        AgentEvent::RunFinished {
            run_id: run_id.into(),
            session_id: "s".into(),
            stop_reason,
            error: error.map(Into::into),
            usage: None,
        }
    }

    #[test]
    fn show_event_ends_only_on_its_own_run() {
        // A sub-run finishing must not end the parent's command.
        assert!(matches!(show_event(finished("sub", StopReason::EndTurn, None), "main"), Ok(None)));
        assert!(matches!(show_event(finished("main", StopReason::EndTurn, None), "main"), Ok(Some(Ok(())))));
        match show_event(finished("main", StopReason::Error, Some("quota")), "main") {
            Ok(Some(Err(e))) => assert_eq!(e, "quota"),
            _ => panic!("expected a failed outcome"),
        }
        let note = AgentEvent::Notice { level: NoticeLevel::Warn, message: "key cooling down".into() };
        assert!(side_note(&note).is_some_and(|n| n.contains("key cooling down")));
        assert!(matches!(show_event(note, "main"), Ok(None)));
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
