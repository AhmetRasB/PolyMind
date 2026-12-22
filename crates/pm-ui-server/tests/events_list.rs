//! Every event the server sends must be in the advertised `EVENTS` list (hello-ok `features.events`), so a client
//! that subscribes by that list does not miss one (S2-165). The test reads the crate's own source for the ways an
//! event is sent: `emit_event("x"`, `OutFrame::new("x"`, and the `EV_*` / `EVENT` name constants.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The string literal that follows `needle` (spaces and line breaks allowed in between), for every match.
fn literals_after(text: &str, needle: &str) -> Vec<String> {
    let mut v = vec![];
    let mut rest = text;
    while let Some(i) = rest.find(needle) {
        rest = &rest[i + needle.len()..];
        let t = rest.trim_start();
        if let Some(body) = t.strip_prefix('"') {
            if let Some(end) = body.find('"') {
                v.push(body[..end].to_string());
            }
        }
    }
    v
}

/// The value of `const EV_...: &str = "x";`, `const EVENT: &str = "x";` and `const ..._CHANGED: &str = "x";`.
fn event_consts(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter_map(|l| {
            let l = l.strip_prefix("pub ").or_else(|| l.strip_prefix("pub(super) ")).or_else(|| l.strip_prefix("pub(crate) ")).unwrap_or(l);
            let l = l.strip_prefix("const ")?;
            let (name, value) = l.split_once(": &str = \"")?;
            (name.starts_with("EV_") || name == "EVENT" || name.ends_with("_CHANGED")).then(|| value.split('"').next().unwrap_or("").to_string())
        })
        .collect()
}

#[test]
fn every_sent_event_is_in_the_advertised_list() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    rust_files(&src, &mut files);
    let mut sent: Vec<(String, String)> = vec![];
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        let name = f.strip_prefix(&src).unwrap().display().to_string();
        for needle in ["emit_event(", "OutFrame::new("] {
            sent.extend(literals_after(&text, needle).into_iter().map(|e| (e, name.clone())));
        }
        sent.extend(event_consts(&text).into_iter().map(|e| (e, name.clone())));
    }
    // the approval events are built from a prefix (`{exec|plugin}.approval.{requested|resolved}`)
    for k in ["exec", "plugin"] {
        for s in ["requested", "resolved"] {
            sent.push((format!("{k}.approval.{s}"), "translate.rs".into()));
        }
    }
    // the scan must find the events the list already had, or it is not reading the source
    for known in ["chat", "agent", "sessions.changed", "polymind.accounts.changed", "polymind.council.event"] {
        assert!(sent.iter().any(|(e, _)| e == known), "the scan did not find {known}");
    }
    let missing: Vec<String> = sent.iter().filter(|(e, _)| !pm_ui_server::ADVERTISED_EVENTS.contains(&e.as_str())).map(|(e, f)| format!("{e} ({f})")).collect();
    assert!(missing.is_empty(), "sent but not in methods::EVENTS: {missing:?}");
    for cron in ["cron", "cron.inventory.changed"] {
        assert!(pm_ui_server::ADVERTISED_EVENTS.contains(&cron), "{cron}");
    }
}

#[test]
fn the_advertised_list_has_no_duplicates() {
    let mut seen = std::collections::HashSet::new();
    for e in pm_ui_server::ADVERTISED_EVENTS {
        assert!(seen.insert(*e), "listed twice: {e}");
    }
}
