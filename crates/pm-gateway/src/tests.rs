//! Integration-style tests: in-process HTTP server with a fake router.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::tests_support::*;
use crate::*;

fn mk(events: Vec<StreamEvent>) -> (Arc<Gateway>, Arc<FakeRouter>, Arc<MemStore>, Arc<EchoRunner>) {
    let router = FakeRouter::new(events);
    let store = Arc::new(MemStore::default());
    let runner = Arc::new(EchoRunner::default());
    let gw = Gateway::new(router.clone(), store.clone(), Arc::new(MemSecrets::default()), EventSink::noop(), runner.clone());
    (gw, router, store, runner)
}

fn script() -> Vec<StreamEvent> {
    vec![
        StreamEvent::TextDelta { text: "Hel".into() },
        StreamEvent::TextDelta { text: "lo".into() },
        StreamEvent::Usage { usage: Usage { input_tokens: 4, output_tokens: 2, ..Default::default() } },
        StreamEvent::Done { stop_reason: StopReason::EndTurn },
    ]
}

async fn serve(gw: &Arc<Gateway>, keys: Vec<String>) -> String {
    let cfg = GatewayConfig { enabled: true, host: "127.0.0.1".into(), port: 0, api_keys: keys, mcp_server: true };
    let st = gw.start(cfg, None).await.unwrap();
    assert!(st.running);
    st.url.unwrap()
}

