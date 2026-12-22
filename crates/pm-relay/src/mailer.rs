//! Outgoing mail behind a trait: `SmtpMailer` (authenticated submission, certificate verified, no
//! plain-text fallback) and `FakeMailer` (tests). Nothing here logs an address, a code or a body.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use lettre::message::header::{ContentType, Header, HeaderName, HeaderValue};
use lettre::message::{Mailbox, Message};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};

use crate::config::{SmtpConfig, SmtpTls};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailTemplate {
    /// One 8-digit code and one link.
    SignIn { code: String, link: String },
    /// "A new phone was added to your account."
    NewDevice { device_name: String },
    /// `relay send-test-mail`.
    Test,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MailError {
    /// The server refused this recipient for good (5xx on RCPT).
    #[error("recipient rejected")]
    Rejected,
    /// Network, TLS, timeout or a temporary (4xx) refusal.
    #[error("temporary failure")]
    Transient,
    /// Authentication or configuration problem on our side.
    #[error("mail is not configured correctly")]
    Config,
}

impl MailError {
    /// Failure class for logs and the CLI (never more than this).
    pub fn class(&self) -> &'static str {
        match self {
            MailError::Rejected => "rejected",
            MailError::Transient => "transient",
            MailError::Config => "config",
        }
    }
}

#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send(&self, to: &str, template: &MailTemplate) -> Result<(), MailError>;
}

/// Subject and plain-text body (Turkish first, then English). No tracking, no marketing.
pub fn render(template: &MailTemplate) -> (String, String) {
    match template {
        MailTemplate::SignIn { code, link } => (
            "Polymind giriş / sign-in".to_string(),
            format!(
                "Polymind giriş kodunuz: {code}\n\nKod 10 dakika geçerlidir. Uygulamaya yazın ya da şu bağlantıyı açın:\n{link}\n\nBu isteği siz yapmadıysanız bu iletiyi yok sayın. İleti gelmezse istenmeyen posta klasörünüze bakın.\n\n--\n\nYour Polymind sign-in code: {code}\n\nIt is valid for 10 minutes. Type it into the app or open this link:\n{link}\n\nIf you did not ask for this, ignore this message. Check your spam folder if it does not arrive.\n"
            ),
        ),
        MailTemplate::NewDevice { device_name } => (
            "Polymind: yeni cihaz / new device".to_string(),
            format!(
                "Hesabınıza yeni bir cihaz eklendi: {device_name}\n\nSiz eklemediyseniz Polymind > Ayarlar > Uzaktan erişim bölümünden cihazı kaldırın.\n\n--\n\nA new device was added to your account: {device_name}\n\nIf this was not you, remove it in Polymind > Settings > Remote access.\n"
            ),
        ),
        MailTemplate::Test => (
            "Polymind relay test".to_string(),
            "Bu bir deneme iletisidir. / This is a test message from the Polymind relay.\n".to_string(),
        ),
    }
}

#[derive(Clone)]
struct AutoSubmitted;

impl Header for AutoSubmitted {
    fn name() -> HeaderName {
        HeaderName::new_from_ascii_str("Auto-Submitted")
    }
    fn parse(_: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(AutoSubmitted)
    }
    fn display(&self) -> HeaderValue {
        HeaderValue::new(Self::name(), "auto-generated".to_string())
    }
}

pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl SmtpMailer {
    /// Reads the password from `cfg.password_file` (never from an env value).
    pub fn from_config(cfg: &SmtpConfig) -> anyhow::Result<SmtpMailer> {
        let password = std::fs::read_to_string(&cfg.password_file)
            .map_err(|_| anyhow::anyhow!("cannot read the SMTP password file"))?;
        let password = password.trim_end_matches(['\n', '\r']).to_string();
        if password.is_empty() {
            anyhow::bail!("the SMTP password file is empty");
        }
        let builder = match cfg.tls {
            SmtpTls::Implicit => AsyncSmtpTransport::<Tokio1Executor>::relay(&cfg.host),
            SmtpTls::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.host),
        }
        .map_err(|_| anyhow::anyhow!("invalid SMTP host"))?;
        let transport = builder
            .port(cfg.port)
            .credentials(Credentials::new(cfg.user.clone(), password))
            .timeout(Some(Duration::from_secs(15)))
            .build();
        let from = Mailbox::new(
            Some(cfg.from_name.clone()),
            cfg.from_address.parse().map_err(|_| anyhow::anyhow!("invalid sender address"))?,
        );
        Ok(SmtpMailer { transport, from })
    }

    /// Connect and authenticate without sending anything. Returns only the failure class.
    pub async fn self_check(&self) -> Result<(), &'static str> {
        match self.transport.test_connection().await {
            Ok(true) => Ok(()),
            Ok(false) => Err("connect"),
            Err(e) => Err(classify(&e).class()),
        }
    }
}

