//! Tool / server name sanitising (`mcp__<server>__<tool>`, `[A-Za-z0-9_-]`, max 64 chars).

pub const MAX_TOOL_NAME_LEN: usize = 64;

/// Replace every character outside `[A-Za-z0-9_-]` with `_`.
pub fn sanitize_segment(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    if out.is_empty() {
        "_".to_string()
    } else {
        out
    }
}

/// FNV-1a 32-bit, used only to keep truncated names unique.
fn fnv32(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Full registry name for a server tool. Always <= 64 chars and `[A-Za-z0-9_-]` only.
pub fn tool_name(server: &str, tool: &str) -> String {
    let full = format!("mcp__{}__{}", sanitize_segment(server), sanitize_segment(tool));
    if full.len() <= MAX_TOOL_NAME_LEN {
        return full;
    }
    // Keep a readable prefix and add a hash of the full name so truncation stays unique.
    let suffix = format!("_{:08x}", fnv32(&full));
    let keep = MAX_TOOL_NAME_LEN - suffix.len();
    // `full` is pure ASCII at this point.
    format!("{}{}", &full[..keep], suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_chars() {
        assert_eq!(tool_name("my server", "do.thing/x"), "mcp__my_server__do_thing_x");
        assert_eq!(tool_name("fs", "read-file_v2"), "mcp__fs__read-file_v2");
        assert_eq!(sanitize_segment("üaï"), "_a_");
        assert_eq!(sanitize_segment(""), "_");
    }

    #[test]
    fn truncates_with_hash() {
        let long = "a".repeat(100);
        let n = tool_name("srv", &long);
        assert_eq!(n.len(), MAX_TOOL_NAME_LEN);
        assert!(n.starts_with("mcp__srv__aaaa"));
        let other = tool_name("srv", &format!("{}b", "a".repeat(99)));
        assert_ne!(n, other);
        assert!(n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
    }
}
