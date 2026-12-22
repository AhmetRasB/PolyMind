//! Configuration from environment variables (`PM_RELAY_*`).
//!
//! Secrets are never read from the environment: the SMTP password comes from the file named by
//! `PM_RELAY_SMTP_PASSWORD_FILE` (or the shorter `SMTP_PASSWORD_FILE`).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpTls {
    /// Implicit TLS (port 465).
    Implicit,
    /// STARTTLS required (port 587). No plain-text fallback.
    StartTls,
}

#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub tls: SmtpTls,
    pub user: String,
    pub password_file: PathBuf,
    pub from_address: String,
    pub from_name: String,
}

/// WebSocket router limits (doc sections 4, 5 and 8). All overridable in tests.
#[derive(Debug, Clone)]
pub struct WsLimits {
    pub ping_interval: Duration,
    pub pong_deadline: Duration,
    pub idle_timeout: Duration,
    /// Unauthenticated sockets, and phone sockets without a session, are closed after this.
    pub unpaired_timeout: Duration,
    pub sweep_interval: Duration,
    /// Per-session, per-direction queue cap in bytes.
    pub session_queue_bytes: usize,
    pub session_rate_per_sec: f64,
    pub session_burst: f64,
    /// Whole-socket flood guard (all sessions together).
    pub conn_rate_per_sec: f64,
    pub conn_burst: f64,
    pub max_phone_sessions_per_desktop: usize,
    pub max_sessions_per_phone_conn: usize,
    pub max_ws_per_account: usize,
    pub max_unauth_ws_per_ip: usize,
    pub out_channel_capacity: usize,
}

impl Default for WsLimits {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_secs(30),
            pong_deadline: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(90),
            unpaired_timeout: Duration::from_secs(30),
            sweep_interval: Duration::from_secs(5),
            session_queue_bytes: 1024 * 1024,
            session_rate_per_sec: 20.0,
            session_burst: 100.0,
            conn_rate_per_sec: 400.0,
            conn_burst: 800.0,
            max_phone_sessions_per_desktop: 8,
            max_sessions_per_phone_conn: 4,
            max_ws_per_account: 20,
            max_unauth_ws_per_ip: 5,
            out_channel_capacity: 512,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub db_path: PathBuf,
    /// Public base URL, used in the sign-in mail link.
    pub public_url: String,
    /// Browser origins allowed for CORS and WebSocket upgrades. Native clients send no Origin.
    pub allowed_origins: Vec<String>,
    pub terms_version: String,
    pub github_client_id: Option<String>,
    pub github_web_url: String,
    pub github_api_url: String,
    pub smtp: Option<SmtpConfig>,
    pub mail_budget_per_hour: usize,
    pub mail_per_address_hour: usize,
    pub mail_per_address_day: usize,
    pub mail_per_ip_hour: usize,
    /// Lower bound for the poll interval handed to clients.
    pub poll_min_interval_secs: u64,
    pub max_desktops_per_account: usize,
    pub max_phones_per_account: usize,
    /// A phone that enrolled but was never approved by a desktop is removed after this long (seconds).
    pub unpaired_phone_ttl_secs: usize,
    pub offers_per_account_hour: usize,
    pub janitor_interval: Duration,
    pub ws: WsLimits,
    /// Peers besides loopback whose `CF-Connecting-IP` header is believed (`PM_RELAY_TRUSTED_PROXIES`, comma separated
    /// networks): the Docker bridge gateway when the tunnel reaches the container through a published port.
    pub trusted_proxies: Vec<crate::util::IpNet>,
}

impl Config {
    pub fn defaults() -> Config {
        Config {
            listen: "0.0.0.0:8080".parse().expect("static address"),
            db_path: PathBuf::from("/data/relay.db"),
            public_url: "https://polymind-relay.agotasoft.com".to_string(),
            allowed_origins: vec!["https://polymind-app.agotasoft.com".to_string()],
            terms_version: "2026-12-1-taslak".to_string(),
            github_client_id: None,
            github_web_url: "https://github.com".to_string(),
            github_api_url: "https://api.github.com".to_string(),
            smtp: None,
            mail_budget_per_hour: 60,
            mail_per_address_hour: 5,
            mail_per_address_day: 10,
            mail_per_ip_hour: 20,
            poll_min_interval_secs: 5,
            max_desktops_per_account: 1,
            max_phones_per_account: 3,
            unpaired_phone_ttl_secs: 15 * 60,
            offers_per_account_hour: 10,
            janitor_interval: Duration::from_secs(3600),
            ws: WsLimits::default(),
            trusted_proxies: Vec::new(),
        }
    }