#[tokio::test]
async fn chat_completions_non_stream_and_stream() {
    let (gw, router, store, _) = mk(script());
    let base = serve(&gw, vec![]).await;
    let c = reqwest::Client::new();

    let v: Value = c
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({"model":"polymind/free","messages":[{"role":"user","content":"hi"}]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["model"], "fake/model-1");
    assert_eq!(v["choices"][0]["message"]["content"], "Hello");
    assert_eq!(v["choices"][0]["finish_reason"], "stop");
    assert_eq!(v["usage"]["total_tokens"], 6);
    {
        let (t, p, _) = router.last.lock().unwrap().clone().unwrap();
        assert_eq!(t, RouteTarget::Auto { tags: vec!["free".into()] });
        assert!(p.free_only);
    }

    let body = c
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({"model":"groq/x","stream":true,"messages":[{"role":"user","content":"hi"}]}))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let datas: Vec<&str> = body.lines().filter_map(|l| l.strip_prefix("data:")).map(|l| l.trim()).collect();
    assert_eq!(*datas.last().unwrap(), "[DONE]");
    let first: Value = serde_json::from_str(datas[0]).unwrap();
    assert_eq!(first["choices"][0]["delta"]["role"], "assistant");
    assert_eq!(first["model"], "fake/model-1");
    let text: String = datas[..datas.len() - 1]
        .iter()
        .filter_map(|d| serde_json::from_str::<Value>(d).ok())
        .filter_map(|v| v["choices"][0]["delta"]["content"].as_str().map(String::from))
        .collect();
    assert_eq!(text, "Hello");
    let fin: Value = serde_json::from_str(datas[datas.len() - 2]).unwrap();
    assert_eq!(fin["choices"][0]["finish_reason"], "stop");
    assert_eq!(fin["usage"]["prompt_tokens"], 4);

    // usage records are written by the router (not the gateway); status counts requests
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(store.usage.lock().unwrap().is_empty());
    assert_eq!(gw.status().await.requests_served, 2);

    let models: Value = c.get(format!("{base}/v1/models")).send().await.unwrap().json().await.unwrap();
    let ids: Vec<&str> = models["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"polymind/auto") && ids.contains(&"polymind/free") && ids.contains(&"fake/model-1"));
    gw.shutdown().await;
}

#[tokio::test]
async fn anthropic_messages_endpoint() {
    let (gw, router, _, _) = mk(script());
    let base = serve(&gw, vec![]).await;
    let c = reqwest::Client::new();
    let v: Value = c
        .post(format!("{base}/v1/messages"))
        .header("x-api-key", "anything")
        .json(&json!({"model":"claude-sonnet-4-5","max_tokens":50,"system":"s","messages":[{"role":"user","content":"hi"}]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["type"], "message");
    assert_eq!(v["content"][0]["text"], "Hello");
    assert_eq!(v["stop_reason"], "end_turn");
    assert_eq!(v["usage"]["output_tokens"], 2);
    assert_eq!(router.last.lock().unwrap().clone().unwrap().0, RouteTarget::Auto { tags: vec![] });

    let body = c
        .post(format!("{base}/v1/messages"))
        .json(&json!({"model":"claude-x","max_tokens":50,"stream":true,"messages":[{"role":"user","content":"hi"}]}))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let events: Vec<&str> = body.lines().filter_map(|l| l.strip_prefix("event:")).map(|l| l.trim()).collect();
    assert_eq!(events.first(), Some(&"message_start"));
    assert_eq!(events.last(), Some(&"message_stop"));
    assert!(events.contains(&"content_block_delta"));

    let n: Value = c.post(format!("{base}/v1/messages/count_tokens")).json(&json!({"messages":[{"role":"user","content":"hello world"}]})).send().await.unwrap().json().await.unwrap();
    assert!(n["input_tokens"].as_u64().unwrap() > 0);
    gw.shutdown().await;
}

#[tokio::test]
async fn auth_and_origin_rules() {
    let (gw, _, _, _) = mk(script());
    let base = serve(&gw, vec!["sk-test".into()]).await;
    let c = reqwest::Client::new();
    let url = format!("{base}/v1/models");
    assert_eq!(c.get(&url).send().await.unwrap().status(), 401);
    assert_eq!(c.get(&url).bearer_auth("wrong").send().await.unwrap().status(), 401);
    assert_eq!(c.get(&url).bearer_auth("sk-test").send().await.unwrap().status(), 200);
    assert_eq!(c.get(&url).header("x-api-key", "sk-test").send().await.unwrap().status(), 200);
    assert_eq!(c.get(format!("{base}/health")).send().await.unwrap().status(), 200);

    // no keys: loopback ok, foreign browser origins refused
    let base = serve(&gw, vec![]).await;
    let url = format!("{base}/v1/models");
    assert_eq!(c.get(&url).send().await.unwrap().status(), 200);
    assert_eq!(c.get(&url).header("origin", "https://evil.example").send().await.unwrap().status(), 403);
    assert_eq!(c.get(&url).header("origin", "http://localhost:5173").send().await.unwrap().status(), 200);

    // Finding 6/17: DNS rebinding (foreign Host) and reverse-proxy headers are refused in no-key mode
    assert_eq!(c.get(&url).header("host", "attacker.example").send().await.unwrap().status(), 403);
    assert_eq!(c.get(&url).header("host", "localhost.attacker.example").send().await.unwrap().status(), 403);
    assert_eq!(c.get(&url).header("x-forwarded-for", "203.0.113.9").send().await.unwrap().status(), 403);
    assert_eq!(c.get(&url).header("forwarded", "for=203.0.113.9").send().await.unwrap().status(), 403);
    assert_eq!(c.get(&url).header("cf-connecting-ip", "203.0.113.9").send().await.unwrap().status(), 403);
    assert_eq!(c.get(&url).header("host", "localhost:4141").send().await.unwrap().status(), 200);
    assert_eq!(c.get(&url).header("host", "[::1]:4141").send().await.unwrap().status(), 200);

    // with a key the same headers are fine (the key is the authentication)
    let base = serve(&gw, vec!["sk-test".into()]).await;
    let url = format!("{base}/v1/models");
    assert_eq!(c.get(&url).bearer_auth("sk-test").header("x-forwarded-for", "203.0.113.9").send().await.unwrap().status(), 200);
    assert_eq!(c.get(&url).bearer_auth("sk-tes").send().await.unwrap().status(), 401);
    assert_eq!(c.get(&url).bearer_auth("sk-test-longer").send().await.unwrap().status(), 401);    gw.shutdown().await;
}

#[tokio::test]
async fn webhook_channel_and_automation_hook() {
    let (gw, _, _, runner) = mk(script());
    let ch = gw.save_channel(
        ChannelConfig {
            id: "wh".into(),
            kind: ChannelKind::Webhook,
            name: "hook".into(),
            enabled: true,
            agent_profile_id: None,
            target: None,
            allow_from: vec![],
            require_mention: true,
            settings: Default::default(),
        },
        None,
    )
    .await
    .unwrap();
    let ch_secret = ch.config.settings.get("generated_secret").cloned().expect("webhook channel secret is generated and shown once");
    assert!(!gw.list_channels().await[0].config.settings.contains_key("generated_secret"), "secret must not be listed again");
    let a = gw
        .save_automation(Automation {
            id: "a1".into(),
            name: "on hook".into(),
            enabled: true,
            schedule: Schedule::Webhook,
            prompt: "got {{payload}}".into(),
            agent_profile_id: None,
            target: None,
            cwd: None,
            delivery: Delivery::Session { session_id: None },
            active_hours: None,
            allow_silent: true,
            last_run_at: None,
            next_run_at: None,
            last_result: None,
            permissions: None,
            webhook_secret: None,
        })
        .await
        .unwrap();
    assert_eq!(a.next_run_at, None);
    let hook_secret = a.webhook_secret.clone().expect("webhook automation gets a random secret, shown once");
    assert!(hook_secret.len() >= 32);
    assert!(gw.list_automations().await[0].webhook_secret.is_none(), "secret must not be listed");
    let base = serve(&gw, vec![]).await;
    let c = reqwest::Client::new();

    // Finding 6: webhooks reject callers without (or with a wrong) per-hook secret.
    assert_eq!(c.post(format!("{base}/channels/webhook/wh")).json(&json!({"text":"ping"})).send().await.unwrap().status(), 401);
    assert_eq!(c.post(format!("{base}/channels/webhook/wh")).header("x-polymind-hook-secret", "nope").json(&json!({"text":"ping"})).send().await.unwrap().status(), 401);
    assert_eq!(c.post(format!("{base}/hooks/a1?wait=1")).json(&json!({"x":1})).send().await.unwrap().status(), 401);
    assert_eq!(c.post(format!("{base}/hooks/a1?wait=1")).header("x-polymind-hook-secret", &ch_secret).json(&json!({"x":1})).send().await.unwrap().status(), 401);
    assert_eq!(c.post(format!("{base}/hooks/nope")).send().await.unwrap().status(), 401);
    assert!(runner.calls.lock().unwrap().is_empty(), "unauthenticated webhooks must not run the agent");

    let v: Value = c.post(format!("{base}/channels/webhook/wh")).header("x-polymind-hook-secret", &ch_secret).json(&json!({"text":"ping"})).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["reply"], "echo: ping");
    let v: Value = c.post(format!("{base}/hooks/a1?wait=1")).header("x-polymind-hook-secret", &hook_secret).json(&json!({"x":1})).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["ok"], true);
    // query-parameter form for senders that cannot set headers
    let st = c.post(format!("{base}/hooks/a1?wait=1&secret={hook_secret}")).json(&json!({"x":2})).send().await.unwrap().status();
    assert_eq!(st, 200);
    let calls = runner.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c.0.contains("\"x\": 1") && c.0.contains("<webhook_payload>")));
    // session id persisted into the delivery
    let a = gw.list_automations().await.into_iter().find(|a| a.id == "a1").unwrap();
    assert!(matches!(a.delivery, Delivery::Session { session_id: Some(_) }));
    gw.shutdown().await;
}

