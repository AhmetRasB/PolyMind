//! Single cases that had no test: a database that cannot be written, chats made during a delete, a Stop at an awkward
//! moment, a built-in provider that comes back, the whole disk under another name (S2-223, S2-275, S2-305).

mod t19b_common;

use pm_types::*;
use serde_json::{json, Value};
use t19b_common::*;

fn new_server(name: &str) -> Value {
    json!({ "raw": json!({ "mcp": { "servers": { name: { "command": "definitely-not-installed", "enabled": false } } } }).to_string() })
}

/// S2-223: a server that cannot be written is an error that names it, in the language of the window.
#[tokio::test]
async fn a_tool_server_that_cannot_be_saved_is_named() {
    let h = harness().await;
    *h.store.refuses.lock().unwrap() = Some("mcp/servers");
    let mut texts = vec![];
    for (locale, name) in [("en", "one"), ("tr", "two")] {
        let mut c = Client::open(&h, locale).await;
        let (code, text) = c.refused("config.patch", new_server(name)).await;
        assert_eq!(code, "server_not_saved", "{text}");
        assert!(text.ends_with(&format!(": {name}")) && !text.contains("database"), "{text}");
        texts.push(text.replace(name, ""));
    }
    assert_ne!(texts[0], texts[1], "both languages");
    assert_eq!(h.store.db.kv_get("mcp/servers").await.unwrap(), None);
    h.server.stop().await;
}

/// The same change sent again, once the database can be written, saves the server.
#[tokio::test]
async fn a_tool_server_that_was_not_saved_can_be_saved_again() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    *h.store.refuses.lock().unwrap() = Some("mcp/servers");
    c.refused("config.patch", new_server("one")).await;
    *h.store.refuses.lock().unwrap() = None;
    c.request("config.patch", new_server("one")).await;
    let saved = h.store.db.kv_get("mcp/servers").await.unwrap().unwrap_or_default();
    assert_eq!(saved[0]["name"], "one", "it answered as saved: {saved}");
    h.server.stop().await;
}

/// S2-223: a chat appears under the deleted one each time the delete looks (more than ten). The delete ends, and none of them
/// is left behind.
#[tokio::test]
async fn a_delete_ends_although_chats_keep_appearing_under_the_chat() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let ((key, id), (_, other)) = (c.chat(json!({})).await, c.chat(json!({})).await);
    let id = h.store.db.list_sessions(None, true).await.unwrap().into_iter().map(|s| s.id).find(|s| *s == id || *s == id.replace('-', "")).unwrap();
    *h.store.busy.lock().unwrap() = Some(id.clone());
    let r = c.request("sessions.delete", json!({ "key": key })).await;
    *h.store.busy.lock().unwrap() = None;
    let born = h.store.born.lock().unwrap().clone();
    assert!(born.len() > 10, "{}", born.len());
    assert_eq!((&r["deleted"], r["removedChildren"].as_array().unwrap().len()), (&json!(true), born.len()), "every one is named");
    let left: Vec<String> = h.store.db.list_sessions(None, true).await.unwrap().into_iter().map(|s| s.id).collect();
    assert!(!left.contains(&id) && born.iter().all(|b| !left.contains(b)), "{left:?}");
    assert!(left.iter().any(|s| *s == other || *s == other.replace('-', "")), "another chat stays");
    h.server.stop().await;
}

/// S2-223: the user stops a reply that has only thought so far. After a reload the question says that it was stopped, and the
/// thinking does not read as a finished answer.
#[tokio::test]
async fn a_reply_stopped_while_it_only_thinks_marks_the_question() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let (key, _) = c.chat(json!({})).await;
    let run = c.send(&key, THINK).await;
    until(|| h.thought.load(std::sync::atomic::Ordering::SeqCst)).await;
    let r = c.request("chat.abort", json!({ "sessionKey": key, "runId": run })).await;
    assert_eq!(r["aborted"], true, "{r}");
    assert_eq!(c.end_of(&run, "deny").await.0, "aborted");
    until(|| h.engine.active_runs().is_empty()).await;
    let history = c.request("chat.history", json!({ "sessionKey": key })).await;
    let messages = history["messages"].as_array().unwrap();
    assert_eq!((&messages[0]["role"], &messages[0]["polymindUnanswered"]), (&json!("user"), &json!("stopped")), "{history}");
    let text = |m: &Value| m["content"].as_array().unwrap().iter().any(|b| b["type"] == "text" && b["text"] != "");
    assert!(!messages[1..].iter().any(text), "no answer was given: {history}");
    // the next question is answered, and the mark stays on the first one
    let run = c.send(&key, "and now?").await;
    assert_eq!(c.end_of(&run, "deny").await.0, "final");
    let history = c.request("chat.history", json!({ "sessionKey": key })).await;
    let marked: Vec<bool> = history["messages"].as_array().unwrap().iter().filter(|m| m["role"] == "user").map(|m| m["polymindUnanswered"] == "stopped").collect();
    assert_eq!(marked, [true, false], "{history}");
    h.server.stop().await;
}

