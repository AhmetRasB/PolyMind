//! `relay` binary: `serve` (default), `healthcheck`, `send-test-mail <address>`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use pm_relay::config::Config;
use pm_relay::db::Db;
use pm_relay::github::HttpGithub;
use pm_relay::mailer::{MailTemplate, Mailer, SmtpMailer};
use pm_relay::{app, janitor, obs, ws, AppState};

fn usage() -> ExitCode {
    eprintln!("usage: relay [serve | healthcheck | send-test-mail <address>]");
    ExitCode::from(2)
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("serve") => serve().await,
        Some("healthcheck") => healthcheck(),
        Some("send-test-mail") => match args.get(1) {
            Some(addr) if args.len() == 2 => send_test_mail(addr).await,
            _ => usage(),
        },
        _ => usage(),
    }
}

async fn serve() -> ExitCode {
    obs::init_logging();
    match run_server().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "relay stopped");
            ExitCode::FAILURE
        }
    }
}

async fn run_server() -> anyhow::Result<()> {
    let cfg = Config::from_env()?;
    let db = Db::open(&cfg.db_path)?;
    let mailer: Option<Arc<dyn Mailer>> = match &cfg.smtp {
        Some(smtp) => {
            let m = SmtpMailer::from_config(smtp)?;
            // Startup self-check: connect and authenticate, send nothing, report the class only.
            match m.self_check().await {
                Ok(()) => tracing::info!(result = "ok", "smtp self-check"),
                Err(class) => tracing::warn!(result = class, "smtp self-check failed; email sign-in may be unavailable"),
            }
            Some(Arc::new(m))
        }
        None => {
            tracing::warn!("SMTP is not configured: email sign-in is off");
            None
        }
    };
    if cfg.github_client_id.is_none() {
        tracing::warn!("PM_RELAY_GITHUB_CLIENT_ID is not set: GitHub sign-in is off");
    }
    let github = Arc::new(HttpGithub::new(&cfg.github_web_url, &cfg.github_api_url));
    let listener = tokio::net::TcpListener::bind(cfg.listen).await?;
    let state = AppState::new(cfg, db, mailer, github);
    tracing::info!("relay listening");
    janitor::spawn(state.clone());
    ws::spawn_sweeper(state.clone());
    let shutdown = state.shutdown.clone();
    tokio::spawn(async move {
        wait_for_signal().await;
        tracing::info!("shutdown requested");
        shutdown.cancel();
    });
    app::serve(state, listener).await
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// The image has no curl: a plain TCP request to `/healthz` on the local listener.
fn healthcheck() -> ExitCode {
    let listen: SocketAddr = std::env::var("PM_RELAY_LISTEN").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| ([0, 0, 0, 0], 8080).into());
    let target = SocketAddr::from(([127, 0, 0, 1], listen.port()));
    let ok = (|| -> std::io::Result<bool> {
        let mut s = TcpStream::connect_timeout(&target, Duration::from_secs(3))?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.set_write_timeout(Some(Duration::from_secs(3)))?;
        s.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut buf = String::new();
        let mut chunk = [0u8; 512];
        while let Ok(n) = s.read(&mut chunk) {
            if n == 0 {
                break;
            }
            buf.push_str(&String::from_utf8_lossy(&chunk[..n]));
            if buf.len() > 4096 {
                break;
            }
        }
        Ok(buf.starts_with("HTTP/1.1 200"))
    })()
    .unwrap_or(false);
    if ok {
        ExitCode::SUCCESS
    } else {
        eprintln!("unhealthy");
        ExitCode::FAILURE
    }
}

/// Sends one message and prints only success or the failure class (no address, no server text).
async fn send_test_mail(address: &str) -> ExitCode {
    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let Some(smtp) = cfg.smtp else {
        eprintln!("SMTP is not configured (PM_RELAY_SMTP_HOST, PM_RELAY_SMTP_USER, PM_RELAY_SMTP_PASSWORD_FILE)");
        return ExitCode::FAILURE;
    };
    let mailer = match SmtpMailer::from_config(&smtp) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("mailer error: {e}");
            return ExitCode::FAILURE;
        }
    };
    match mailer.send(address, &MailTemplate::Test).await {
        Ok(()) => {
            println!("test mail sent");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("test mail failed: {}", e.class());
            ExitCode::FAILURE
        }
    }
}
