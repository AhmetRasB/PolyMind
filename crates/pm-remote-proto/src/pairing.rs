//! Pairing payload helpers: QR URL, psk / pair_id generation, short code, comparison number.
//!
//! QR URL: `https://<app host>/p#<relay>.<pair_id>.<desktop_static_pub>.<psk>` where the last three
//! dot-separated fields are unpadded base64url (relay host names contain dots, so the fragment is split
//! from the right). The fragment never reaches any server.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use blake2::{Blake2s256, Digest};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::constants::*;
use crate::error::{ProtoError, Result};
use crate::noise::fill_random;

pub fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Strict decode: unpadded, URL-safe alphabet, canonical trailing bits, exact length.
/// The intermediate buffer is wiped: this decodes the psk too.
pub fn b64url_decode_exact<const N: usize>(s: &str) -> Option<[u8; N]> {
    let v = Zeroizing::new(URL_SAFE_NO_PAD.decode(s.as_bytes()).ok()?);
    <[u8; N]>::try_from(&v[..]).ok()
}

/// Maximum length of a whole pairing URL we accept.
const MAX_URL_LEN: usize = 600;
const MAX_RELAY_LEN: usize = 255;

/// What the desktop puts in the QR code.
#[derive(Clone, ZeroizeOnDrop)]
pub struct PairingOffer {
    #[zeroize(skip)]
    pub relay: String,
    #[zeroize(skip)]
    pub pair_id: [u8; PAIR_ID_LEN],
    #[zeroize(skip)]
    pub desktop_static_pub: [u8; KEY_LEN],
    pub psk: [u8; PSK_LEN],
}

impl std::fmt::Debug for PairingOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingOffer")
            .field("relay", &self.relay)
            .field("pair_id", &b64url(&self.pair_id))
            .field("psk", &"<redacted>")
            .finish()
    }
}

/// Relay host (optionally with `:port`): letters, digits, `-`, `.`; labels 1..=63 chars, no leading or
/// trailing `-`.
fn valid_relay(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_RELAY_LEN {
        return false;
    }
    let (host, port) = match s.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (s, None),
    };
    if let Some(p) = port {
        if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u32>().map_or(true, |n| n == 0 || n > 65535) {
            return false;
        }
    }
    !host.is_empty()
        && host.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// App host for the URL (`https://<app host>/p#...`): same host rules, plus no port restriction.
fn valid_app_host(s: &str) -> bool {
    valid_relay(s)
}

fn is_loopback_host(host: &str) -> bool {
    let h = host.rsplit_once(':').map_or(host, |(h, _)| h);
    h == "localhost" || h == "127.0.0.1"
}

impl PairingOffer {
    /// Fresh offer: random pair_id and psk from the OS CSPRNG.
    pub fn generate(relay: &str, desktop_static_pub: [u8; KEY_LEN]) -> Result<Self> {
        if !valid_relay(relay) {
            return Err(ProtoError::BadPairingUrl("relay"));
        }
        let mut pair_id = [0u8; PAIR_ID_LEN];
        let mut psk = [0u8; PSK_LEN];
        fill_random(&mut pair_id)?;
        fill_random(&mut psk)?;
        Ok(Self { relay: relay.to_string(), pair_id, desktop_static_pub, psk })
    }

    /// The fragment without the leading `#`.
    pub fn fragment(&self) -> Result<String> {
        if !valid_relay(&self.relay) {
            return Err(ProtoError::BadPairingUrl("relay"));
        }
        Ok(format!(
            "{}.{}.{}.{}",
            self.relay,
            b64url(&self.pair_id),
            b64url(&self.desktop_static_pub),
            b64url(&self.psk)
        ))
    }

    /// `https://<app_host>/p#<fragment>`. Secret: contains the psk.
    pub fn to_url(&self, app_host: &str) -> Result<Zeroizing<String>> {
        if !valid_app_host(app_host) {
            return Err(ProtoError::BadPairingUrl("app host"));
        }
        let scheme = if is_loopback_host(app_host) { "http" } else { "https" };
        let fragment = Zeroizing::new(self.fragment()?);
        Ok(Zeroizing::new(format!("{scheme}://{app_host}/p#{}", fragment.as_str())))
    }