/// S2-305: a background run may end by itself at the very moment it is stopped. Whatever comes first, the answer is what
/// happened: "stopped" only for a run that ended as stopped, "already finished" only for one that has its answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_that_meets_the_end_of_a_background_run_says_what_happened() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    for n in 0..60 {
        let engine = h.engine.clone();
        let run = tokio::spawn(async move { engine.run_headless_outcome(&format!("{TAKE} {}", n % 5), None, None, None, None, None).await });
        let id = loop {
            if let Some((id, ..)) = h.engine.headless_runs().first() {
                break Some(id.clone());
            }
            if run.is_finished() {
                break None;
            }
            tokio::task::yield_now().await;
        };
        // (it was over before anybody could see it)
        let Some(id) = id else { continue };
        tokio::time::sleep(std::time::Duration::from_micros(n * 97 % 5_000)).await;
        let r = c.request_raw("polymind.workers.stop", json!({ "kind": "run", "id": id })).await;
        let out = run.await.unwrap().unwrap();
        if r["ok"] == true {
            assert!(r["payload"]["stopped"] == true && out.cancelled, "round {n}: {r}");
        } else {
            assert_eq!(r["error"]["details"]["code"], "BACKGROUND_RUN_ENDED", "round {n}: {r}");
            assert_eq!((out.cancelled, out.text.as_str()), (false, "Done"), "round {n}");
        }
    }
    h.server.stop().await;
}

