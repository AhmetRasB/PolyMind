//! Outgoing webhooks (automation delivery, webhook channels) go to the public internet only (S2-173).
//!
//! The settings page refuses a private address when the URL is saved, but a public host name can resolve to a private
//! or link-local address later (DNS rebinding, or simply a name that points at 169.254.169.254). So the check is made
//! again when the request is sent: the webhook client resolves names through [`PublicOnly`], which refuses a name with
//! any private address, an IP written in the URL is checked by [`check_url`], and redirects are not followed.

use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use pm_types::{PmError, PmResult};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

/// Looks up the addresses of a host name (the system resolver, or a fake one in tests).
pub(crate) trait Lookup: Send + Sync {
    fn lookup(&self, host: String) -> Pin<Box<dyn Future<Output = io::Result<Vec<SocketAddr>>> + Send>>;
}

/// The system resolver.
pub(crate) struct SystemLookup;

impl Lookup for SystemLookup {
    fn lookup(&self, host: String) -> Pin<Box<dyn Future<Output = io::Result<Vec<SocketAddr>>> + Send>> {
        Box::pin(async move { Ok(tokio::net::lookup_host((host.as_str(), 0)).await?.collect()) })
    }
}

/// Whether `ip` is this computer, a private network or otherwise not a public internet address: loopback, private,
/// link-local (cloud metadata services), carrier-grade NAT, benchmarking, documentation, unique-local IPv6,
/// unspecified, broadcast and multicast. Same rules as the save-time check of the settings page.
pub(crate) fn private_ip(ip: IpAddr) -> bool {
    let v4 = |ip: Ipv4Addr| {
        let o = ip.octets();
        ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() || ip.is_documentation()
            || o[0] == 0
            || o[0] >= 240
            || (o[0] == 192 && o[1] == 0 && o[2] == 0)
            || (o[0] == 192 && o[1] == 88 && o[2] == 99)
            || (o[0] == 100 && (o[1] & 0xC0) == 64)
            || (o[0] == 198 && (o[1] & 0xFE) == 18)
    };
    match ip {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => {
            let inner = |a: u16, b: u16| v4(Ipv4Addr::from((u32::from(a) << 16) | u32::from(b)));
            match ip.segments() {
                // an address that carries an IPv4 one leads there: compatible (also :: and ::1), mapped, translated, NAT64
                [0, 0, 0, 0, 0, 0, a, b] | [0, 0, 0, 0, 0, 0xFFFF, a, b] | [0, 0, 0, 0, 0xFFFF, 0, a, b] | [0x64, 0xFF9B, 0, 0, 0, 0, a, b] => inner(a, b),
                // 6to4
                [0x2002, a, b, ..] => inner(a, b),
                // NAT64 of the own network, Teredo, documentation, discard
                [0x64, 0xFF9B, 1, ..] | [0x2001, 0..=0x1FF, ..] | [0x2001, 0xDB8, ..] | [0x3FFF, 0..=0xFFF, ..] | [0x100, 0, 0, 0, ..] => true,
                // only 2000::/3 is public internet space
                [first, ..] => (first & 0xE000) != 0x2000,
            }
        }
    }
}

const PRIVATE: &str = "the webhook address is on this computer or a private network";

/// A resolver that refuses a name when any of its addresses is private (a name with one public and one private
/// address could be sent to either).
pub(crate) struct PublicOnly(pub Arc<dyn Lookup>);

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let lookup = self.0.clone();
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = lookup.lookup(host).await?;
            if addrs.is_empty() {
                return Err(io::Error::new(io::ErrorKind::NotFound, "the webhook host has no address").into());
            }
            if addrs.iter().any(|a| private_ip(a.ip())) {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, PRIVATE).into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// The client outgoing webhooks are sent with: names resolve through [`PublicOnly`], no redirects.
pub(crate) fn webhook_client(lookup: Arc<dyn Lookup>) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .user_agent("polymind-gateway")
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(PublicOnly(lookup)))
        .build()
        .unwrap_or_default()
}