    /// Strict parse of the fragment (with or without a leading `#`).
    pub fn parse_fragment(fragment: &str) -> Result<Self> {
        let f = fragment.strip_prefix('#').unwrap_or(fragment);
        if f.is_empty() || f.len() > MAX_URL_LEN {
            return Err(ProtoError::BadPairingUrl("length"));
        }
        let mut it = f.rsplitn(4, '.');
        let psk = it.next().ok_or(ProtoError::BadPairingUrl("fields"))?;
        let pubk = it.next().ok_or(ProtoError::BadPairingUrl("fields"))?;
        let pid = it.next().ok_or(ProtoError::BadPairingUrl("fields"))?;
        let relay = it.next().ok_or(ProtoError::BadPairingUrl("fields"))?;
        // exact encoded lengths (22 / 43 / 43 chars) and canonical decoding
        if pid.len() != 22 || pubk.len() != 43 || psk.len() != 43 {
            return Err(ProtoError::BadPairingUrl("field length"));
        }
        if !valid_relay(relay) {
            return Err(ProtoError::BadPairingUrl("relay"));
        }
        let pair_id = b64url_decode_exact::<PAIR_ID_LEN>(pid).ok_or(ProtoError::BadPairingUrl("pair_id"))?;
        let desktop_static_pub = b64url_decode_exact::<KEY_LEN>(pubk).ok_or(ProtoError::BadPairingUrl("public key"))?;
        let psk = b64url_decode_exact::<PSK_LEN>(psk).ok_or(ProtoError::BadPairingUrl("psk"))?;
        Ok(Self { relay: relay.to_string(), pair_id, desktop_static_pub, psk })
    }

    /// Parse a full QR URL; returns `(app_host, offer)`. Requires `https://<host>/p#...` with no query;
    /// plain `http` is accepted only for `localhost` / `127.0.0.1` (development).
    pub fn parse_url(url: &str) -> Result<(String, Self)> {
        if url.len() > MAX_URL_LEN {
            return Err(ProtoError::BadPairingUrl("length"));
        }
        let (rest, https) = if let Some(r) = url.strip_prefix("https://") {
            (r, true)
        } else if let Some(r) = url.strip_prefix("http://") {
            (r, false)
        } else {
            return Err(ProtoError::BadPairingUrl("scheme"));
        };
        let (head, frag) = rest.split_once('#').ok_or(ProtoError::BadPairingUrl("no fragment"))?;
        let host = head.strip_suffix("/p").ok_or(ProtoError::BadPairingUrl("path"))?;
        if !valid_app_host(host) {
            return Err(ProtoError::BadPairingUrl("app host"));
        }
        if !https && !is_loopback_host(host) {
            return Err(ProtoError::BadPairingUrl("scheme"));
        }
        if frag.contains('#') {
            return Err(ProtoError::BadPairingUrl("fragment"));
        }
        Ok((host.to_string(), Self::parse_fragment(frag)?))
    }

    /// `hash(psk)` that the desktop registers with the relay (the relay never learns the psk):
    /// BLAKE2s-256 over `"polymind-remote/pair-offer/v1" || psk`, base64url.
    pub fn psk_hash(&self) -> [u8; 32] {
        psk_hash(&self.psk)
    }
}

pub fn psk_hash(psk: &[u8; PSK_LEN]) -> [u8; 32] {
    let mut h = Blake2s256::new();
    h.update(b"polymind-remote/pair-offer/v1");
    h.update(psk);
    h.finalize().into()
}

/// Random short code: 10 symbols from the unambiguous 31-symbol alphabet (rejection sampling, no bias).
/// ~49.5 bits: it is only a lookup, never a key (see section 4).
pub fn generate_short_code() -> Result<String> {
    let n = SHORT_CODE_ALPHABET.len() as u8; // 31
    let limit = 255 - (255 % n); // 248
    let mut out = String::with_capacity(SHORT_CODE_LEN);
    let mut buf = [0u8; 32];
    while out.len() < SHORT_CODE_LEN {
        fill_random(&mut buf)?;
        for &b in &buf {
            if b < limit && out.len() < SHORT_CODE_LEN {
                out.push(SHORT_CODE_ALPHABET[(b % n) as usize] as char);
            }
        }
    }
    buf.zeroize();
    Ok(out)
}

/// Longest raw input [`normalize_short_code`] looks at (generous room for spaces and dashes).
const MAX_SHORT_CODE_INPUT: usize = 64;

/// User-typed code to canonical form: uppercase, spaces and dashes removed. `None` if the result is
/// not exactly 10 alphabet symbols.
pub fn normalize_short_code(input: &str) -> Option<String> {
    // The input can come from a network request: refuse absurd lengths before allocating.
    if input.len() > MAX_SHORT_CODE_INPUT {
        return None;
    }
    let s: String = input.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect();
    (s.len() == SHORT_CODE_LEN && s.bytes().all(|b| SHORT_CODE_ALPHABET.contains(&b))).then_some(s)
}

/// Display grouping `ABCDE-FGHJK`. Anything that is not exactly 10 ASCII bytes is returned unchanged
/// (the input can come from a relay response, so it must never panic on a char boundary).
pub fn format_short_code(code: &str) -> String {
    if code.len() == SHORT_CODE_LEN && code.is_ascii() {
        format!("{}-{}", &code[..5], &code[5..])
    } else {
        code.to_string()
    }
}

