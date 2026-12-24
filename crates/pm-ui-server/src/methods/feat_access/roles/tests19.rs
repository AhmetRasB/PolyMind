//! Tool lists edited while a role was on (S2-238), chats that keep their own mode (S2-239), chats without notes (S2-261) and
//! drives that hang or are slow (S2-274, S2-294).

use std::path::Path;
use std::time::Instant;

use super::folders::slow::Drive;
use super::*;
use crate::methods::polymind_studio::tests::test_ctx;
use crate::translate::with_request_language;

struct Place {
    ctx: Arc<UiCtx>,
    _dir: tempfile::TempDir,
    root: PathBuf,
}

async fn place() -> Place {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    Place { ctx: test_ctx().await, _dir: dir, root }
}

impl Place {
    fn folder(&self, path: &str) -> PathBuf {
        let p = self.root.join(path);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    async fn project(&self, id: &str) -> PathBuf {
        let path = self.folder(id);
        self.ctx.deps.store.upsert_project(&Project { id: id.into(), name: id.into(), path: path.clone(), created_at: 1, last_opened_at: None }).await.unwrap();
        path
    }

    async fn chat(&self, cwd: &Path) -> String {
        let args = pm_engine::CreateSessionArgs { cwd: Some(cwd.display().to_string()), ..Default::default() };
        let id = self.ctx.deps.engine.create_session(args).await.unwrap().id;
        apply_to_new_session(&self.ctx, &id).await;
        id
    }

    async fn assign(&self, role: &str, kind: &str, target: &str) -> Value {
        assign(&self.ctx, &json!({ "roleId": role, "kind": kind, "target": target })).await.unwrap()
    }

    async fn unassign(&self, kind: &str, target: &str) -> Value {
        unassign(&self.ctx, &json!({ "kind": kind, "target": target })).await.unwrap()
    }

    async fn rules(&self, id: &str) -> Option<AutoApprove> {
        self.ctx.deps.store.get_session(id).await.unwrap().unwrap().auto_approve
    }

    /// The user chooses rules for a chat, or takes them off.
    async fn choose(&self, id: &str, rules: Option<AutoApprove>) {
        self.ctx.deps.engine.update_session(id, move |m| m.auto_approve = rules).await.unwrap();
        set_rules_from(&self.ctx, id, Some(&RulesFrom::User)).await.unwrap();
    }

    async fn tools(&self) -> Vec<String> {
        find_agent(&self.ctx, "ag").await.unwrap().tools
    }

    async fn set_tools(&self, tools: &[&str]) {
        let agent = json!({ "id": "ag", "handle": "ag", "name": "ag", "target": pm_types::RouteTarget::Auto { tags: vec![] }, "tools": tools });
        self.ctx.deps.store.upsert_agent(&serde_json::from_value(agent).unwrap()).await.unwrap();
    }
}

fn role(id: &str) -> AutoApprove {
    builtin_roles().into_iter().find(|r| r.id == id).unwrap().aa
}

#[tokio::test]
async fn a_tool_list_changed_while_a_role_is_on_stays() {
    let p = place().await;
    // not changed: the old list is back, also when it meant every tool, and in another order
    for old in [&["grep"][..], &[]] {
        p.set_tools(old).await;
        p.assign("read-only", "agent", "ag").await;
        let mut turned: Vec<String> = p.tools().await;
        turned.reverse();
        p.set_tools(&turned.iter().map(String::as_str).collect::<Vec<_>>()).await;
        let gone = p.unassign("agent", "ag").await;
        assert_eq!((p.tools().await, &gone["toolsKept"]), (old.iter().map(|t| t.to_string()).collect(), &json!(0)));
        assert!(gone.get("notice").is_none());
    }
    // changed: it stays, and the answer says so
    let mut said = vec![];
    for turkish in [false, true] {
        p.set_tools(&[]).await;
        p.assign("read-only", "agent", "ag").await;
        p.set_tools(&["glob"]).await;
        let gone = with_request_language(turkish, p.unassign("agent", "ag")).await;
        assert_eq!((p.tools().await, &gone["toolsKept"]), (vec!["glob".to_string()], &json!(1)));
        said.push(gone["notice"].as_str().unwrap().to_string());
    }
    assert_ne!(said[0], said[1]);
    // another role in between: what the user made of the first list is what comes back
    p.set_tools(&[]).await;
    p.assign("read-only", "agent", "ag").await;
    p.set_tools(&["glob"]).await;
    p.assign("coder", "agent", "ag").await;
    assert!(p.tools().await.len() > 5);
    p.unassign("agent", "ag").await;
    assert_eq!(p.tools().await, ["glob"]);
}

#[tokio::test]
async fn an_edited_or_deleted_role_leaves_a_changed_tool_list() {
    let p = place().await;
    let saved = |id: Option<&str>, tools: &[&str]| {
        let mut r = json!({ "name": "Mine", "autoApprove": { "readProject": true }, "tools": tools });
        if let Some(id) = id {
            r["id"] = json!(id);
        }
        r
    };
    save(&p.ctx, &saved(None, &["grep"])).await.unwrap();
    p.set_tools(&[]).await;
    p.assign("mine", "agent", "ag").await;
    save(&p.ctx, &saved(Some("mine"), &["grep", "glob"])).await.unwrap();
    assert_eq!(p.tools().await, ["grep", "glob"], "not changed by hand: it follows the role");
    p.set_tools(&["list_dir"]).await;
    // also when the role comes to have the same list by chance
    for tools in [&["grep", "bash"][..], &["list_dir"]] {
        assert_eq!(save(&p.ctx, &saved(Some("mine"), tools)).await.unwrap()["toolsKept"], 1);
        assert_eq!(p.tools().await, ["list_dir"]);
    }
    assert_eq!(delete(&p.ctx, &json!({ "id": "mine" })).await.unwrap()["toolsKept"], 1);
    assert_eq!(p.tools().await, ["list_dir"]);
    // an assignment stored by the build before, which did not note what the role wrote
    for (now, after) in [(READ_TOOLS, &[][..]), (&["glob"], &["glob"])] {
        p.set_tools(now).await;
        p.ctx.deps.store.kv_set(KV_ASSIGN, &json!({ "agents": { "ag": { "roleId": "read-only", "previousTools": [] } } })).await.unwrap();
        p.unassign("agent", "ag").await;
        assert_eq!(p.tools().await, after);
    }
}

#[tokio::test]
async fn the_answer_names_the_chats_that_keep_their_own_mode() {
    let p = place().await;
    let (a, b) = (p.project("a").await, p.project("b").await);
    let (full, follows, elsewhere, off) = (p.chat(&a).await, p.chat(&a).await, p.chat(&b).await, p.chat(&a).await);
    p.choose(&full, Some(role("full"))).await;
    p.choose(&elsewhere, Some(role("full"))).await;
    p.choose(&off, None).await;
    let r = p.assign("read-only", "project", "a").await;
    assert_eq!((&r["sessionsUpdated"], &r["sessionsKept"], &r["sessionsLate"]), (&json!(2), &json!(1), &json!(0)), "{r}");
    let agents = p.ctx.load_agents().await;
    let meta = p.ctx.deps.store.get_session(&full).await.unwrap().unwrap();
    assert_eq!(r["keptSessions"].as_array().unwrap().len(), 1);
    assert_eq!(r["keptSessions"][0]["key"], p.ctx.key_of(&meta, &agents));
    assert_eq!(r["keptSessions"][0]["title"], "New chat");
    assert_eq!((p.rules(&full).await, p.rules(&follows).await), (Some(role("full")), Some(role("read-only"))));
    // chats that only follow the role before are not counted
    let r = with_request_language(true, p.assign("coder", "project", "a")).await;
    assert_eq!((&r["sessionsUpdated"], &r["sessionsKept"]), (&json!(2), &json!(1)));
    assert_eq!(r["keptSessions"][0]["title"], "Yeni sohbet");
    assert_eq!(p.assign("coder", "global", "").await["sessionsKept"], 0);
}

/// S2-261: a chat from before places were noted, with a link that is missing while its project gets another role.
#[cfg(unix)]
#[tokio::test]
async fn a_chat_without_any_note_and_with_a_missing_link() {
    let p = place().await;
    let a = p.project("a").await;
    let link = p.folder("links").join("l");
    std::os::unix::fs::symlink(&a, &link).unwrap();
    p.assign("coder", "project", "a").await;
    let (noted, unknown, bare) = (p.chat(&link).await, p.chat(&link).await, p.chat(&link).await);
    let store = &p.ctx.deps.store;
    for id in [&noted, &unknown, &bare] {
        store.kv_delete(&format!("{KV_HOME}{id}")).await.unwrap();
    }
    for id in [&unknown, &bare] {
        store.kv_delete(&format!("{KV_RULES_FROM}{id}")).await.unwrap();
    }
    p.ctx.deps.engine.update_session(&bare, |m| m.auto_approve = None).await.unwrap();
    std::fs::remove_file(&link).unwrap();
    // the limit: nobody can tell where they are
    p.assign("read-only", "project", "a").await;
    assert_eq!((p.rules(&unknown).await, p.rules(&bare).await), (Some(role("coder")), None));
    std::os::unix::fs::symlink(&a, &link).unwrap();
    for id in [&noted, &unknown, &bare] {
        before_run(&p.ctx, id).await.unwrap();
    }
    assert_eq!((p.rules(&noted).await, p.rules(&bare).await), (Some(role("read-only")), Some(role("read-only"))));
    // not known who chose them: they stay as if the user had
    assert_eq!(p.rules(&unknown).await, Some(role("coder")));
}

fn code(e: &RpcError) -> &str {
    e.details.as_ref().and_then(|d| d["code"].as_str()).unwrap_or_default()
}

#[tokio::test]
async fn a_drive_that_hangs_stops_only_its_own_chats() {
    let p = place().await;
    let (nas, disk) = (p.project("nas").await, p.project("disk").await);
    p.assign("coder", "project", "nas").await;
    p.assign("coder", "project", "disk").await;
    let (on_nas, off_nas, on_disk) = (p.chat(&nas).await, p.chat(&nas).await, p.chat(&disk).await);
    p.choose(&off_nas, None).await;
    let home = p.ctx.deps.store.kv_get(&format!("{KV_HOME}{on_nas}")).await.unwrap();
    assert!(home.is_some());
    let drive = Drive::new(&nas, None);

    // the chat on it waits without holding anybody up, and does not run
    let send = |id: &str| json!({ "sessionKey": format!("agent:main:dashboard:{id}"), "idempotencyKey": "x", "message": "x" });
    let (hung, others) = tokio::join!(before_run(&p.ctx, &on_nas), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(p.ctx.deps.engine.rules_lock().try_lock().is_ok(), "nobody waits for the lock meanwhile");
        let at = Instant::now();
        before_run(&p.ctx, &on_disk).await.unwrap();
        at.elapsed()
    });
    assert_eq!(code(&hung.unwrap_err()), "folder_no_answer");
    assert!(others < RUN_WAITS, "{others:?}");
    // nor does an automation go on with it; the chat stays as it was
    let e = p.ctx.deps.engine.run_headless("go on", None, None, None, Some(on_nas.clone())).await.unwrap_err().to_string();
    assert!(e.contains("not answering") || e.contains("yanıt vermiyor"), "{e}");
    assert!(p.ctx.deps.store.list_messages(&on_nas).await.unwrap().is_empty());
    // known by now: no more waiting, in either language
    let mut said = vec![];
    for turkish in [false, true] {
        let e = with_request_language(turkish, before_run(&p.ctx, &on_nas)).await.unwrap_err();
        said.push(e.message);
    }
    assert_ne!(said[0], said[1]);
    assert!(before_send(&p.ctx, &send(&on_disk)).await.is_ok());