/// S2-305: the run history of an automation cuts a long file, with a note in the language of each window.
#[tokio::test]
async fn the_note_of_a_cut_message_in_the_run_history_follows_each_window() {
    use base64::Engine as _;
    let h = harness().await;
    let (mut en, mut tr) = (Client::open(&h, "en").await, Client::open(&h, "tr").await);
    let job = json!({ "name": "Report", "enabled": true, "schedule": { "kind": "cron", "expr": "0 9 * * *" }, "sessionTarget": "isolated", "wakeMode": "now", "payload": { "kind": "agentTurn", "message": "go" }, "delivery": { "mode": "none" } });
    let id = en.request("cron.add", job).await["id"].clone();
    en.request("cron.run", json!({ "id": id, "mode": "force" })).await;
    for tries in 0.. {
        let runs = en.request("cron.runs", json!({ "scope": "job", "id": id })).await;
        if runs["entries"].as_array().is_some_and(|e| !e.is_empty()) {
            break;
        }
        assert!(tries < 500, "the run did not end: {runs}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for (c, note) in [(&mut en, "a\n[truncated]"), (&mut tr, "a\n[kısaltıldı]")] {
        let r = c.request("cron.history", json!({ "id": id })).await;
        let url = r["messages"][0]["content"][0]["attachment"]["url"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
        let text = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(url.rsplit(',').next().unwrap()).unwrap()).unwrap();
        assert!(text.ends_with(note) && text.chars().count() < 9_000, "{note}");
    }
    h.server.stop().await;
}

/// S2-223: a server of the user hides a built-in provider with its id. When it is deleted, the built-in one is back with its
/// key, and the lists that name it stay as they are; what used a model of the deleted server is reset.
#[tokio::test]
async fn a_built_in_provider_comes_back_with_its_key_and_its_place_in_the_lists() {
    let h = harness().await;
    h.router.add_key("groq", "key-1", "test-key-0001").await.unwrap();
    let own = json!({ "id": "groq", "displayName": "Mine", "kind": "openai_compatible", "tier": "free", "auth": "none", "baseUrl": "http://127.0.0.1:9/v1" });
    h.router.save_custom_provider(serde_json::from_value(own).unwrap()).await.unwrap();
    let groq = async || h.router.list_providers().await.into_iter().find(|p| p.config.id == "groq").unwrap();
    assert!(!groq().await.config.builtin, "it hides the built-in one");
    let mut c = Client::open(&h, "en").await;
    let prefs = json!({ "only": ["groq", "ovh"], "ignore": [], "order": ["groq"] });
    c.request("polymind.routing.set", json!({ "prefs": prefs })).await;
    c.request("polymind.routing.presets.save", json!({ "slug": "p", "models": [MODEL], "routing": { "only": ["groq", "ovh"] } })).await;
    let mut cfg = h.engine.config();
    cfg.default_target = RouteTarget::Model { model: "groq/my-own".parse().unwrap(), fallbacks: vec![] };
    h.engine.update_config(cfg);

    let r = c.request("polymind.providers.deleteCustom", json!({ "id": "groq" })).await;
    assert_eq!((&r["defaultsReset"], &r["routingCleaned"], &r["presetsChanged"]), (&json!(["model"]), &json!([]), &json!([])), "{r}");
    let now = groq().await;
    assert!(now.config.builtin && now.config.base_url.as_deref() != Some("http://127.0.0.1:9/v1"));
    assert_eq!(now.keys.iter().map(|k| k.label.as_str()).collect::<Vec<_>>(), ["key-1"]);
    let routing = c.request("polymind.routing.get", json!({})).await;
    assert_eq!((&routing["prefs"]["only"], &routing["prefs"]["order"]), (&prefs["only"], &prefs["order"]), "{routing}");
    let preset = routing["presets"].as_array().unwrap().iter().find(|p| p["slug"] == "p").unwrap();
    assert_eq!(preset["routing"]["only"], json!(["groq", "ovh"]));
    // there is nothing more to delete: the built-in one stays
    c.refused("polymind.providers.deleteCustom", json!({ "id": "groq" })).await;
    h.server.stop().await;
}

/// S2-275: the text of a missing folder, in both languages, from the skills page.
#[tokio::test]
async fn a_missing_folder_is_named_in_both_languages() {
    let h = harness().await;
    let gone = h.folder("x").join("gone");
    for (locale, start) in [("en", "folder not found: "), ("tr", "Klasör bulunamadı: ")] {
        let mut c = Client::open(&h, locale).await;
        let (code, text) = c.refused("polymind.skills.install", json!({ "path": gone })).await;
        assert_eq!(code, "folder_not_found");
        assert!(text.trim_start_matches("invalid: ").starts_with(start) && text.contains("gone"), "{text}");
    }
    h.server.stop().await;
}

/// The other places where the system disk shows up on this computer (S2-223).
#[cfg(target_os = "linux")]
fn other_disks() -> Vec<String> {
    let mut out = vec!["/proc/self/root".to_string()];
    // `id parent major:minor root mountpoint ...`: the same device and root as "/" is a bind mount of it
    let table = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mounts: Vec<Vec<&str>> = table.lines().map(|l| l.split(' ').collect::<Vec<_>>()).filter(|f| f.len() > 5).collect();
    if let Some(root) = mounts.iter().rfind(|f| f[4] == "/") {
        let same = mounts.iter().filter(|f| f[4] != "/" && f[2] == root[2] && f[3] == root[3] && std::path::Path::new(f[4]).join("usr").is_dir());
        out.extend(same.map(|f| f[4].to_string()));
    }
    out
}
#[cfg(windows)]
fn other_disks() -> Vec<String> {
    let drives = ('A'..='Z').map(|d| format!("{d}:")).filter(|d| std::path::Path::new(&format!("{d}\\")).is_dir());
    let mut out: Vec<String> = drives.flat_map(|d| [format!("{d}\\"), format!("{d}/"), format!("\\\\?\\{d}\\")]).collect();
    let system = std::env::var("SystemDrive").unwrap();
    out.push(format!("{system}\\Windows\\.."));
    out
}
#[cfg(target_os = "macos")]
fn other_disks() -> Vec<String> {
    vec!["/System/Volumes/Data".into(), "/Users/..".into()]
}

/// S2-223: the whole disk is refused under every name it has here: the root of each drive on Windows, a bind mount of `/` on
/// Linux (when this computer has one: making one needs root), the data volume on macOS, and a mounted Windows disk anywhere.
#[tokio::test]
async fn the_whole_disk_is_refused_under_its_other_names() {
    let h = harness().await;
    let mut c = Client::open(&h, "en").await;
    let mounted = h.folder("mnt/c");
    h.folder("mnt/c/Windows/System32");
    let mut disks = other_disks();
    disks.push(mounted.display().to_string());
    disks.push(h.dir.path().ancestors().last().unwrap().display().to_string());
    for disk in disks {
        let (code, _) = c.refused("polymind.council.projects.scan", json!({ "sourceDir": disk })).await;
        assert_eq!(code, "COUNCIL_FOLDER_IS_ROOT", "{disk}");
    }
    c.request("polymind.council.projects.scan", json!({ "sourceDir": h.folder("mnt") })).await;
    h.server.stop().await;
}