/// 6-digit comparison number from the Noise handshake hash: first 8 bytes (big endian) of
/// `BLAKE2s-256("polymind-remote/sas/v1" || h)` modulo 1 000 000. Both screens show it; the user
/// confirms the match on the desktop.
pub fn comparison_number(handshake_hash: &[u8; 32]) -> u32 {
    let mut h = Blake2s256::new();
    h.update(b"polymind-remote/sas/v1");
    h.update(handshake_hash);
    let d: [u8; 32] = h.finalize().into();
    let n = u64::from_be_bytes(d[..8].try_into().expect("8 bytes"));
    (n % 1_000_000) as u32
}

/// Zero-padded 6-digit display form.
pub fn format_comparison_number(n: u32) -> String {
    format!("{:06}", n % 1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> PairingOffer {
        PairingOffer {
            relay: "polymind-relay.agotasoft.com".into(),
            pair_id: [1; 16],
            desktop_static_pub: [2; 32],
            psk: [3; 32],
        }
    }

    #[test]
    fn url_round_trip() {
        let o = offer();
        let url = o.to_url("polymind-app.agotasoft.com").unwrap();
        assert!(url.starts_with("https://polymind-app.agotasoft.com/p#polymind-relay.agotasoft.com."));
        let (host, p) = PairingOffer::parse_url(&url).unwrap();
        assert_eq!(host, "polymind-app.agotasoft.com");
        assert_eq!(p.relay, o.relay);
        assert_eq!(p.pair_id, o.pair_id);
        assert_eq!(p.desktop_static_pub, o.desktop_static_pub);
        assert_eq!(p.psk, o.psk);
        assert_eq!(PairingOffer::parse_fragment(&o.fragment().unwrap()).unwrap().psk, o.psk);
    }

    #[test]
    fn relay_with_port_and_loopback_http() {
        let mut o = offer();
        o.relay = "127.0.0.1:8443".into();
        let url = o.to_url("localhost:5173").unwrap();
        assert!(url.starts_with("http://localhost:5173/p#127.0.0.1:8443."));
        assert_eq!(PairingOffer::parse_url(&url).unwrap().1.relay, "127.0.0.1:8443");
        // http for a non loopback host is refused
        let bad = url.replace("http://localhost:5173", "http://example.com");
        assert!(PairingOffer::parse_url(&bad).is_err());
    }

    #[test]
    fn strict_parsing_rejections() {
        let good = offer().to_url("app.example.com").unwrap().to_string();
        assert!(PairingOffer::parse_url(&good).is_ok());
        let frag = good.split_once('#').unwrap().1.to_string();
        let cases: Vec<String> = vec![
            good.replace("https://", "ftp://"),
            good.replace("/p#", "/q#"),
            good.replace("/p#", "/p?x=1#"),
            good.replace("/p#", "/p/#"),
            format!("{good}."),                         // extra field
            format!("{good}="),                         // padding
            good.replace("https://app.example.com", "https://user@app.example.com"),
            good.replace("https://app.example.com", "https://app.example.com:99999"),
            good.replace("https://app.example.com", "https://"),
            good.split_once('#').unwrap().0.to_string(), // no fragment
            format!("{good}#dup"),
            format!("{good}%20"),
            "https://app.example.com/p#a.b.c".into(),
            format!("https://app.example.com/p#{}", frag.replace("polymind-relay", "-bad")),
            format!("https://app.example.com/p#{}", frag.replace("polymind-relay.agotasoft.com", "")),
            format!("https://app.example.com/p#{}", "A".repeat(700)),
        ];
        for c in cases {
            assert!(PairingOffer::parse_url(&c).is_err(), "should reject {c}");
        }
        // non-canonical trailing bits in the last base64 char of the psk
        let o = offer();
        let mut f = o.fragment().unwrap();
        let last = f.pop().unwrap();
        assert!(last != 'B');
        f.push('B');
        // either different bytes or rejected; never panics
        let _ = PairingOffer::parse_fragment(&f);
        // wrong lengths of each field
        let parts: Vec<&str> = frag.rsplitn(4, '.').collect();
        let short_psk = format!("{}.{}.{}.{}", parts[3], parts[2], parts[1], &parts[0][..42]);
        assert!(PairingOffer::parse_fragment(&short_psk).is_err());
        let short_pid = format!("{}.{}.{}.{}", parts[3], &parts[2][..21], parts[1], parts[0]);
        assert!(PairingOffer::parse_fragment(&short_pid).is_err());
    }

    #[test]
    fn non_canonical_base64_rejected() {
        // 22 chars encode 16 bytes; the last char must have zero low 4 bits ('A','Q','g','w').
        assert!(b64url_decode_exact::<16>("AAAAAAAAAAAAAAAAAAAAAA").is_some());
        assert!(b64url_decode_exact::<16>("AAAAAAAAAAAAAAAAAAAAAB").is_none());
        assert!(b64url_decode_exact::<16>("AAAAAAAAAAAAAAAAAAAAA+").is_none());
    }

    #[test]
    fn debug_does_not_leak_psk() {
        let o = offer();
        let d = format!("{o:?}");
        assert!(!d.contains(&b64url(&o.psk)));
    }

    #[test]
    fn generate_is_random() {
        let k = [5u8; 32];
        let a = PairingOffer::generate("r.example.com", k).unwrap();
        let b = PairingOffer::generate("r.example.com", k).unwrap();
        assert_ne!(a.psk, b.psk);
        assert_ne!(a.pair_id, b.pair_id);
        assert!(PairingOffer::generate("bad host", k).is_err());
        assert_ne!(a.psk_hash(), b.psk_hash());
    }

    #[test]
    fn short_code_shape() {
        for _ in 0..200 {
            let c = generate_short_code().unwrap();
            assert_eq!(c.len(), 10);
            assert!(c.bytes().all(|b| SHORT_CODE_ALPHABET.contains(&b)));
            assert!(!c.contains(['0', '1', 'O', 'I', 'L']));
            assert_eq!(normalize_short_code(&format_short_code(&c).to_lowercase()).unwrap(), c);
        }
        assert!(normalize_short_code("ABC").is_none());
        assert!(normalize_short_code("0123456789").is_none());
    }

    #[test]
    fn normalize_short_code_user_input_variants() {
        let want = Some("ABCDEFGHJK".to_string());
        for input in [
            "ABCDE-FGHJK",
            "abcde-fghjk",
            " abcde fghjk\n",
            "ABCDE\tFGHJK",
            "ABCDE\u{00A0}FGHJK", // no-break space from a copy/paste
            "AB-CD-EF-GH-JK",
        ] {
            assert_eq!(normalize_short_code(input), want, "{input:?}");
        }
        // Turkish dotless/dotted i and other non-ASCII letters never map into the alphabet
        assert!(normalize_short_code("ABCDEFGHJı").is_none());
        assert!(normalize_short_code("ABCDEFGHJİ").is_none());
        assert!(normalize_short_code("ABCDEFGHJ_").is_none());
        // 11 symbols, or the right symbols buried in a huge input, are refused
        assert!(normalize_short_code("ABCDEFGHJKM").is_none());
        let huge = format!("{}ABCDEFGHJK", " ".repeat(10_000));
        assert!(normalize_short_code(&huge).is_none());
    }

    #[test]
    fn to_url_matches_fragment_and_parses_back() {
        let o = offer();
        let url = o.to_url("app.example.com").unwrap();
        assert_eq!(url.as_str(), format!("https://app.example.com/p#{}", o.fragment().unwrap()));
        assert!(o.to_url("bad host").is_err());
        assert!(o.to_url("").is_err());
        let mut bad = offer();
        bad.relay = "relay..example.com".into();
        assert!(bad.fragment().is_err());
        assert!(bad.to_url("app.example.com").is_err());
    }

    #[test]
    fn format_short_code_never_panics_on_non_ascii() {
        // 10 bytes, but byte 5 is inside a multi-byte char: must not panic.
        assert_eq!(format_short_code("ééééé"), "ééééé");
        assert_eq!(format_short_code("AB€CDEFG"), "AB€CDEFG");
        assert_eq!(format_short_code("ABCDEFGHJK"), "ABCDE-FGHJK");
        assert_eq!(format_short_code("ABC"), "ABC");
        assert!(normalize_short_code("ééééé").is_none());
    }

    #[test]
    fn comparison_number_is_six_digits_and_stable() {
        let h = [0xabu8; 32];
        let n = comparison_number(&h);
        assert!(n < 1_000_000);
        assert_eq!(n, comparison_number(&h));
        assert_eq!(format_comparison_number(7), "000007");
        assert_ne!(comparison_number(&[1; 32]), comparison_number(&[2; 32]));
    }

    #[test]
    fn fuzz_never_panics() {
        let mut s = 99u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        let alphabet = b"abcXYZ019-_.:/#?=%";
        for _ in 0..20_000 {
            let len = (next() % 140) as usize;
            let v: String = (0..len).map(|_| alphabet[(next() % alphabet.len() as u64) as usize] as char).collect();
            let _ = PairingOffer::parse_fragment(&v);
            let _ = PairingOffer::parse_url(&format!("https://a.b/p#{v}"));
        }
    }
}