#[tokio::test]
async fn allow_lists_match_sender_ids_not_names() {
    // S2-120: a user name can be changed or taken over, so only the stable sender id lets a message in
    let (gw, _, _, runner) = mk(vec![]);
    let cfg = |allow: &[&str]| ChannelConfig {
        id: "tg".into(),
        kind: ChannelKind::Telegram,
        name: "tg".into(),
        enabled: false,
        agent_profile_id: None,
        target: None,
        allow_from: allow.iter().map(|a| a.to_string()).collect(),
        require_mention: false,
        settings: Default::default(),
    };
    gw.save_channel(cfg(&["@alice", "7", ""]), Some("123:abc".into())).await.unwrap();
    let ctx = gw.channels.lock().unwrap().get("tg").cloned().unwrap();
    assert!(ctx.is_allowed("7") && ctx.is_allowed(" 7 "));
    // "@alice" is a user name: the sender "alice" (id 8) is not let in by it, whatever its name
    assert!(!ctx.is_allowed("8"));
    assert!(!ctx.is_allowed(""), "a blank entry never lets in a message without a sender id");
    let inc = |sender: &'static str| channels::Incoming { chat: "42", sender, is_dm: false, mentioned: true, text: "hi" };
    assert_eq!(ctx.handle(inc("8")).await, channels::Reply::Ignore);
    assert!(runner.calls.lock().unwrap().is_empty());
    assert_eq!(ctx.handle(inc("7")).await, channels::Reply::Text("echo: hi".into()));
    // "*" still means anyone
    gw.save_channel(cfg(&["*"]), None).await.unwrap();
    let ctx = gw.channels.lock().unwrap().get("tg").cloned().unwrap();
    assert!(ctx.is_allowed("8"));
}

