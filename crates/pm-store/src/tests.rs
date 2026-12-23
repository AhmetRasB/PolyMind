use super::*;
use std::path::PathBuf;

fn session(id: &str, project: Option<&str>, parent: Option<&str>, updated: i64) -> SessionMeta {
    SessionMeta {
        id: id.into(),
        project_id: project.map(Into::into),
        parent_id: parent.map(Into::into),
        parent_message_id: None,
        title: format!("t-{id}"),
        kind: SessionKind::Chat,
        cwd: None,
        target: RouteTarget::Auto { tags: vec![] },
        plan_target: None,
        compare_models: vec![],
        agent_profile_id: None,
        mode: AgentMode::Act,
        routing: RoutingPrefs::default(),
        auto_approve: None,
        created_at: updated,
        updated_at: updated,
        archived: false,
        pinned: false,
        cost_usd: 0.0,
        total_tokens: 0,
    }
}

fn msg(id: &str, text: &str) -> Message {
    let mut m = Message::user_text(text);
    m.id = id.into();
    m
}

fn usage(id: &str, provider: &str, model: &str, ok: bool, at: i64, source: &str) -> UsageRecord {
    UsageRecord {
        id: id.into(),
        session_id: None,
        model: ModelRef::new(provider, model),
        input_tokens: 10,
        output_tokens: 5,
        cost_usd: 0.5,
        ttft_ms: Some(100),
        duration_ms: 500,
        ok,
        error: None,
        source: source.into(),
        created_at: at,
    }
}

#[tokio::test]
async fn projects_crud() {
    let s = SqliteStore::open_in_memory().unwrap();
    let p = Project { id: "p1".into(), name: "A".into(), path: PathBuf::from("/tmp/a"), created_at: 1, last_opened_at: None };
    s.upsert_project(&p).await.unwrap();
    let mut p2 = p.clone();
    p2.name = "B".into();
    s.upsert_project(&p2).await.unwrap();
    let l = s.list_projects().await.unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].name, "B");
    s.upsert_session(&session("s1", Some("p1"), None, 5)).await.unwrap();
    s.delete_project("p1").await.unwrap();
    assert!(s.list_projects().await.unwrap().is_empty());
    let s1 = s.get_session("s1").await.unwrap().unwrap();
    assert_eq!(s1.project_id, None);
}

#[tokio::test]
async fn sessions_list_filter_and_children() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.upsert_session(&session("a", Some("p"), None, 1)).await.unwrap();
    s.upsert_session(&session("b", Some("p"), Some("a"), 3)).await.unwrap();
    let mut arch = session("c", Some("p"), None, 2);
    arch.archived = true;
    s.upsert_session(&arch).await.unwrap();
    s.upsert_session(&session("d", Some("q"), None, 4)).await.unwrap();

    let all = s.list_sessions(None, false).await.unwrap();
    assert_eq!(all.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["d", "b", "a"]);
    let with_arch = s.list_sessions(Some("p"), true).await.unwrap();
    assert_eq!(with_arch.len(), 3);
    assert_eq!(s.list_sessions(Some("p"), false).await.unwrap().len(), 2);
    assert!(s.get_session("zzz").await.unwrap().is_none());
    let kids = s.child_sessions("a").await.unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0].id, "b");
}