    pub fn from_env() -> anyhow::Result<Config> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Config> {
        let mut c = Config::defaults();
        let var = |name: &str| get(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        if let Some(v) = var("PM_RELAY_LISTEN") {
            c.listen = v.parse().map_err(|_| anyhow::anyhow!("PM_RELAY_LISTEN is not a socket address"))?;
        }
        if let Some(v) = var("PM_RELAY_DB_PATH") {
            c.db_path = PathBuf::from(v);
        }
        if let Some(v) = var("PM_RELAY_PUBLIC_URL") {
            c.public_url = v.trim_end_matches('/').to_string();
        }
        if let Some(v) = var("PM_RELAY_ALLOWED_ORIGINS") {
            c.allowed_origins = v.split(',').map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty()).collect();
        }
        if let Some(v) = var("PM_RELAY_TERMS_VERSION") {
            c.terms_version = v;
        }
        c.github_client_id = var("PM_RELAY_GITHUB_CLIENT_ID");
        if let Some(v) = var("PM_RELAY_GITHUB_WEB_URL") {
            c.github_web_url = v.trim_end_matches('/').to_string();
        }
        if let Some(v) = var("PM_RELAY_GITHUB_API_URL") {
            c.github_api_url = v.trim_end_matches('/').to_string();
        }
        let num = |name: &str, dst: &mut usize| -> anyhow::Result<()> {
            if let Some(v) = var(name) {
                *dst = v.parse().map_err(|_| anyhow::anyhow!("{name} must be a number"))?;
            }
            Ok(())
        };
        num("PM_RELAY_MAIL_BUDGET_PER_HOUR", &mut c.mail_budget_per_hour)?;
        num("PM_RELAY_MAIL_PER_ADDRESS_HOUR", &mut c.mail_per_address_hour)?;
        num("PM_RELAY_MAIL_PER_IP_HOUR", &mut c.mail_per_ip_hour)?;
        num("PM_RELAY_MAX_PHONES", &mut c.max_phones_per_account)?;
        num("PM_RELAY_UNPAIRED_PHONE_TTL_SECS", &mut c.unpaired_phone_ttl_secs)?;
        if let Some(v) = var("PM_RELAY_TRUSTED_PROXIES") {
            c.trusted_proxies = v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| crate::util::IpNet::parse(s).ok_or_else(|| anyhow::anyhow!("PM_RELAY_TRUSTED_PROXIES: {s} is not an address or network")))
                .collect::<anyhow::Result<Vec<_>>>()?;
        }

        if let Some(host) = var("PM_RELAY_SMTP_HOST") {
            let port: u16 = match var("PM_RELAY_SMTP_PORT") {
                Some(p) => p.parse().map_err(|_| anyhow::anyhow!("PM_RELAY_SMTP_PORT must be a port number"))?,
                None => 465,
            };
            let tls = match var("PM_RELAY_SMTP_TLS").as_deref() {
                Some("implicit") => SmtpTls::Implicit,
                Some("starttls") => SmtpTls::StartTls,
                Some(_) => anyhow::bail!("PM_RELAY_SMTP_TLS must be implicit or starttls"),
                None => {
                    if port == 465 {
                        SmtpTls::Implicit
                    } else {
                        SmtpTls::StartTls
                    }
                }
            };
            let user = var("PM_RELAY_SMTP_USER").ok_or_else(|| anyhow::anyhow!("PM_RELAY_SMTP_USER is required with PM_RELAY_SMTP_HOST"))?;
            let password_file = var("PM_RELAY_SMTP_PASSWORD_FILE")
                .or_else(|| var("SMTP_PASSWORD_FILE"))
                .map(PathBuf::from)
                .ok_or_else(|| anyhow::anyhow!("PM_RELAY_SMTP_PASSWORD_FILE (or SMTP_PASSWORD_FILE) is required with PM_RELAY_SMTP_HOST"))?;
            let from_address = var("PM_RELAY_SMTP_FROM").unwrap_or_else(|| user.clone());
            let from_name = var("PM_RELAY_SMTP_FROM_NAME").unwrap_or_else(|| "Polymind".to_string());
            c.smtp = Some(SmtpConfig { host, port, tls, user, password_file, from_address, from_name });
        }
        Ok(c)
    }

    /// Test defaults: instant polling, generous limits where a test is not about that limit.
    pub fn for_tests() -> Config {
        let mut c = Config::defaults();
        c.listen = "127.0.0.1:0".parse().expect("static address");
        c.public_url = "http://127.0.0.1:0".to_string();
        c.allowed_origins = vec!["https://polymind-app.agotasoft.com".to_string()];
        c.github_client_id = Some("test-client-id".to_string());
        c.poll_min_interval_secs = 0;
        c.terms_version = "test-1".to_string();
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_password_file_names_are_accepted() {
        let base = |extra: Vec<(&'static str, &'static str)>| {
            let mut v = vec![("PM_RELAY_SMTP_HOST", "mail.example.org"), ("PM_RELAY_SMTP_USER", "u@example.org")];
            v.extend(extra);
            Config::from_lookup(move |k| v.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())).unwrap()
        };
        let a = base(vec![("PM_RELAY_SMTP_PASSWORD_FILE", "/run/secrets/a")]);
        assert_eq!(a.smtp.unwrap().password_file, PathBuf::from("/run/secrets/a"));
        let b = base(vec![("SMTP_PASSWORD_FILE", "/run/secrets/b")]);
        let b = b.smtp.unwrap();
        assert_eq!(b.password_file, PathBuf::from("/run/secrets/b"));
        assert_eq!(b.tls, SmtpTls::Implicit);
        assert_eq!(b.port, 465);
    }

    #[test]
    fn trusted_proxies_are_read_and_checked() {
        let c = Config::from_lookup(|k| (k == "PM_RELAY_TRUSTED_PROXIES").then(|| "172.31.240.1/32, fd00::/8".to_string())).unwrap();
        assert_eq!(c.trusted_proxies.len(), 2);
        assert!(Config::from_lookup(|k| (k == "PM_RELAY_TRUSTED_PROXIES").then(|| "everyone".to_string())).is_err());
        assert!(Config::defaults().trusted_proxies.is_empty(), "only loopback by default");
    }

    #[test]
    fn password_value_in_env_is_not_a_thing() {
        let r = Config::from_lookup(|k| match k {
            "PM_RELAY_SMTP_HOST" => Some("h".into()),
            "PM_RELAY_SMTP_USER" => Some("u".into()),
            "PM_RELAY_SMTP_PASSWORD" => Some("hunter2".into()),
            _ => None,
        });
        assert!(r.is_err(), "a password env value must not satisfy the config");
    }
}