#[tokio::test]
async fn pairing_flow() {
    let (gw, _, store, runner) = mk(vec![]);
    gw.save_channel(
        ChannelConfig {
            id: "tg".into(),
            kind: ChannelKind::Telegram,
            name: "tg".into(),
            enabled: false,
            agent_profile_id: None,
            target: None,
            allow_from: vec![],
            require_mention: true,
            settings: Default::default(),
        },
        Some("123:abc".into()),
    )
    .await
    .unwrap();
    let ctx = gw.channels.lock().unwrap().get("tg").cloned().unwrap();
    let inc = |sender: &'static str, dm: bool, mention: bool, text: &'static str| channels::Incoming {
        chat: "42",
        sender,
        is_dm: dm,
        mentioned: mention,
        text,
    };
    // group without mention: ignored
    assert_eq!(ctx.handle(inc("7", false, false, "hi")).await, channels::Reply::Ignore);
    // unknown DM sender gets a code
    let channels::Reply::Text(t) = ctx.handle(inc("7", true, false, "hi")).await else { panic!() };
    assert!(t.contains("Pairing code"));
    let st = gw.list_channels().await;
    assert_eq!(st[0].pending_pairings.len(), 1);
    let code = st[0].pending_pairings[0].1.clone();
    // same sender gets the same code
    let channels::Reply::Text(t2) = ctx.handle(inc("7", true, false, "again")).await else { panic!() };
    assert!(t2.contains(&code));
    assert!(runner.calls.lock().unwrap().is_empty());
    // wrong code fails, right one approves + persists
    assert!(gw.approve_pairing("tg", "000000x").await.is_err());
    gw.approve_pairing("tg", &code).await.unwrap();
    let st = gw.list_channels().await;
    assert!(st[0].pending_pairings.is_empty());
    assert_eq!(st[0].config.allow_from, vec!["7"]);
    let saved: ChannelConfig = serde_json::from_value(store.kv.lock().unwrap().get("gateway/channels/tg").cloned().unwrap()).unwrap();
    assert_eq!(saved.allow_from, vec!["7"]);
    assert!(gw.secrets.get("channel:tg", "token").await.is_some());
    // now the message runs the agent in a persistent session
    assert_eq!(ctx.handle(inc("7", true, false, "hello")).await, channels::Reply::Text("echo: hello".into()));
    assert_eq!(ctx.handle(inc("7", true, false, "again")).await, channels::Reply::Text("echo: again".into()));
    let calls = runner.calls.lock().unwrap().clone();
    assert_eq!(calls[0].1, None);
    assert_eq!(calls[1].1.as_deref(), Some("sess-1"));
    // /new resets, /model validates
    assert_eq!(ctx.handle(inc("7", true, false, "/new")).await, channels::Reply::Text("Started a new session.".into()));
    ctx.handle(inc("7", true, false, "next")).await;
    assert_eq!(runner.calls.lock().unwrap().last().unwrap().1, None);
    let channels::Reply::Text(m) = ctx.handle(inc("7", true, false, "/model groq/llama")).await else { panic!() };
    assert!(m.contains("groq/llama"));
    let channels::Reply::Text(m) = ctx.handle(inc("7", true, false, "/model nonsense")).await else { panic!() };
    assert!(m.contains("provider/model"));
    // deleting cleans up
    gw.delete_channel("tg").await.unwrap();
    assert!(gw.list_channels().await.is_empty());
    assert!(gw.secrets.get("channel:tg", "token").await.is_none());
    gw.shutdown().await;
}

#[tokio::test]
async fn automations_run_now_silent_and_one_shot() {
    let (gw, _, store, runner) = mk(vec![]);
    gw.init().await.unwrap();
    // heartbeat seeded (disabled)
    let list = gw.list_automations().await;
    let hb = list.iter().find(|a| a.name == "Proactive check").unwrap();
    assert!(!hb.enabled);
    assert!(matches!(hb.schedule, Schedule::Every { minutes: 60 }));
    assert!(store.kv.lock().unwrap().contains_key("gateway/automations/heartbeat"));

    *runner.reply.lock().unwrap() = Some("NO_REPLY".into());
    let a = gw
        .save_automation(Automation {
            id: String::new(),
            name: "one shot".into(),
            enabled: true,
            schedule: Schedule::At { at_ms: now_ms() + 3_600_000 },
            prompt: "check {{now}}".into(),
            agent_profile_id: None,
            target: None,
            cwd: None,
            delivery: Delivery::Notification,
            active_hours: Some("00:00-23:59".into()),
            allow_silent: true,
            last_run_at: None,
            next_run_at: None,
            last_result: None,
            permissions: None,
            webhook_secret: None,
        })
        .await
        .unwrap();
    assert!(!a.id.is_empty());
    assert!(a.next_run_at.is_some());
    let sid = gw.run_automation_now(&a.id).await.unwrap();
    assert_eq!(sid, "sess-1");
    let after = gw.list_automations().await.into_iter().find(|x| x.id == a.id).unwrap();
    assert_eq!(after.last_result.as_deref(), Some("NO_REPLY"));
    // "Run now" before the planned time does not use up the one-shot: it still runs at its time
    assert!(after.enabled);
    assert_eq!(after.next_run_at, a.next_run_at);
    let saved: Automation = serde_json::from_value(store.kv.lock().unwrap()[&format!("gateway/automations/{}", a.id)].clone()).unwrap();
    assert!(saved.enabled && saved.next_run_at == a.next_run_at, "a restart keeps it armed too");
    // a manual run after the planned time counts as its run
    let late = gw.save_automation(Automation { schedule: Schedule::At { at_ms: now_ms() - 1_000 }, ..after.clone() }).await.unwrap();
    gw.run_automation_now(&late.id).await.unwrap();
    let after = gw.get_automation(&a.id).unwrap();
    assert!(!after.enabled);
    assert_eq!(after.next_run_at, None);
    assert!(!runner.calls.lock().unwrap()[0].0.contains("{{now}}"));

    assert!(gw
        .save_automation(Automation { schedule: Schedule::Cron { expr: "bad".into() }, ..after.clone() })
        .await
        .is_err());
    gw.delete_automation(&a.id).await.unwrap();
    assert!(gw.list_automations().await.iter().all(|x| x.id != a.id));
    gw.shutdown().await;
}

