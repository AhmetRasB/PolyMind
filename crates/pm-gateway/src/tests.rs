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
    gw.shutdown().await;
}

#[tokio::test]
async fn webhook_channel_and_automation_hook() {
    let (gw, _, _, runner) = mk(script());
    gw.save_channel(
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
        })
        .await
        .unwrap();
    assert_eq!(a.next_run_at, None);
    let base = serve(&gw, vec![]).await;
    let c = reqwest::Client::new();
    let v: Value = c.post(format!("{base}/channels/webhook/wh")).json(&json!({"text":"ping"})).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["reply"], "echo: ping");
    let v: Value = c.post(format!("{base}/hooks/a1?wait=1")).json(&json!({"x":1})).send().await.unwrap().json().await.unwrap();
    assert_eq!(v["ok"], true);
    let calls = runner.calls.lock().unwrap().clone();
    assert!(calls.last().unwrap().0.contains("\"x\": 1"));
    assert_eq!(c.post(format!("{base}/hooks/nope")).send().await.unwrap().status(), 404);
    // session id persisted into the delivery
    let a = gw.list_automations().await.into_iter().find(|a| a.id == "a1").unwrap();
    assert!(matches!(a.delivery, Delivery::Session { session_id: Some(_) }));
    gw.shutdown().await;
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
        sender_name: None,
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
        })
        .await
        .unwrap();
    assert!(!a.id.is_empty());
    assert!(a.next_run_at.is_some());
    let sid = gw.run_automation_now(&a.id).await.unwrap();
    assert_eq!(sid, "sess-1");
    let after = gw.list_automations().await.into_iter().find(|x| x.id == a.id).unwrap();
    assert_eq!(after.last_result.as_deref(), Some("NO_REPLY"));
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
    gw.shutdown().await;
}
