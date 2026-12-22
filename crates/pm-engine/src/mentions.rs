//! `@mention` parsing.

use pm_types::*;

#[derive(Debug, Clone)]
pub(crate) enum Mention {
    Alias { handle: String, target: RouteTarget },
    Agent(AgentProfile),
}

impl Mention {
    pub fn handle(&self) -> &str {
        match self {
            Mention::Alias { handle, .. } => handle,
            Mention::Agent(p) => &p.handle,
        }
    }
    pub fn target(&self) -> RouteTarget {
        match self {
            Mention::Alias { target, .. } => target.clone(),
            Mention::Agent(p) => p.target.clone(),
        }
    }
    pub fn profile(&self) -> Option<AgentProfile> {
        match self {
            Mention::Agent(p) => Some(p.clone()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct MentionParse {
    /// Mentions at the very start of the message.
    pub leading: Vec<Mention>,
    /// Text after the leading mentions.
    pub rest: String,
    /// Known mentions elsewhere in the text.
    pub inline: Vec<Mention>,
}

fn norm(h: &str) -> String {
    h.trim().trim_start_matches('@').to_lowercase()
}

pub(crate) fn lookup(handle: &str, aliases: &[ModelAlias], agents: &[AgentProfile]) -> Option<Mention> {
    let h = norm(handle);
    if h.is_empty() {
        return None;
    }
    // agent handles win over aliases with the same name (more specific).
    if let Some(a) = agents.iter().find(|a| norm(&a.handle) == h) {
        return Some(Mention::Agent(a.clone()));
    }
    aliases
        .iter()
        .find(|a| norm(&a.handle) == h)
        .map(|a| Mention::Alias { handle: norm(&a.handle), target: a.target.clone() })
}

fn is_handle_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/')
}

pub(crate) fn parse(text: &str, aliases: &[ModelAlias], agents: &[AgentProfile]) -> MentionParse {
    let mut out = MentionParse::default();
    let mut rest = text.trim_start();
    // leading mentions
    loop {
        if !rest.starts_with('@') {
            break;
        }
        let body = &rest[1..];
        let end = body.find(|c: char| !is_handle_char(c)).unwrap_or(body.len());
        let tok = body[..end].trim_end_matches('.');
        match lookup(tok, aliases, agents) {
            Some(m) => {
                out.leading.push(m);
                rest = body[end..].trim_start_matches(|c: char| c.is_whitespace() || c == ',' || c == ':');
            }
            None => break,
        }
    }
    out.rest = rest.to_string();
    // inline mentions in the remainder
    let mut chars = out.rest.char_indices().peekable();
    let mut prev_ws = true;
    while let Some((i, c)) = chars.next() {
        if c == '@' && prev_ws {
            let body = &out.rest[i + 1..];
            let end = body.find(|c: char| !is_handle_char(c)).unwrap_or(body.len());
            let tok = body[..end].trim_end_matches('.');
            if let Some(m) = lookup(tok, aliases, agents) {
                if !out.inline.iter().any(|x| x.handle() == m.handle()) {
                    out.inline.push(m);
                }
            }
        }
        prev_ws = c.is_whitespace();
    }
    out
}

/// Does the text ask one model to consult others (so the leading mentions should NOT fan out)?
/// Whole words only: "task", "sort" or "sorry" must not read as "ask" / Turkish "sor".
pub(crate) fn asks_to_consult(rest: &str) -> bool {
    let l = rest.to_lowercase();
    let words: Vec<&str> = l.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| w.starts_with("compare") || w.starts_with("karşılaştır") || w.starts_with("karsilastir")) {
        return false;
    }
    let consult_word = |w: &str| {
        matches!(w, "ask" | "asks" | "tell" | "delegate")
            || w.starts_with("consult")
            || w.starts_with("danış")
            || w.starts_with("danis")
            // Turkish "sor" (ask) and its forms: sor, sorsun, sorar, sorabilir, sorup...; not "sort", "sorry"
            || (w.starts_with("sor") && !w.starts_with("sort") && !w.starts_with("sorr") && !w.starts_with("soru"))
    };
    words.iter().any(|w| consult_word(w)) || words.windows(2).any(|p| p == ["check", "with"])
}