#[tokio::test]
async fn delete_session_cascades() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.upsert_session(&session("root", None, None, 1)).await.unwrap();
    s.upsert_session(&session("kid", None, Some("root"), 2)).await.unwrap();
    s.upsert_session(&session("grandkid", None, Some("kid"), 3)).await.unwrap();
    s.upsert_session(&session("other", None, None, 4)).await.unwrap();
    s.append_message("grandkid", &msg("m1", "hello unique")).await.unwrap();
    s.append_message("other", &msg("m2", "keep me")).await.unwrap();
    s.add_checkpoint(&Checkpoint { id: "cp".into(), session_id: "kid".into(), message_id: "m".into(), commit: "x".into(), created_at: 1, files_changed: 1, label: None })
        .await
        .unwrap();
    s.kv_set(&format!("{MESSAGE_META_PREFIX}grandkid/m1/stop"), &serde_json::json!("aborted")).await.unwrap();
    s.kv_set(&format!("{MESSAGE_META_PREFIX}other/m2/stop"), &serde_json::json!("aborted")).await.unwrap();
    for k in ["root", "kid", "other", "root/abc"] {
        s.kv_set(&format!("{REVIEW_MARKS_PREFIX}{k}"), &serde_json::json!({ "a.rs": "h" })).await.unwrap();
    }
    s.delete_session("root").await.unwrap();
    // the review marks of the deleted chats go too; another chat's and a folder's own marks stay
    let marks: Vec<String> = s.kv_list(REVIEW_MARKS_PREFIX).await.unwrap().into_iter().map(|(k, _)| k).collect();
    assert_eq!(marks, vec![format!("{REVIEW_MARKS_PREFIX}other"), format!("{REVIEW_MARKS_PREFIX}root/abc")]);
    // the facts of the deleted messages go with them, others stay
    assert!(s.kv_list(&format!("{MESSAGE_META_PREFIX}grandkid/")).await.unwrap().is_empty());
    assert_eq!(s.kv_list(&format!("{MESSAGE_META_PREFIX}other/")).await.unwrap().len(), 1);
    assert!(s.get_session("kid").await.unwrap().is_none());
    assert!(s.get_session("grandkid").await.unwrap().is_none());
    assert!(s.get_session("other").await.unwrap().is_some());
    assert!(s.list_messages("grandkid").await.unwrap().is_empty());
    assert!(s.list_checkpoints("kid").await.unwrap().is_empty());
    assert!(s.search_messages("unique", 10).await.unwrap().is_empty());
    assert_eq!(s.search_messages("keep", 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn messages_append_update_truncate() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.upsert_session(&session("s", None, None, 1)).await.unwrap();
    for (i, t) in ["one", "two", "three", "four"].iter().enumerate() {
        s.append_message("s", &msg(&format!("m{i}"), t)).await.unwrap();
    }
    let l = s.list_messages("s").await.unwrap();
    assert_eq!(l.iter().map(|m| m.text()).collect::<Vec<_>>(), vec!["one", "two", "three", "four"]);

    let mut m1 = msg("m1", "TWO edited");
    m1.created_at = 99;
    s.update_message("s", &m1).await.unwrap();
    assert_eq!(s.list_messages("s").await.unwrap()[1].text(), "TWO edited");
    assert!(s.update_message("s", &msg("nope", "x")).await.is_err());
    assert_eq!(s.search_messages("edited", 5).await.unwrap().len(), 1);
    assert_eq!(s.search_messages("two", 5).await.unwrap().len(), 1); // only the edited row remains indexed

    // appending an existing id replaces it, order preserved
    s.append_message("s", &msg("m0", "ONE again")).await.unwrap();
    assert_eq!(s.list_messages("s").await.unwrap()[0].text(), "ONE again");

    s.truncate_after("s", "m1").await.unwrap();
    let l = s.list_messages("s").await.unwrap();
    assert_eq!(l.len(), 2);
    assert!(s.search_messages("four", 5).await.unwrap().is_empty());
    assert!(s.truncate_after("s", "ghost").await.is_err());
    // seq continues correctly after truncation
    s.append_message("s", &msg("m9", "nine")).await.unwrap();
    assert_eq!(s.list_messages("s").await.unwrap().last().unwrap().id, "m9");
}

#[tokio::test]
async fn search_is_safe_and_prefix() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.upsert_session(&session("s", None, None, 1)).await.unwrap();
    s.append_message("s", &msg("m1", "Implementing the websocket gateway")).await.unwrap();
    let r = s.search_messages("websock", 10).await.unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].0.id, "s");
    // hostile FTS syntax must not error
    assert!(s.search_messages("\"(*) AND OR NEAR", 10).await.is_ok());
    assert!(s.search_messages("   ", 10).await.unwrap().is_empty());
    assert_eq!(s.search_messages("gateway websocket", 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn agents_seeded_once_and_crud() {
    let s = SqliteStore::open_in_memory().unwrap();
    let l = s.list_agents().await.unwrap();
    let handles: Vec<_> = l.iter().map(|a| a.handle.as_str()).collect();
    for h in ["planner", "coder", "reviewer", "researcher", "tester", "docs"] {
        assert!(handles.contains(&h), "missing {h}");
    }
    assert!(l.iter().all(|a| a.builtin));
    s.delete_agent("builtin:coder").await.unwrap();
    assert_eq!(s.list_agents().await.unwrap().len(), 5);
    let mut a = l[0].clone();
    a.id = "custom".into();
    a.builtin = false;
    s.upsert_agent(&a).await.unwrap();
    assert_eq!(s.list_agents().await.unwrap().len(), 6);
}

#[tokio::test]
async fn seed_not_repeated_on_reopen() {
    let dir = std::env::temp_dir().join(format!("pm-store-test-{}", new_id()));
    let path = dir.join("nested").join("db.sqlite");
    {
        let s = SqliteStore::open(&path).unwrap();
        s.delete_agent("builtin:coder").await.unwrap();
    }
    let s = SqliteStore::open(&path).unwrap();
    assert_eq!(s.list_agents().await.unwrap().len(), 5);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn checkpoints() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.upsert_session(&session("s", None, None, 1)).await.unwrap();
    for (i, t) in [30i64, 10, 20].iter().enumerate() {
        s.add_checkpoint(&Checkpoint { id: format!("c{i}"), session_id: "s".into(), message_id: "m".into(), commit: "h".into(), created_at: *t, files_changed: 2, label: Some("x".into()) })
            .await
            .unwrap();
    }
    let l = s.list_checkpoints("s").await.unwrap();
    assert_eq!(l.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["c1", "c2", "c0"]);
    assert!(s.list_checkpoints("none").await.unwrap().is_empty());
}

#[tokio::test]
async fn usage_summary_and_recent() {
    let s = SqliteStore::open_in_memory().unwrap();
    let day = 86_400_000i64;
    let base = 1_700_000_000_000i64;
    s.record_usage(&usage("u1", "groq", "llama", true, base, "chat")).await.unwrap();
    s.record_usage(&usage("u2", "groq", "llama", false, base + 1000, "chat")).await.unwrap();
    s.record_usage(&usage("u3", "nim", "qwen", true, base + 3 * day, "agent")).await.unwrap();

    let sum = s.usage_summary(&UsageQuery::default()).await.unwrap();
    assert_eq!(sum.total.requests, 3);
    assert_eq!(sum.total.errors, 1);
    assert_eq!(sum.total.input_tokens, 30);
    assert_eq!(sum.total.output_tokens, 15);
    assert!((sum.total.cost_usd - 1.5).abs() < 1e-9);
    assert_eq!(sum.by_day.len(), 2);
    assert!(sum.by_day[0].key.parse::<i64>().unwrap() < sum.by_day[1].key.parse::<i64>().unwrap());
    assert_eq!(sum.by_model[0].key, "groq/llama");
    assert_eq!(sum.by_model[0].requests, 2);
    assert_eq!(sum.by_provider.len(), 2);
    assert_eq!(sum.estimated_savings_usd, 0.0);

    let f = s.usage_summary(&UsageQuery { provider: Some("nim".into()), ..Default::default() }).await.unwrap();
    assert_eq!(f.total.requests, 1);
    let f = s.usage_summary(&UsageQuery { source: Some("chat".into()), since: Some(base + 500), until: Some(base + 2000), ..Default::default() }).await.unwrap();
    assert_eq!(f.total.requests, 1);
    let empty = s.usage_summary(&UsageQuery { since: Some(base + 10 * day), ..Default::default() }).await.unwrap();
    assert_eq!(empty.total.requests, 0);
    assert!(empty.by_day.is_empty());

    let r = s.recent_usage(2).await.unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].id, "u3");
}

