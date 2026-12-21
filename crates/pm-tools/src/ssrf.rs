//! SSRF protection for `web_fetch`: only public unicast addresses may be contacted.
//!
//! Layers (all must pass, redirects included):
//! 1. URL shape: http/https only, no userinfo, host not `localhost`/`*.local`/`*.internal`...
//! 2. Literal IP hosts (the `url` crate already canonicalises decimal / octal / hex IPv4 forms such as
//!    `2130706433`, `0177.0.0.1`, `0x7f.1`) are checked against the block list, IPv4-mapped /
//!    compatible / 6to4 / NAT64 IPv6 forms included.
//! 3. Domain names are resolved and every returned address must be public (`check_url_resolved`),
//!    and the HTTP client uses [`PublicOnlyResolver`] so the address actually connected to is
//!    filtered again (DNS rebinding between check and connect cannot swap in a private address).
//! 4. Redirects are followed manually, re-running 1-3 for every hop.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::Url;

fn v4_blocked(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64) // 100.64.0.0/10 CGNAT
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24 IETF protocol assignments
        || (o[0] == 192 && o[1] == 0 && o[2] == 2) // TEST-NET-1
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // benchmarking
        || (o[0] == 198 && o[1] == 51 && o[2] == 100) // TEST-NET-2
        || (o[0] == 203 && o[1] == 0 && o[2] == 113) // TEST-NET-3
        || o[0] >= 240 // reserved / class E
}

fn v6_blocked(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    // IPv4-mapped (::ffff:a.b.c.d) and IPv4-compatible (::a.b.c.d)
    if let Some(v4) = ip.to_ipv4() {
        return v4_blocked(v4);
    }
    let s = ip.segments();
    // fc00::/7 unique local (incl. fd00:ec2::254 AWS metadata), fe80::/10 link local, fec0::/10 site local
    if (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xffc0) == 0xfec0 {
        return true;
    }
    // 2001:db8::/32 documentation, 2001::/32 teredo
    if s[0] == 0x2001 && (s[1] == 0x0db8 || s[1] == 0) {
        return true;
    }
    // 6to4 2002::/16 embeds an IPv4 address in the next 32 bits
    if s[0] == 0x2002 {
        return v4_blocked(Ipv4Addr::new((s[1] >> 8) as u8, s[1] as u8, (s[2] >> 8) as u8, s[2] as u8));
    }
    // NAT64 64:ff9b::/96 embeds the IPv4 address in the last 32 bits
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2..6].iter().all(|x| *x == 0) {
        return v4_blocked(Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8));
    }
    false
}

/// Is `ip` loopback / private / link-local / CGNAT / metadata / otherwise not public unicast?
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v4_blocked(v),
        IpAddr::V6(v) => v6_blocked(v),
    }
}

fn blocked_name(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || h.ends_with(".localdomain")
        || h.ends_with(".home.arpa")
        || h == "metadata"
        || h == "ip6-localhost"
        || h == "ip6-loopback"
}

/// Synchronous checks (scheme, userinfo, literal hosts, special names).
pub fn check_url_literal(url: &Url) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Only http and https URLs are supported.".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URLs with embedded credentials (user:password@host) are not allowed.".into());
    }
    match url.host() {
        None => Err("URL has no host.".into()),
        Some(url::Host::Ipv4(ip)) => {
            if v4_blocked(ip) {
                Err(format!("Blocked: {ip} is a loopback, private, link-local or otherwise non-public address."))
            } else {
                Ok(())
            }
        }
        Some(url::Host::Ipv6(ip)) => {
            if v6_blocked(ip) {
                Err(format!("Blocked: {ip} is a loopback, private, link-local or otherwise non-public address."))
            } else {
                Ok(())
            }
        }
        Some(url::Host::Domain(d)) => {
            if blocked_name(d) {
                Err(format!("Blocked: {d} refers to the local machine or network."))
            } else {
                Ok(())
            }
        }
    }
}

/// Literal checks plus DNS resolution: every address the name resolves to must be public.
pub async fn check_url_resolved(url: &Url) -> Result<(), String> {
    check_url_literal(url)?;
    if let Some(url::Host::Domain(d)) = url.host() {
        let port = url.port_or_known_default().unwrap_or(80);
        let addrs = tokio::time::timeout(Duration::from_secs(10), tokio::net::lookup_host((d, port)))
            .await
            .map_err(|_| format!("DNS lookup for {d} timed out."))?
            .map_err(|e| format!("DNS lookup for {d} failed: {e}"))?;
        let mut any = false;
        for a in addrs {
            any = true;
            if is_blocked_ip(a.ip()) {
                return Err(format!("Blocked: {d} resolves to {} (loopback, private, link-local or otherwise non-public).", a.ip()));
            }
        }
        if !any {
            return Err(format!("DNS lookup for {d} returned no addresses."));
        }
    }
    Ok(())
}

/// DNS resolver that drops non-public addresses at connect time (anti DNS rebinding).
#[derive(Clone, Copy, Default)]
pub struct PublicOnlyResolver;

impl Resolve for PublicOnlyResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0u16)).await?;
            let ok: Vec<SocketAddr> = addrs.filter(|a| !is_blocked_ip(a.ip())).collect();
            if ok.is_empty() {
                return Err(format!("Blocked: {host} resolves only to non-public addresses.").into());
            }
            Ok(Box::new(ok.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(u: &str) -> bool {
        check_url_literal(&Url::parse(u).unwrap()).is_err()
    }

    #[test]
    fn blocks_loopback_private_metadata_and_encodings() {
        for u in [
            "http://127.0.0.1:4141/v1/models",
            "http://127.1/",
            "http://localhost:4141/",
            "http://LOCALHOST./",
            "http://foo.localhost/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:7f00:1]/",
            "http://[::127.0.0.1]/",
            "http://2130706433/",    // decimal
            "http://0177.0.0.1/",    // octal
            "http://0x7f.0.0.1/",    // hex
            "http://0x7f000001/",    // hex dword
            "http://169.254.169.254/latest/meta-data/",
            "http://[fd00:ec2::254]/",
            "http://[fe80::1]/",
            "http://10.1.2.3/",
            "http://172.16.0.1/",
            "http://172.31.255.255/",
            "http://192.168.0.1/",
            "http://100.64.0.1/",
            "http://100.127.255.255/",
            "http://0.0.0.0/",
            "http://[::]/",
            "http://[2002:7f00:1::1]/",       // 6to4 of 127.0.0.1
            "http://[64:ff9b::7f00:1]/",      // NAT64 of 127.0.0.1
            "http://metadata.google.internal/",
            "http://printer.local/",
            "http://user:pw@example.com/",
            "http://224.0.0.1/",
            "ftp://example.com/",
            "file:///etc/passwd",
        ] {
            assert!(blocked(u), "must be blocked: {u}");
        }
    }

    #[test]
    fn allows_public() {
        for u in ["https://example.com/", "http://93.184.216.34/", "https://[2606:4700:4700::1111]/", "http://100.63.255.255/", "http://172.32.0.1/", "https://docs.rs/x?y=1"] {
            assert!(!blocked(u), "must be allowed: {u}");
        }
    }

    #[tokio::test]
    async fn resolver_check_blocks_localhost_name_resolution() {
        // "localhost" is rejected by name; an arbitrary name that resolves to loopback is rejected after lookup.
        let u = Url::parse("http://localhost:1/").unwrap();
        assert!(check_url_resolved(&u).await.is_err());
    }
}