/// Send-time check of the URL itself: an IP written in it does not go through the resolver.
pub(crate) fn check_url(url: &str) -> PmResult<()> {
    let u = reqwest::Url::parse(url).map_err(|_| PmError::Invalid("the webhook address is not a valid URL".into()))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(PmError::Invalid("the webhook address must start with http:// or https://".into()));
    }
    // The URL parser already turned numeric spellings such as `http://2852039166/` into a dotted address.
    let Some(host) = u.host_str().filter(|h| !h.is_empty()) else {
        return Err(PmError::Invalid("the webhook address has no host".into()));
    };
    let host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.');
    let private = match host.parse::<IpAddr>() {
        Ok(ip) => private_ip(ip),
        Err(_) => host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost"),
    };
    if private {
        return Err(PmError::Invalid(PRIVATE.into()));
    }
    Ok(())
}

/// Send-time error text of a webhook request: says when the address was refused as private.
pub(crate) fn send_error(e: reqwest::Error) -> PmError {
    let mut src: Option<&(dyn std::error::Error + 'static)> = Some(&e);
    while let Some(s) = src {
        if s.to_string().contains(PRIVATE) {
            return PmError::Invalid(PRIVATE.into());
        }
        src = s.source();
    }
    PmError::other(e.without_url())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Answers from a fixed table; never touches the network.
    pub(crate) struct FakeLookup(pub HashMap<&'static str, Vec<IpAddr>>);

    impl Lookup for FakeLookup {
        fn lookup(&self, host: String) -> Pin<Box<dyn Future<Output = io::Result<Vec<SocketAddr>>> + Send>> {
            let r = self.0.get(host.as_str()).map(|ips| ips.iter().map(|ip| SocketAddr::new(*ip, 0)).collect()).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown host"));
            Box::pin(async move { r })
        }
    }

    fn fake() -> Arc<dyn Lookup> {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        Arc::new(FakeLookup(HashMap::from([
            ("hooks.example.com", vec![ip("93.184.216.34")]),
            ("metadata.example.com", vec![ip("169.254.169.254")]),
            ("intranet.example.com", vec![ip("10.0.0.7")]),
            ("mixed.example.com", vec![ip("93.184.216.34"), ip("192.168.1.10")]),
            ("v6.example.com", vec![ip("fe80::1")]),
        ])))
    }

    #[tokio::test]
    async fn a_public_name_that_resolves_to_a_private_address_is_refused() {
        let r = PublicOnly(fake());
        for host in ["metadata.example.com", "intranet.example.com", "mixed.example.com", "v6.example.com"] {
            let e = r.resolve(host.parse().unwrap()).await.err().unwrap_or_else(|| panic!("{host} must be refused"));
            assert!(e.to_string().contains(PRIVATE), "{host}: {e}");
        }
        let ok: Vec<SocketAddr> = r.resolve("hooks.example.com".parse().unwrap()).await.unwrap().collect();
        assert_eq!(ok, vec!["93.184.216.34:0".parse().unwrap()]);
    }

    /// The real send path: the webhook client refuses before any connection is made, and the error says why.
    #[tokio::test]
    async fn the_webhook_client_refuses_at_send_time() {
        let c = webhook_client(fake());
        let e = c.post("http://metadata.example.com/latest").send().await.unwrap_err();
        assert!(matches!(send_error(e), PmError::Invalid(m) if m == PRIVATE));
    }

    #[test]
    fn ip_literals_are_checked_in_the_url() {
        for bad in ["http://169.254.169.254/", "http://127.0.0.1:8080/x", "http://[::1]/", "http://[64:ff9b::7f00:1]/", "http://[::127.0.0.1]/", "http://[2002:7f00:1::]/", "http://[fec0::1]/", "http://2852039166/", "http://localhost/", "ftp://example.com/", "not a url"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        for ok in ["https://hooks.example.com/in", "http://93.184.216.34/x", "http://[2606:2800:220:1::1]/", "http://[64:ff9b::5db8:d822]/"] {
            assert!(check_url(ok).is_ok(), "{ok}");
        }
    }
}