#[tokio::test]
async fn kv_roundtrip() {
    let s = SqliteStore::open_in_memory().unwrap();
    assert!(s.kv_get("a").await.unwrap().is_none());
    s.kv_set("mcp/one", &serde_json::json!({"x":1})).await.unwrap();
    s.kv_set("mcp/two", &serde_json::json!([1,2])).await.unwrap();
    s.kv_set("mcpx/three", &serde_json::json!(3)).await.unwrap();
    s.kv_set("a_b", &serde_json::json!(1)).await.unwrap();
    s.kv_set("aXb", &serde_json::json!(2)).await.unwrap();
    s.kv_set("mcp/one", &serde_json::json!({"x":2})).await.unwrap();
    assert_eq!(s.kv_get("mcp/one").await.unwrap().unwrap()["x"], 2);
    let l = s.kv_list("mcp/").await.unwrap();
    assert_eq!(l.len(), 2);
    assert_eq!(s.kv_list("a_").await.unwrap().len(), 1);
    s.kv_delete("mcp/one").await.unwrap();
    assert!(s.kv_get("mcp/one").await.unwrap().is_none());
}

#[tokio::test]
async fn find_checkpoint_by_id() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.upsert_session(&session("s", None, None, 1)).await.unwrap();
    s.add_checkpoint(&Checkpoint { id: "cx".into(), session_id: "s".into(), message_id: "m".into(), commit: "h".into(), created_at: 1, files_changed: 0, label: None })
        .await
        .unwrap();
    assert_eq!(s.find_checkpoint("cx").await.unwrap().unwrap().session_id, "s");
    assert!(s.find_checkpoint("nope").await.unwrap().is_none());
}