fn classify(e: &lettre::transport::smtp::Error) -> MailError {
    if e.is_permanent() {
        if let Some(code) = e.status() {
            let s = code.to_string();
            if matches!(s.as_str(), "550" | "551" | "553") {
                return MailError::Rejected;
            }
            if matches!(s.as_str(), "530" | "534" | "535" | "538") {
                return MailError::Config;
            }
        }
        return MailError::Config;
    }
    MailError::Transient
}

#[async_trait]
impl Mailer for SmtpMailer {
    async fn send(&self, to: &str, template: &MailTemplate) -> Result<(), MailError> {
        let to: Mailbox = to.parse().map_err(|_| MailError::Rejected)?;
        let (subject, body) = render(template);
        let msg = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .header(AutoSubmitted)
            .body(body)
            .map_err(|_| MailError::Config)?;
        match tokio::time::timeout(Duration::from_secs(20), self.transport.send(msg)).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(classify(&e)),
            Err(_) => Err(MailError::Transient),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SentMail {
    pub to: String,
    pub template: MailTemplate,
}

/// Test double: records every message, can be told to fail.
#[derive(Clone, Default)]
pub struct FakeMailer {
    sent: Arc<Mutex<Vec<SentMail>>>,
    fail: Arc<Mutex<Option<MailError>>>,
}

impl FakeMailer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sent(&self) -> Vec<SentMail> {
        self.sent.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn fail_with(&self, e: Option<MailError>) {
        *self.fail.lock().unwrap_or_else(|p| p.into_inner()) = e;
    }

    /// Latest sign-in mail to `to`: (code, link).
    pub fn last_sign_in(&self, to: &str) -> Option<(String, String)> {
        self.sent().into_iter().rev().find_map(|m| match m.template {
            MailTemplate::SignIn { code, link } if m.to.eq_ignore_ascii_case(to) => Some((code, link)),
            _ => None,
        })
    }
}

#[async_trait]
impl Mailer for FakeMailer {
    async fn send(&self, to: &str, template: &MailTemplate) -> Result<(), MailError> {
        if let Some(e) = *self.fail.lock().unwrap_or_else(|p| p.into_inner()) {
            return Err(e);
        }
        self.sent.lock().unwrap_or_else(|p| p.into_inner()).push(SentMail { to: to.to_string(), template: template.clone() });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turkish_text_is_proper_turkish() {
        let (subject, body) = render(&MailTemplate::SignIn { code: "12345678".into(), link: "https://relay.example/l?t=x".into() });
        assert!(subject.contains("giriş"), "{subject}");
        assert!(body.contains("geçerlidir") && body.contains("bağlantıyı açın") && body.contains("12345678"), "{body}");
        let (_, body) = render(&MailTemplate::NewDevice { device_name: "Telefon".into() });
        assert!(body.contains("Hesabınıza") && body.contains("Uzaktan erişim") && body.contains("Telefon"), "{body}");
        for (_, b) in [render(&MailTemplate::SignIn { code: "1".into(), link: "l".into() }), render(&MailTemplate::NewDevice { device_name: "d".into() })] {
            for ascii_only in ["giris ", "gecerli", "baglanti", "Hesabiniza", "erisim", "kaldirin"] {
                assert!(!b.contains(ascii_only), "ASCII-only Turkish left: {ascii_only}");
            }
        }
    }
}