#[tokio::test]
async fn scheduler_fires_due_automation() {
    let (gw, _, _, runner) = mk(vec![]);
    gw.init().await.unwrap();
    let a = gw
        .save_automation(Automation {
            id: "due".into(),
            name: "soon".into(),
            enabled: true,
            schedule: Schedule::At { at_ms: now_ms() + 300 },
            prompt: "go".into(),
            agent_profile_id: None,
            target: None,
            cwd: None,
            delivery: Delivery::Session { session_id: None },
            active_hours: None,
            allow_silent: false,
            last_run_at: None,
            next_run_at: None,
            last_result: None,
            permissions: None,
            webhook_secret: None,
        })
        .await
        .unwrap();
    assert!(a.next_run_at.is_some());
    for _ in 0..40 {
        if !runner.calls.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(runner.calls.lock().unwrap().len(), 1);
    // the scheduled run uses the one-shot up
    for _ in 0..40 {
        if gw.get_automation("due").is_some_and(|a| !a.enabled) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let a = gw.get_automation("due").unwrap();
    assert!(!a.enabled && a.next_run_at.is_none());
    gw.shutdown().await;
}

fn tg_cfg() -> ChannelConfig {
    ChannelConfig {
        id: "tg2".into(),
        kind: ChannelKind::Telegram,
        name: "tg2".into(),
        enabled: false,
        agent_profile_id: None,
        target: None,
        allow_from: vec![],
        require_mention: true,
        settings: Default::default(),
    }
}

/// Finding 18: pairing codes expire after 10 minutes and cannot be approved afterwards.
#[tokio::test]
async fn pairing_codes_expire() {
    let (gw, _, _, _) = mk(vec![]);
    gw.save_channel(tg_cfg(), Some("1:a".into())).await.unwrap();
    let ctx = gw.channels.lock().unwrap().get("tg2").cloned().unwrap();
    let t0 = std::time::Instant::now();
    let code = ctx.pairing_for_at("7", t0).expect("code");
    // still valid just before the TTL
    assert_eq!(ctx.pairing_for_at("7", t0 + std::time::Duration::from_secs(599)).as_deref(), Some(code.as_str()));
    // expired after it: a fresh request gets a new request (old one dropped)
    ctx.prune_pending_at(t0 + std::time::Duration::from_secs(601));
    assert!(ctx.pending_len() == 0);
    assert!(gw.approve_pairing("tg2", &code).await.is_err());
    gw.shutdown().await;
}

/// Finding 18: a flood of new senders never evicts pending (possibly legitimate) requests, and bursts are rate limited.
#[tokio::test]
async fn pairing_flood_does_not_evict_pending_requests() {
    let (gw, _, _, _) = mk(vec![]);
    gw.save_channel(tg_cfg(), Some("1:a".into())).await.unwrap();
    let ctx = gw.channels.lock().unwrap().get("tg2").cloned().unwrap();
    let t0 = std::time::Instant::now();
    let legit = ctx.pairing_for_at("legit", t0).expect("code");
    // burst: more than 5 new senders within one minute are refused
    let mut accepted = 1;
    for i in 0..20 {
        if ctx.pairing_for_at(&format!("spam{i}"), t0).is_some() {
            accepted += 1;
        }
    }
    assert_eq!(accepted, 5, "at most 5 new pairing requests per minute");
    // slow flood: one new sender every 13 s until the cap is hit; the first request must survive
    for i in 0..40 {
        let _ = ctx.pairing_for_at(&format!("slow{i}"), t0 + std::time::Duration::from_secs(13 * (i + 1)));
    }
    assert!(ctx.pending_len() <= 20, "pending requests are capped");
    assert_eq!(ctx.code_of("legit").as_deref(), Some(legit.as_str()), "pending legit request was evicted");
    assert!(ctx.pairing_for_at("one-too-many", t0 + std::time::Duration::from_secs(13 * 50)).is_none() || ctx.pending_len() <= 20);
    gw.shutdown().await;
}

/// Finding 11: an automation's permission profile reaches the runner; none given = restricted default (None).
#[tokio::test]
async fn automation_permissions_are_forwarded_to_runner() {
    let (gw, _, _, runner) = mk(vec![]);
    let mk_auto = |id: &str, perms: Option<AutoApprove>| Automation {
        id: id.into(),
        name: id.into(),
        enabled: true,
        schedule: Schedule::At { at_ms: now_ms() + 3_600_000 },
        prompt: "go".into(),
        agent_profile_id: None,
        target: None,
        cwd: None,
        delivery: Delivery::Notification,
        active_hours: None,
        allow_silent: true,
        last_run_at: None,
        next_run_at: None,
        last_result: None,
        permissions: perms,
        webhook_secret: None,
    };
    gw.save_automation(mk_auto("p0", None)).await.unwrap();
    let opted = AutoApprove { network: true, yolo: true, ..AutoApprove::default() };
    gw.save_automation(mk_auto("p1", Some(opted.clone()))).await.unwrap();
    gw.run_automation_now("p0").await.unwrap();
    gw.run_automation_now("p1").await.unwrap();
    let pol = runner.policies.lock().unwrap().clone();
    assert_eq!(pol[0], None);
    assert_eq!(pol[1], Some(opted));
    gw.shutdown().await;
}

#[tokio::test]
async fn api_keys_live_in_the_secret_store_not_in_the_saved_config() {
    let router = FakeRouter::new(script());
    let store = Arc::new(MemStore::default());
    let secrets = Arc::new(MemSecrets::default());
    let runner = Arc::new(EchoRunner::default());
    let gw = Gateway::new(router.clone(), store.clone(), secrets.clone(), EventSink::noop(), runner.clone());
    let cfg = GatewayConfig { enabled: false, host: "127.0.0.1".into(), port: 0, api_keys: vec!["pm-fake-key-1".into(), "pm-fake-key-2".into()], mcp_server: false };
    gw.start(cfg, None).await.unwrap();
    let row = store.kv_get("gateway/config").await.unwrap().unwrap().to_string();
    assert!(!row.contains("pm-fake-key"), "{row}");
    assert!(secrets.get("gateway", "api-keys").await.unwrap().contains("pm-fake-key-1"));

    // a restart sees the same keys
    let gw2 = Gateway::new(router.clone(), store.clone(), secrets.clone(), EventSink::noop(), runner.clone());
    gw2.init().await.unwrap();
    assert_eq!(gw2.cfg.read().await.api_keys, vec!["pm-fake-key-1".to_string(), "pm-fake-key-2".to_string()]);

    // an older config row with plaintext keys is migrated on load
    let store3 = Arc::new(MemStore::default());
    store3.kv_set("gateway/config", &json!({"enabled": false, "host": "127.0.0.1", "port": 4141, "apiKeys": ["pm-old-key"], "mcpServer": false})).await.unwrap();
    let secrets3 = Arc::new(MemSecrets::default());
    let gw3 = Gateway::new(router.clone(), store3.clone(), secrets3.clone(), EventSink::noop(), runner.clone());
    gw3.init().await.unwrap();
    assert_eq!(gw3.cfg.read().await.api_keys, vec!["pm-old-key".to_string()]);
    assert!(!store3.kv_get("gateway/config").await.unwrap().unwrap().to_string().contains("pm-old-key"));
    assert!(secrets3.get("gateway", "api-keys").await.unwrap().contains("pm-old-key"));

    // clearing the keys removes the secret
    gw3.start(GatewayConfig { enabled: false, host: "127.0.0.1".into(), port: 0, api_keys: vec![], mcp_server: false }, None).await.unwrap();
    assert!(secrets3.get("gateway", "api-keys").await.is_none());
}

/// Channels screen helpers: pairing details, reject, masked secret hints and a real (local mock) connection test.
#[tokio::test]
async fn channel_admin_reject_hints_and_test() {
    use axum::routing::post;
    let app = axum::Router::new()
        .route("/bot123:abcdWXYZ/getMe", post(|| async { axum::Json(json!({"ok": true, "result": {"username": "pm_bot"}})) }))
        .route("/bot999:bad0/getMe", post(|| async { axum::Json(json!({"ok": false, "description": "Unauthorized"})) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let (gw, _, _, _) = mk(vec![]);
    let mut cfg = tg_cfg();
    cfg.id = "adm".into();
    cfg.settings.insert("api_base".into(), base.clone());
    gw.save_channel(cfg.clone(), Some("123:abcdWXYZ".into())).await.unwrap();
    // hints expose only the last four characters
    let (t, a) = gw.channel_secret_hints("adm").await;
    assert_eq!(t.as_deref(), Some("WXYZ"));
    assert_eq!(a, None);
    // real call against the mock platform
    let r = gw.test_channel("adm").await.unwrap();
    assert!(r.ok, "{}", r.detail);
    assert_eq!(r.identity.as_deref(), Some("@pm_bot"));
    assert!(!r.detail.contains("abcd"));
    // a rejected token reports the platform error, never the token
    gw.save_channel(cfg.clone(), Some("999:bad0".into())).await.unwrap();
    let r = gw.test_channel("adm").await.unwrap();
    assert!(!r.ok);
    assert!(r.detail.contains("Unauthorized") && !r.detail.contains("999:bad0"), "{}", r.detail);
    // pairing: details carry creation + expiry, reject drops without allowing
    let ctx = gw.channels.lock().unwrap().get("adm").cloned().unwrap();
    let code = ctx.pairing_for("77").unwrap();
    let d = gw.pairing_details("adm");
    assert_eq!(d.len(), 1);
    assert_eq!((d[0].sender.as_str(), d[0].code.as_str()), ("77", code.as_str()));
    assert!(d[0].expires_at > d[0].created_at && d[0].expires_at - d[0].created_at <= 600_000 + 50);
    assert!(gw.reject_pairing("adm", "nope").await.is_err());
    gw.reject_pairing("adm", &code).await.unwrap();
    let st = gw.list_channels().await;
    assert!(st[0].pending_pairings.is_empty() && st[0].config.allow_from.is_empty());
    assert!(gw.test_channel("missing").await.is_err());
    gw.shutdown().await;
}

#[tokio::test]
async fn automation_ids_with_slash_are_refused_and_deleted_runs_leave_no_history() {
    let (gw, _, _, _) = mk(vec![]);
    gw.init().await.unwrap();
    let mk_auto = |id: &str| Automation {
        id: id.into(),
        name: "a".into(),
        enabled: false,
        schedule: Schedule::Every { minutes: 5 },
        prompt: "p".into(),
        agent_profile_id: None,
        target: None,
        cwd: None,
        delivery: Delivery::None,
        active_hours: None,
        allow_silent: false,
        last_run_at: None,
        next_run_at: None,
        last_result: None,
        permissions: None,
        webhook_secret: None,
    };
    assert!(gw.save_automation(mk_auto("foo/bar")).await.is_err());
    let a = gw.save_automation(mk_auto("foo")).await.unwrap();
    gw.run_automation_now(&a.id).await.unwrap();
    assert_eq!(gw.list_automation_runs(Some("foo")).await.len(), 1);
    gw.delete_automation("foo").await.unwrap();
    assert!(gw.list_automation_runs(Some("foo")).await.is_empty());
    gw.shutdown().await;
}

async fn wait_until(mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if f() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    false
}

/// Deleting an automation while it runs: the finishing run must not save the row (or a history row) back.
#[tokio::test]
async fn automation_deleted_while_running_stays_deleted() {
    let (gw, _, store, runner) = mk(vec![]);
    gw.init().await.unwrap();
    let a = gw
        .save_automation(Automation {
            id: "slow".into(),
            name: "slow".into(),
            enabled: false,
            schedule: Schedule::Every { minutes: 5 },
            prompt: "p".into(),
            agent_profile_id: None,
            target: None,
            cwd: None,
            delivery: Delivery::None,
            active_hours: None,
            allow_silent: false,
            last_run_at: None,
            next_run_at: None,
            last_result: None,
            permissions: None,
            webhook_secret: None,
        })
        .await
        .unwrap();
    let hold = runner.hold.clone().write_owned().await;
    gw.start_automation_now(&a.id).unwrap();
    assert!(wait_until(|| !runner.calls.lock().unwrap().is_empty()).await);
    assert!(gw.running_automations().contains_key("slow"));
    gw.delete_automation("slow").await.unwrap();
    drop(hold);
    assert!(wait_until(|| !gw.running_automations().contains_key("slow")).await);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    {
        let kv = store.kv.lock().unwrap();
        assert!(!kv.contains_key("gateway/automations/slow"), "deleted automation came back");
        assert!(!kv.keys().any(|k| k.starts_with("gateway/automation_runs/slow/")));
    }
    assert!(gw.get_automation("slow").is_none());
    gw.shutdown().await;
}

/// A webhook run that is already in progress answers 409, not 500.
#[tokio::test]
async fn webhook_automation_already_running_is_a_conflict() {
    let (gw, _, _, runner) = mk(vec![]);
    gw.init().await.unwrap();
    let a = gw
        .save_automation(Automation {
            id: "h".into(),
            name: "h".into(),
            enabled: true,
            schedule: Schedule::Webhook,
            prompt: "{{payload}}".into(),
            agent_profile_id: None,
            target: None,
            cwd: None,
            delivery: Delivery::None,
            active_hours: None,
            allow_silent: false,
            last_run_at: None,
            next_run_at: None,
            last_result: None,
            permissions: None,
            webhook_secret: None,
        })
        .await
        .unwrap();
    let secret = a.webhook_secret.clone().unwrap();
    let base = serve(&gw, vec![]).await;
    let hold = runner.hold.clone().write_owned().await;
    let c = reqwest::Client::new();
    assert_eq!(c.post(format!("{base}/hooks/h")).header("x-polymind-hook-secret", &secret).body("1").send().await.unwrap().status(), 202);
    assert!(wait_until(|| gw.running_automations().contains_key("h")).await);
    let st = c.post(format!("{base}/hooks/h?wait=1")).header("x-polymind-hook-secret", &secret).body("2").send().await.unwrap().status();
    assert_eq!(st, 409);
    drop(hold);
    assert!(wait_until(|| !gw.running_automations().contains_key("h")).await);
    gw.shutdown().await;
}

/// A channel deleted while the agent answers does not get its session row back.
#[tokio::test]
async fn channel_deleted_while_running_leaves_no_session() {
    let (gw, _, store, runner) = mk(vec![]);
    let ch = gw
        .save_channel(
            ChannelConfig {
                id: "w".into(),
                kind: ChannelKind::Webhook,
                name: "w".into(),
                enabled: true,
                agent_profile_id: None,
                target: None,
                allow_from: vec![],
                require_mention: false,
                settings: Default::default(),
            },
            None,
        )
        .await
        .unwrap();
    let secret = ch.config.settings.get("generated_secret").cloned().unwrap();
    let base = serve(&gw, vec![]).await;
    let hold = runner.hold.clone().write_owned().await;
    let req = tokio::spawn(async move {
        reqwest::Client::new().post(format!("{base}/channels/webhook/w")).header("x-polymind-hook-secret", &secret).json(&json!({"text": "hi", "chat": "c1"})).send().await.unwrap().status()
    });
    assert!(wait_until(|| !runner.calls.lock().unwrap().is_empty()).await);
    gw.delete_channel("w").await.unwrap();
    drop(hold);
    assert_eq!(req.await.unwrap(), 200);
    assert!(!store.kv.lock().unwrap().keys().any(|k| k.starts_with("gateway/channel_sessions/w/")));
    gw.shutdown().await;
}

/// Telegram polling resumes after the last update it took (across reconnects, channel edits and restarts), and
/// ignores a saved offset that belongs to another bot token.
#[tokio::test]
async fn telegram_offset_is_kept_across_restarts() {
    use axum::extract::{Path, State};
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeTg {
        offsets: Mutex<Vec<i64>>,
        sent: Mutex<Vec<Value>>,
    }
    async fn handler(State(s): State<Arc<FakeTg>>, Path((_bot, method)): Path<(String, String)>, axum::Json(body): axum::Json<Value>) -> axum::Json<Value> {
        match method.as_str() {
            "getMe" => axum::Json(json!({"ok": true, "result": {"id": 42, "username": "pm_bot"}})),
            "getUpdates" => {
                let first = {
                    let mut o = s.offsets.lock().unwrap();
                    o.push(body["offset"].as_i64().unwrap_or(-1));
                    o.len() == 1
                };
                if first {
                    axum::Json(json!({"ok": true, "result": [{"update_id": 20, "message": {"message_id": 1, "chat": {"id": 7, "type": "private"}, "from": {"id": 7, "username": "u"}, "text": "hi"}}]}))
                } else {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    axum::Json(json!({"ok": true, "result": []}))
                }
            }
            _ => {
                s.sent.lock().unwrap().push(body);
                axum::Json(json!({"ok": true, "result": {}}))
            }
        }
    }
    let fake = Arc::new(FakeTg::default());
    let app = axum::Router::new().route("/{bot}/{method}", axum::routing::post(handler)).with_state(fake.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

    let (gw, _, store, runner) = mk(vec![]);
    // an offset saved for another bot must not be used (update ids are per bot)
    store.kv.lock().unwrap().insert("gateway/channel_state/tg/telegram_offset".into(), json!({"botId": 99, "offset": 500}));
    let mut cfg = ChannelConfig {
        id: "tg".into(),
        kind: ChannelKind::Telegram,
        name: "tg".into(),
        enabled: true,
        agent_profile_id: None,
        target: None,
        allow_from: vec!["7".into()],
        require_mention: false,
        settings: Default::default(),
    };
    cfg.settings.insert("api_base".into(), format!("http://{addr}"));
    gw.save_channel(cfg.clone(), Some("123:fake".into())).await.unwrap();
    assert!(wait_until(|| fake.offsets.lock().unwrap().len() >= 2).await);
    assert_eq!(fake.offsets.lock().unwrap()[..2], [0, 21]);
    assert!(wait_until(|| !fake.sent.lock().unwrap().is_empty()).await);
    assert_eq!(store.kv.lock().unwrap()["gateway/channel_state/tg/telegram_offset"], json!({"botId": 42, "offset": 21}));

    // editing the channel restarts polling: it resumes at 21, so update 20 is not answered twice
    gw.save_channel(cfg.clone(), None).await.unwrap();
    let n = fake.offsets.lock().unwrap().len();
    assert!(wait_until(|| fake.offsets.lock().unwrap().len() > n + 1).await);
    assert!(fake.offsets.lock().unwrap()[2..].iter().all(|o| *o == 21), "{:?}", fake.offsets.lock().unwrap());
    assert_eq!(runner.calls.lock().unwrap().iter().filter(|c| c.0 == "hi").count(), 1);

    gw.delete_channel("tg").await.unwrap();
    assert!(!store.kv.lock().unwrap().keys().any(|k| k.starts_with("gateway/channel_state/tg/")));
    gw.shutdown().await;
}