#[tokio::test]
async fn remote_tables_roundtrip() {
    let s = SqliteStore::open_in_memory().unwrap();
    assert!(s.remote_devices_list().await.unwrap().is_empty());
    let d = RemoteDeviceRow {
        id: "d1".into(),
        name: "Phone".into(),
        ed25519_pub: "e".into(),
        x25519_pub: "x".into(),
        scope: "chat".into(),
        approve_dangerous: false,
        created_ms: 5,
        last_seen_ms: None,
        revoked_ms: None,
    };
    s.remote_device_upsert(&d).await.unwrap();
    let mut d2 = d.clone();
    d2.scope = "approve".into();
    d2.revoked_ms = Some(9);
    s.remote_device_upsert(&d2).await.unwrap();
    assert_eq!(s.remote_devices_list().await.unwrap(), vec![d2.clone()]);
    // the same phone key under a new id replaces the old row
    let mut d3 = d.clone();
    d3.id = "d2".into();
    s.remote_device_upsert(&d3).await.unwrap();
    assert_eq!(s.remote_devices_list().await.unwrap().len(), 1);

    for i in 0..5 {
        let id = s.remote_audit_insert(&RemoteAuditRow { id: 0, ts_ms: i * 10, device_id: Some("d1".into()), device_name: None, event: "connected".into(), method: None, approval_id: None }).await.unwrap();
        assert_eq!(id, i + 1);
    }
    let l = s.remote_audit_list(2, None).await.unwrap();
    assert_eq!(l.iter().map(|r| r.id).collect::<Vec<_>>(), vec![5, 4]);
    assert_eq!(s.remote_audit_list(10, Some(3)).await.unwrap().len(), 2);
    assert_eq!(s.remote_audit_prune(25).await.unwrap(), 3);
    assert_eq!(s.remote_audit_list(10, None).await.unwrap().len(), 2);

    assert_eq!(s.remote_setting_get("k").await.unwrap(), None);
    s.remote_setting_set("k", "v").await.unwrap();
    s.remote_setting_set("k", "w").await.unwrap();
    assert_eq!(s.remote_setting_get("k").await.unwrap().as_deref(), Some("w"));
    assert_eq!(s.remote_settings_all().await.unwrap().len(), 1);
    s.remote_setting_delete("k").await.unwrap();
    assert_eq!(s.remote_setting_get("k").await.unwrap(), None);
}

