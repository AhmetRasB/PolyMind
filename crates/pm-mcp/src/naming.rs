//! Tool / server name sanitising (`mcp__<server>__<tool>`, `[A-Za-z0-9_-]`, max 64 chars).

pub const MAX_TOOL_NAME_LEN: usize = 64;
/// Where [`tool_name`] cuts a name that is too long, to put a hash behind it.
const CUT_LEN: usize = MAX_TOOL_NAME_LEN - 9;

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

/// The start of every tool name of `server`.
fn prefix(server: &str) -> String {
    format!("mcp__{}__", sanitize_segment(server))
}

/// Whether the names of the tools of both servers start the same (`my srv` and `my_srv`).
pub fn same_prefix(a: &str, b: &str) -> bool {
    sanitize_segment(a) == sanitize_segment(b)
}

/// The registry name of a tool of `server`, given the names of all `saved` servers. It depends on nothing else, so it
/// stays the same whichever servers run. A name that a tool of another saved server could have as well is given to
/// neither: it carries a mark made of the real names. So does the name of a tool with a `twin`, another tool of the same
/// server with the same [`tool_name`] (`do.thing` and `do_thing`).
pub fn registry_name<'a>(server: &str, tool: &str, twin: bool, saved: impl Iterator<Item = &'a str>) -> String {
    let start = prefix(server);
    let full = format!("{start}{}", sanitize_segment(tool));
    let shared = saved.filter(|other| *other != server).map(prefix).any(|other| {
        // the same start, or that of a server whose name goes on where this one ends (`fs` and `fs__work`)
        other == start || (other.starts_with(&start) && full.starts_with(&other))
    });
    // (cut as in `tool_name`, so that `is_tool_of` knows it)
    let kept = &start[..start.len().min(CUT_LEN)];
    let mark_len = 12.min(MAX_TOOL_NAME_LEN - kept.len());
    let plain = tool_name(server, tool);
    // a tool whose own name starts like a mark gets one too, so it never has the marked name of another tool
    let rest = &plain.as_bytes()[kept.len()..];
    let like_mark = rest.len() >= mark_len && rest[..mark_len].iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) && rest.get(mark_len).is_none_or(|b| *b == b'_');
    if !shared && !twin && !like_mark {
        return plain;
    }
    let mark = &mark_of(server, tool)[..mark_len];
    let mut name = format!("{kept}{mark}_{}", sanitize_segment(tool));
    name.truncate(MAX_TOOL_NAME_LEN);
    name
}

fn mark_of(server: &str, tool: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(server.as_bytes());
    h.update([0]);
    h.update(tool.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `registry_name` is a name a tool of `server` can have: also a cut one, and one with a number at its end. Two
/// servers whose names become the same (`my server` and `my_server`), or where one name goes on where the other ends (`a`
/// and `a__b`), cannot be told apart by it: the answer is yes for both.
pub fn is_tool_of(server: &str, registry_name: &str) -> bool {
    let start = prefix(server);
    registry_name.starts_with(&start) || (start.len() > CUT_LEN && registry_name.len() == MAX_TOOL_NAME_LEN && registry_name.starts_with(&start[..CUT_LEN]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_name_is_known_as_one_of_its_server() {
        for server in ["fs", "my server", "a", "a__b", "ağ", &"s".repeat(50), &"s".repeat(56), &"s".repeat(80)] {
            for tool in ["t", "read-file", &"x".repeat(70)] {
                let name = tool_name(server, tool);
                assert!(is_tool_of(server, &name), "{server} {name}");
                assert!(!is_tool_of("other", &name) && !is_tool_of(&format!("x{server}"), &name), "{server} {name}");
            }
        }
        assert!(is_tool_of("fs", "mcp__fs__read_2"));
        for other in ["mcp__fs2__read", "mcp__fs_read", "read", "mcp__", ""] {
            assert!(!is_tool_of("fs", other), "{other}");
        }
    }

    #[test]
    fn two_saved_servers_never_share_a_tool_name() {
        let long = "s".repeat(80);
        let (long_a, long_b) = (format!("{long} "), format!("{long}_"));
        for (a, b) in [("my srv", "my_srv"), ("çay", "şay"), (long_a.as_str(), long_b.as_str())] {
            assert!(same_prefix(a, b));
            for tool in ["a", "read-file", &"x".repeat(70)] {
                let (one, two) = (registry_name(a, tool, false, [a, b].into_iter()), registry_name(b, tool, false, [b, a].into_iter()));
                assert_ne!(one, two);
                for (server, name) in [(a, &one), (b, &two)] {
                    // the plain name belongs to neither, so an old approval of it covers nobody
                    assert_ne!(*name, tool_name(server, tool));
                    assert!(is_tool_of(server, name) && name.len() <= MAX_TOOL_NAME_LEN, "{name}");
                    assert_eq!(registry_name(server, tool, false, [server].into_iter()), tool_name(server, tool), "alone it is the plain name");
                }
            }
        }
        // only the one tool that reaches into the names of the other server
        let saved = ["fs", "fs (work)", "other"];
        let name = |server, tool| registry_name(server, tool, false, saved.into_iter());
        assert_eq!(tool_name("fs", "work___read"), tool_name("fs (work)", "read"));
        assert_eq!(name("fs (work)", "read"), tool_name("fs (work)", "read"));
        assert!(!is_tool_of("fs (work)", &name("fs", "work___read")) && is_tool_of("fs", &name("fs", "work___read")));
        assert_eq!(name("fs", "read"), "mcp__fs__read");
        assert!(!same_prefix("fs", "fs (work)"));
    }

    #[test]
    fn a_marked_name_belongs_to_one_tool() {
        for len in [2, 40, 43, 47, 48, 49, 60] {
            let server = "s".repeat(len);
            let name = |tool: &str, twin| registry_name(&server, tool, twin, [server.as_str()].into_iter());
            let (dot, line) = (name("do.thing", true), name("do_thing", true));
            assert!(dot != line && ![&dot, &line].contains(&&tool_name(&server, "do_thing")), "{len}");
            assert!([&dot, &line].iter().all(|n| is_tool_of(&server, n) && n.len() <= MAX_TOOL_NAME_LEN), "{len}");
            // a tool that is really called what the marked name shows
            if let Some(copy) = dot.strip_prefix(&prefix(&server)) {
                assert_ne!(name(copy, false), dot, "{len}");
            }
        }
        // ordinary names that look a little like a mark stay as they are
        for tool in ["deadbeef", "0123456789abc", "0123456789ab-x", "read_0123456789ab"] {
            assert_eq!(registry_name("fs", tool, false, ["fs"].into_iter()), tool_name("fs", tool));
        }
    }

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
