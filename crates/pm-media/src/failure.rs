//! What a failed media job says. The answer of a provider can hold account ids or parts of a key and is in its own
//! language, so it is never stored, sent or logged: only the kind of failure is, in PolyMind's words. The first words
//! ("rate limited:", "server error (500):", ...) are the ones of [`pm_types::ProviderError`]; Studio reads the kind
//! from them and words it in English or Turkish.

pub(crate) const AUTH: &str = "the provider did not accept the key";
pub(crate) const RATE: &str = "too many requests right now";
pub(crate) const QUOTA: &str = "the usage limit is reached";
pub(crate) const REFUSED: &str = "the provider refused the request";
pub(crate) const NO_MODEL: &str = "the provider does not offer this model";
pub(crate) const NETWORK: &str = "the provider could not be reached";
pub(crate) const SERVER: &str = "the provider has a problem right now";

const KINDS: [(&str, &str); 7] = [
    ("authentication failed: ", AUTH),
    ("rate limited: ", RATE),
    ("quota exhausted: ", QUOTA),
    ("context too long: ", REFUSED),
    ("bad request: ", REFUSED),
    ("model not found: ", NO_MODEL),
    ("network error: ", NETWORK),
];

/// How the details PolyMind writes itself start (a missing key, a local server that is off, a file it cannot send).
const OWN: [&str; 14] = [
    "needs API key for ",
    "Cloudflare needs the account id ",
    "this Pollinations model needs an API key ",
    "whisper.cpp server is not running at ",
    "Kokoro-FastAPI is not running at ",
    "ComfyUI is not running at ",
    "request timed out",
    "error sending request",
    "an input file is required",
    "cannot read input file '",
    "input file is too large (",
    "text to speak is empty",
    "Runway models need an input image",
    SERVER,
];

/// Texts that older versions ended with the provider's own words, after the colon.
const CUT: [&str; 5] = ["HTTP ", "fal job failed:", "Replicate prediction failed:", "Runway task failed:", "video job "];

/// The error text of a job without the provider's own words. Cleaning a clean text changes nothing, so it is also used
/// on jobs an older version stored.
pub fn safe_error(text: &str) -> String {
    let own = |detail: &str, words: &str| detail == words || OWN.iter().any(|o| detail.starts_with(o));
    for (prefix, words) in KINDS {
        if let Some(detail) = text.strip_prefix(prefix) {
            return if own(detail, words) { text.to_string() } else { format!("{prefix}{words}") };
        }
    }
    if let Some(rest) = text.strip_prefix("server error (") {
        let status: String = rest.chars().take_while(char::is_ascii_digit).collect();
        return format!("server error ({status}): {SERVER}");
    }
    if CUT.iter().any(|c| text.starts_with(c)) {
        return text.split(':').next().unwrap_or_default().to_string();
    }
    text.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pm_types::ProviderError;

    #[test]
    fn the_providers_own_words_are_dropped_and_ours_stay() {
        let body = || "SECRET-BODY for acct 123: more".to_string();
        let all = [
            (ProviderError::Auth { message: body() }, "authentication failed: "),
            (ProviderError::RateLimited { retry_after_ms: None, message: body() }, "rate limited: "),
            (ProviderError::QuotaExhausted { message: body() }, "quota exhausted: "),
            (ProviderError::ContextTooLong { message: body() }, "context too long: "),
            (ProviderError::BadRequest { message: body() }, "bad request: "),
            (ProviderError::ModelNotFound { message: body() }, "model not found: "),
            (ProviderError::Network { message: body() }, "network error: "),
            (ProviderError::Server { status: 503, message: body() }, "server error (503): "),
            (ProviderError::other(format!("Replicate prediction failed: {}", body())), "Replicate prediction failed"),
            (ProviderError::other(format!("video job failed: {}", body())), "video job failed"),
            (ProviderError::other(format!("HTTP 418: {}", body())), "HTTP 418"),
        ];
        for (e, start) in all {
            let s = safe_error(&e.to_string());
            assert!(s.starts_with(start) && !s.contains("SECRET") && !s.contains("123"), "{s}");
            assert_eq!(safe_error(&s), s, "a clean text stays");
        }
        for ours in ["authentication failed: needs API key for fal.ai - get one at https://fal.ai", "network error: ComfyUI is not running at http://127.0.0.1:8188 - start it and retry", "unsupported: demo: this model needs the network", "timed out after 3 min", "provider returned no output"] {
            assert_eq!(safe_error(ours), ours);
        }
    }

    #[test]
    fn a_status_keeps_its_kind_and_not_its_body() {
        for status in [400, 401, 402, 404, 408, 418, 429, 500] {
            let e = crate::util::map_status(status, None, r#"{"error":{"message":"SECRET-BODY acct 123"}}"#).to_string();
            assert!(!e.contains("SECRET") && !e.contains("123"), "{e}");
            assert_eq!(safe_error(&e), e);
        }
    }
}