#[tokio::test]
async fn session_grants_persist_revoke_and_cascade() {
    let dir = std::env::temp_dir().join(format!("pm-store-test-{}", new_id()));
    let path = dir.join("db.sqlite");
    let g = |sid: &str, key: &str, at: i64| SessionGrant {
        session_id: sid.into(),
        grant_key: key.into(),
        tool: key.split('|').next().unwrap_or("").into(),
        approval_id: Some(format!("ap-{at}")),
        created_at: at,
    };
    {
        let s = SqliteStore::open(&path).unwrap();
        s.upsert_session(&session("a", None, None, 1)).await.unwrap();
        s.upsert_session(&session("b", None, None, 1)).await.unwrap();
        s.put_session_grant(&g("a", "bash|Medium|git", 2)).await.unwrap();
        s.put_session_grant(&g("a", "write_file|Low|src", 3)).await.unwrap();
        s.put_session_grant(&g("b", "bash|Medium|npm", 4)).await.unwrap();
        // the same key again replaces the row
        s.put_session_grant(&g("a", "bash|Medium|git", 5)).await.unwrap();
    }
    // a restart keeps them
    let s = SqliteStore::open(&path).unwrap();
    let l = s.list_session_grants().await.unwrap();
    assert_eq!(l.len(), 3);
    assert_eq!(l.last().unwrap(), &g("a", "bash|Medium|git", 5));
    // revoke one
    assert!(s.delete_session_grant("a", "write_file|Low|src").await.unwrap());
    assert!(!s.delete_session_grant("a", "write_file|Low|src").await.unwrap());
    // deleting a session drops its grants
    s.delete_session("b").await.unwrap();
    let l = s.list_session_grants().await.unwrap();
    assert_eq!(l.iter().map(|x| (x.session_id.as_str(), x.grant_key.as_str())).collect::<Vec<_>>(), vec![("a", "bash|Medium|git")]);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn migration_v3_upgrades_a_v2_database() {
    let dir = std::env::temp_dir().join(format!("pm-store-test-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    {
        // a database written by a build that knew migrations v1 and v2 only
        let mut c = Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);").unwrap();
        let tx = c.transaction().unwrap();
        for (i, sql) in MIGRATIONS.iter().take(2).enumerate() {
            tx.execute_batch(sql).unwrap();
            tx.execute("INSERT INTO schema_migrations(version, applied_at) VALUES (?1, 0)", params![i as i64 + 1]).unwrap();
        }
        tx.commit().unwrap();
    }
    let s = SqliteStore::open(&path).unwrap();
    s.upsert_session(&session("a", None, None, 1)).await.unwrap();
    s.put_session_grant(&SessionGrant { session_id: "a".into(), grant_key: "k".into(), tool: "t".into(), approval_id: None, created_at: 1 }).await.unwrap();
    assert_eq!(s.list_session_grants().await.unwrap().len(), 1);
    let v: i64 = s.conn.lock().unwrap().query_row("SELECT MAX(version) FROM schema_migrations", [], |r| r.get(0)).unwrap();
    assert_eq!(v, MIGRATIONS.len() as i64);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn kv_list_prefix_is_case_sensitive_and_literal() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.kv_set("ch/abc/1", &serde_json::json!(1)).await.unwrap();
    s.kv_set("ch/ABC/1", &serde_json::json!(2)).await.unwrap();
    s.kv_set("ch/a%c/1", &serde_json::json!(3)).await.unwrap();
    s.kv_set("ch/a\\c/1", &serde_json::json!(4)).await.unwrap();
    s.kv_set("ch/ğüş/1", &serde_json::json!(5)).await.unwrap();
    let keys = |l: Vec<(String, serde_json::Value)>| l.into_iter().map(|(k, _)| k).collect::<Vec<_>>();
    assert_eq!(keys(s.kv_list("ch/abc/").await.unwrap()), vec!["ch/abc/1"]);
    assert_eq!(keys(s.kv_list("ch/ABC/").await.unwrap()), vec!["ch/ABC/1"]);
    assert_eq!(keys(s.kv_list("ch/a%").await.unwrap()), vec!["ch/a%c/1"]);
    assert_eq!(keys(s.kv_list("ch/a\\").await.unwrap()), vec!["ch/a\\c/1"]);
    assert_eq!(keys(s.kv_list("ch/ğü").await.unwrap()), vec!["ch/ğüş/1"]);
    assert_eq!(s.kv_list("").await.unwrap().len(), 7); // includes the two seed markers
}

#[tokio::test]
async fn one_bad_row_does_not_break_lists() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.upsert_session(&session("ok", None, None, 1)).await.unwrap();
    {
        let c = s.conn.lock().unwrap();
        c.execute("INSERT INTO sessions(id, updated_at, json) VALUES ('bad', 2, '{\"id\":\"bad\"}')", []).unwrap();
        c.execute("INSERT INTO agents(id, json) VALUES ('bad', '{\"id\":\"bad\"}')", []).unwrap();
        c.execute("INSERT INTO projects(id, path, name, created_at, json) VALUES ('bad', '/x', 'x', 1, '{}')", []).unwrap();
    }
    let l = s.list_sessions(None, true).await.unwrap();
    assert_eq!(l.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["ok"]);
    assert_eq!(s.list_agents().await.unwrap().len(), 6);
    assert!(s.list_projects().await.unwrap().is_empty());
}