    // no role is taken off it, nothing new is allowed there, and what is allowed less counts at once
    p.unassign("project", "nas").await;
    assert_eq!(p.rules(&on_nas).await, Some(role("coder")));
    assert_eq!(p.assign("full", "project", "nas").await["sessionsLate"], 2);
    assert_eq!((p.rules(&on_nas).await, p.rules(&off_nas).await), (Some(role("coder")), None));
    p.assign("read-only", "project", "nas").await;
    assert_eq!(p.rules(&on_nas).await, Some(role("read-only")));
    // chats elsewhere follow as always
    let r = p.assign("read-only", "project", "disk").await;
    assert_eq!((p.rules(&on_disk).await, &r["sessionsUpdated"]), (Some(role("read-only")), &json!(1)));
    assert_eq!(p.ctx.deps.store.kv_get(&format!("{KV_HOME}{on_nas}")).await.unwrap(), home, "its place is still known");

    // it answers again: the rest follows before the next run
    p.unassign("project", "nas").await;
    drop(drive);
    let end = Instant::now() + Duration::from_secs(30);
    while let Err(e) = before_run(&p.ctx, &on_nas).await {
        assert!(code(&e) == "folder_no_answer" && Instant::now() < end, "{e}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(p.rules(&on_nas).await, None);
}

/// A sub-agent or a fork of a chat whose drive hangs is made with the rules of that chat, and does not run.
#[tokio::test]
async fn a_chat_made_under_one_on_a_hung_drive_does_not_run() {
    let p = place().await;
    let nas = p.project("nas").await;
    p.assign("read-only", "project", "nas").await;
    let parent = p.chat(&nas).await;
    let drive = Drive::new(&nas, None);
    let args = pm_engine::CreateSessionArgs { cwd: Some(nas.display().to_string()), parent_id: Some(parent), ..Default::default() };
    let child = p.ctx.deps.engine.create_session(args).await.unwrap().id;
    assert_eq!(p.rules(&child).await, Some(role("read-only")));
    assert!(before_child_run(&p.ctx, &child).await.is_err());
    // one made directly in the folder has no rules yet: it does not run either
    let new = p.chat(&nas).await;
    assert!(before_run(&p.ctx, &new).await.is_err());
    drop(drive);
    let end = Instant::now() + Duration::from_secs(30);
    while before_child_run(&p.ctx, &child).await.is_err() || before_run(&p.ctx, &new).await.is_err() {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!((p.rules(&child).await, p.rules(&new).await), (Some(role("read-only")), Some(role("read-only"))));
}

/// S2-274: how long changes take with 5,000 chats in 500 folders on a slow drive, and how long another chat waits meanwhile.
/// `cargo test --release -p pm-ui-server --lib measure_a_slow_drive -- --ignored --nocapture`
#[ignore = "a measurement"]
#[tokio::test(flavor = "multi_thread")]
async fn measure_a_slow_drive() {
    for takes in [Some(0), Some(20), Some(100), None] {
        let p = place().await;
        let (nas, disk) = (p.project("nas").await, p.project("disk").await);
        let other = p.chat(&disk).await;
        let like = p.ctx.deps.store.get_session(&other).await.unwrap().unwrap();
        for n in 0..5000 {
            let at = nas.join(format!("a{}/b/c{}", n % 20, n % 500));
            if n < 500 {
                std::fs::create_dir_all(&at).unwrap();
            }
            p.ctx.deps.store.upsert_session(&SessionMeta { id: format!("{n:032x}"), cwd: Some(at), ..like.clone() }).await.unwrap();
        }
        let _drive = Drive::new(&nas, takes.map(Duration::from_millis));
        println!("each folder answers after (ms): {takes:?}");
        for (what, role) in [("role on", Some("read-only")), ("another role", Some("coder")), ("role off", None)] {
            let at = Instant::now();
            let change = async {
                let r = match role {
                    Some(role) => p.assign(role, "project", "nas").await,
                    None => p.unassign("project", "nas").await,
                };
                (at.elapsed(), r["sessionsUpdated"].clone(), r["sessionsLate"].clone())
            };
            let sends = async {
                let mut longest = Duration::ZERO;
                for _ in 0..40 {
                    let at = Instant::now();
                    before_run(&p.ctx, &other).await.unwrap();
                    longest = longest.max(at.elapsed());
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                longest
            };
            let ((took, changed, late), waited) = tokio::join!(change, sends);
            println!("  {what}: {took:.2?} (changed {changed}, late {late}), another chat waited at most {waited:.2?}");
        }
    }
}