#[tokio::test]
async fn store_survives_a_panic_inside_a_db_call() {
    let s = SqliteStore::open_in_memory().unwrap();
    let r = s.run(|_c| -> PmResult<()> { panic!("boom") }).await;
    assert!(r.is_err());
    s.kv_set("after", &serde_json::json!(1)).await.unwrap();
    assert_eq!(s.kv_get("after").await.unwrap(), Some(serde_json::json!(1)));
}

#[tokio::test]
async fn concurrent_first_open_of_one_file() {
    let dir = std::env::temp_dir().join(format!("pm-store-test-{}", new_id()));
    let path = dir.join("db.sqlite");
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let p = path.clone();
            std::thread::spawn(move || SqliteStore::open(&p).map(|_| ()))
        })
        .collect();
    for h in handles {
        h.join().unwrap().unwrap();
    }
    let s = SqliteStore::open(&path).unwrap();
    assert_eq!(s.list_agents().await.unwrap().len(), 6);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

/// The desktop app and the CLI open the same file. A write that reads first (append_message, truncate_after,
/// delete_session) must wait for the other process's write instead of failing with "database is locked".
#[tokio::test(flavor = "multi_thread")]
async fn write_waits_for_a_writer_in_another_connection() {
    let dir = std::env::temp_dir().join(format!("pm-store-test-{}", new_id()));
    let path = dir.join("db.sqlite");
    let s = SqliteStore::open(&path).unwrap();
    s.upsert_session(&session("a", None, None, 1)).await.unwrap();
    s.append_message("a", &msg("m0", "zero")).await.unwrap();
    let mut other = Connection::open(&path).unwrap();
    other.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let tx = other.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
    tx.execute("INSERT INTO kv(key, json) VALUES ('other', '1')", []).unwrap();
    let s2 = s.clone();
    let append = tokio::spawn(async move { s2.append_message("a", &msg("m1", "one")).await });
    let s3 = s.clone();
    let truncate = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        s3.truncate_after("a", "m0").await
    });
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    tx.commit().unwrap();
    append.await.unwrap().unwrap();
    truncate.await.unwrap().unwrap();
    assert_eq!(s.kv_get("other").await.unwrap(), Some(serde_json::json!(1)));
    drop(s);
    drop(other);
    let _ = std::fs::remove_dir_all(dir);
}

fn temp_db() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("pm-store-test-{}", new_id()));
    let path = dir.join("db.sqlite");
    (dir, path)
}

#[tokio::test]
async fn builtin_added_by_a_later_build_reaches_an_existing_database() {
    let (dir, path) = temp_db();
    {
        // pretend this database was seeded by a build that did not have "docs" yet
        let s = SqliteStore::open(&path).unwrap();
        s.delete_agent("builtin:docs").await.unwrap();
        s.delete_agent("builtin:coder").await.unwrap(); // the user removed this one
        let ids: Vec<&str> = vec!["builtin:planner", "builtin:coder", "builtin:reviewer", "builtin:researcher", "builtin:tester"];
        s.kv_set("store/agents_seeded_ids", &serde_json::json!(ids)).await.unwrap();
    }
    let s = SqliteStore::open(&path).unwrap();
    let ids: Vec<String> = s.list_agents().await.unwrap().into_iter().map(|a| a.id).collect();
    assert!(ids.contains(&"builtin:docs".to_string()), "new built-in not added: {ids:?}");
    assert!(!ids.contains(&"builtin:coder".to_string()), "deleted built-in came back: {ids:?}");
    let seeded = s.kv_get("store/agents_seeded_ids").await.unwrap().unwrap();
    assert_eq!(seeded.as_array().unwrap().len(), 6);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn database_with_only_the_old_seed_marker_keeps_deleted_builtins_deleted() {
    let (dir, path) = temp_db();
    {
        let s = SqliteStore::open(&path).unwrap();
        s.delete_agent("builtin:coder").await.unwrap();
        s.kv_delete("store/agents_seeded_ids").await.unwrap(); // as written by an older build
    }
    let s = SqliteStore::open(&path).unwrap();
    assert_eq!(s.list_agents().await.unwrap().len(), 5);
    assert_eq!(s.kv_get("store/agents_seeded_ids").await.unwrap().unwrap().as_array().unwrap().len(), 6);
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn database_from_a_newer_build_still_opens() {
    let (dir, path) = temp_db();
    {
        let s = SqliteStore::open(&path).unwrap();
        s.kv_set("k", &serde_json::json!("v")).await.unwrap();
        s.conn.lock().unwrap().execute("INSERT INTO schema_migrations(version, applied_at) VALUES (99, 0)", []).unwrap();
    }
    let s = SqliteStore::open(&path).unwrap();
    assert_eq!(s.kv_get("k").await.unwrap(), Some(serde_json::json!("v")));
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn search_skips_unreadable_rows_and_handles_turkish() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.upsert_session(&session("a", None, None, 1)).await.unwrap();
    s.append_message("a", &msg("m1", "İstanbul'da güzel bir gün")).await.unwrap();
    s.append_message("a", &msg("m2", "Çalışma planı hazır")).await.unwrap();
    assert_eq!(s.search_messages("istanbul", 10).await.unwrap().len(), 1);
    assert_eq!(s.search_messages("GÜZEL", 10).await.unwrap().len(), 1);
    assert_eq!(s.search_messages("calisma", 10).await.unwrap().len(), 0); // dotless ı is a letter of its own
    assert_eq!(s.search_messages("çalış", 10).await.unwrap().len(), 1);
    // a damaged message row must not make the whole search fail
    s.conn.lock().unwrap().execute("UPDATE messages SET json='{}' WHERE id='m1'", []).unwrap();
    s.append_message("a", &msg("m3", "İstanbul yine")).await.unwrap();
    let r = s.search_messages("istanbul", 10).await.unwrap();
    assert_eq!(r.iter().map(|(_, m)| m.id.as_str()).collect::<Vec<_>>(), vec!["m3"]);
}

#[tokio::test]
async fn recent_usage_skips_an_unreadable_row() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.record_usage(&usage("u1", "p", "m", true, 1, "chat")).await.unwrap();
    s.record_usage(&usage("u2", "p", "m", true, 2, "chat")).await.unwrap();
    s.conn.lock().unwrap().execute("UPDATE usage SET json='{}' WHERE id='u2'", []).unwrap();
    let l = s.recent_usage(10).await.unwrap();
    assert_eq!(l.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(), vec!["u1"]);
}

#[tokio::test]
async fn messages_keep_order_on_reappend_and_truncate_cleans_search() {
    let s = SqliteStore::open_in_memory().unwrap();
    s.upsert_session(&session("a", None, None, 1)).await.unwrap();
    for (id, t) in [("m1", "alpha"), ("m2", "beta"), ("m3", "gamma")] {
        s.append_message("a", &msg(id, t)).await.unwrap();
    }
    // re-appending an existing id updates it in place (streaming), it does not move to the end
    s.append_message("a", &msg("m1", "alpha edited")).await.unwrap();
    let ids = |l: Vec<Message>| l.into_iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(ids(s.list_messages("a").await.unwrap()), vec!["m1", "m2", "m3"]);
    assert_eq!(s.search_messages("edited", 10).await.unwrap().len(), 1);
    assert_eq!(s.search_messages("alpha", 10).await.unwrap().len(), 1);
    s.truncate_after("a", "m1").await.unwrap();
    assert!(s.search_messages("gamma", 10).await.unwrap().is_empty());
    // new messages after a truncate continue after the kept one
    s.append_message("a", &msg("m4", "delta")).await.unwrap();
    assert_eq!(ids(s.list_messages("a").await.unwrap()), vec!["m1", "m4"]);
    assert!(matches!(s.truncate_after("a", "nope").await, Err(PmError::NotFound(_))));
    assert!(matches!(s.update_message("a", &msg("nope", "x")).await, Err(PmError::NotFound(_))));
}

#[tokio::test]
async fn migration_v4_scrubs_account_ids_from_stored_errors() {
    let (dir, path) = temp_db();
    std::fs::create_dir_all(&dir).unwrap();
    let leaky = "Rate limit reached for model `m` in organization `org_01abcdefghjkmnpqrstvwxyz2` on tokens per minute: Limit 8000. Signed in as someone@example.com";
    {
        // a database written by a build that knew migrations v1 to v3, with error texts stored before the redactor
        let mut c = Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);").unwrap();
        let tx = c.transaction().unwrap();
        for (i, sql) in MIGRATIONS.iter().take(3).enumerate() {
            tx.execute_batch(sql).unwrap();
            tx.execute("INSERT INTO schema_migrations(version, applied_at) VALUES (?1, 0)", params![i as i64 + 1]).unwrap();
        }
        let mut bad = usage("u1", "groq", "m", false, 5, "chat");
        bad.error = Some(leaky.into());
        let good = usage("u2", "groq", "m", true, 6, "chat");
        for u in [&bad, &good] {
            tx.execute(
                "INSERT INTO usage(id, session_id, provider, model, source, input_tokens, output_tokens, cost_usd, ok, created_at, json) VALUES (?1,NULL,'groq','m','chat',1,1,0,?2,?3,?4)",
                params![u.id, u.ok as i64, u.created_at, serde_json::to_string(u).unwrap()],
            )
            .unwrap();
        }
        tx.execute("INSERT INTO usage(id, session_id, provider, model, source, input_tokens, output_tokens, cost_usd, ok, created_at, json) VALUES ('broken',NULL,'p','m','chat',1,1,0,0,7,'{\"error\":\"not json')", []).unwrap();
        let keys = serde_json::json!([{ "label": "key-1", "last_error": leaky, "nested": { "lastError": leaky } }]);
        tx.execute("INSERT INTO kv(key, json) VALUES ('router/keys/groq', ?1)", params![keys.to_string()]).unwrap();
        tx.execute("INSERT INTO kv(key, json) VALUES ('other/thing', ?1)", params![serde_json::json!({ "error": leaky }).to_string()]).unwrap();
        tx.commit().unwrap();
    }
    let s = SqliteStore::open(&path).unwrap();
    let rows = s.recent_usage(10).await.unwrap();
    let u1 = rows.iter().find(|u| u.id == "u1").unwrap();
    let e = u1.error.as_deref().unwrap();
    assert!(!e.contains("org_01") && !e.contains("example.com"), "{e}");
    assert!(e.contains("Limit 8000") && e.contains("model `m`"), "the rest of the text stays: {e}");
    assert!(rows.iter().find(|u| u.id == "u2").unwrap().error.is_none());
    let keys = s.kv_get("router/keys/groq").await.unwrap().unwrap().to_string();
    assert!(!keys.contains("org_01") && !keys.contains("example.com"), "{keys}");
    // only the router's own rows are touched in kv
    assert!(s.kv_get("other/thing").await.unwrap().unwrap().to_string().contains("org_01"));
    let v: i64 = s.conn.lock().unwrap().query_row("SELECT MAX(version) FROM schema_migrations", [], |r| r.get(0)).unwrap();
    assert_eq!(v, MIGRATIONS.len() as i64);
    drop(s);
    // opening again does not run the step again (and does not fail)
    let s = SqliteStore::open(&path).unwrap();
    assert_eq!(s.recent_usage(10).await.unwrap().iter().find(|u| u.id == "u1").unwrap().error.as_deref(), Some(e));
    drop(s);
    let _ = std::fs::remove_dir_all(dir);
}

/// S2-160: the store scrubs errors under the router's key prefix; a renamed prefix in either crate must fail here.
#[test]
fn router_keys_prefix_matches_the_router() {
    assert_eq!(crate::ROUTER_KEYS_PREFIX, pm_router::KEYS_PREFIX);
}
