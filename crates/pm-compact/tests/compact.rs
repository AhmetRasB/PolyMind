mod fixtures;

use std::sync::Arc;

use pm_compact::*;
use pm_types::{AllowAll, CancellationToken, ContentPart, EventSink, Message, Role, ToolContext};
use serde_json::json;

fn free() -> CompactConfig {
    CompactConfig::free_tier()
}

fn ctx() -> ToolContext {
    ToolContext {
        session_id: "s".into(),
        run_id: "r".into(),
        call_id: "c".into(),
        cwd: std::env::temp_dir(),
        cancel: CancellationToken::new(),
        events: EventSink::noop(),
        permission: Arc::new(AllowAll),
        read_only: true,
    }
}

struct Case {
    name: &'static str,
    tool: &'static str,
    text: String,
    kind: ContentKind,
    /// maximum allowed after/before ratio in free (full) mode
    max_ratio: f64,
    must_keep: &'static [&'static str],
}

fn cases() -> Vec<Case> {
    vec![
        Case { name: "cargo build log (180 crates, 1 error)", tool: "bash", text: fixtures::cargo_build_log(), kind: ContentKind::Log, max_ratio: 0.55, must_keep: &["error[E0308]: mismatched types", "crates/pm-router/src/lib.rs:88:24", "could not compile `pm-router`"] },
        Case { name: "npm install log (360 lines)", tool: "bash", text: fixtures::npm_install_log(), kind: ContentKind::Log, max_ratio: 0.45, must_keep: &["added 812 packages", "3 high severity vulnerabilities"] },
        Case { name: "cargo test log (520 tests, 1 fail)", tool: "bash", text: fixtures::cargo_test_log(), kind: ContentKind::Log, max_ratio: 0.35, must_keep: &["falls_back_on_quota ... FAILED", "assertion `left == right` failed", "test result: FAILED. 519 passed; 1 failed"] },
        Case { name: "ANSI progress + health log", tool: "bash", text: fixtures::ansi_progress_log(), kind: ContentKind::Log, max_ratio: 0.5, must_keep: &["ERROR", "shard 17 checksum mismatch"] },
        Case { name: "grep results (400 hits, 40 files)", tool: "grep", text: fixtures::grep_results(), kind: ContentKind::SearchResults, max_ratio: 0.45, must_keep: &["crates/pm-engine/src/module_00.rs (10 hits)"] },
        Case { name: "pretty JSON API (250 items)", tool: "web_fetch", text: fixtures::pretty_json_api(), kind: ContentKind::Json, max_ratio: 0.2, must_keep: &["total_count", "items elided"] },
        Case { name: "minified JSON log (600 rows)", tool: "web_fetch", text: fixtures::minified_json(), kind: ContentKind::Json, max_ratio: 0.2, must_keep: &["payment gateway timeout"] },
        Case { name: "HTML docs page", tool: "web_fetch", text: fixtures::html_page(), kind: ContentKind::Html, max_ratio: 0.2, must_keep: &["# Getting started", "cargo install example", "Option 3 (https://example.com/docs/opt3)"] },
        Case { name: "file listing (830 paths)", tool: "glob", text: fixtures::file_listing(), kind: ContentKind::Listing, max_ratio: 0.2, must_keep: &["apps/desktop/src/components/widgets/: Widget000.tsx"] },
        Case { name: "source file read (400 fns)", tool: "read_file", text: fixtures::rust_source_file(), kind: ContentKind::Verbatim, max_ratio: 0.6, must_keep: &["pub fn handle_0(", "lines elided"] },
    ]
}

#[test]
fn savings_and_exact_recovery_on_fixtures() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    let mut rows = Vec::new();
    for case in cases() {
        let r = c.compact_text(&cfg, case.tool, &case.text);
        assert!(r.changed(), "{}: expected compaction", case.name);
        assert_eq!(r.kind, case.kind, "{}", case.name);
        let ratio = r.tokens_after as f64 / r.tokens_before as f64;
        assert!(ratio <= case.max_ratio, "{}: ratio {ratio:.2} > {}", case.name, case.max_ratio);
        for k in case.must_keep {
            assert!(r.text.contains(k), "{}: lost `{k}`\n{}", case.name, r.text);
        }
        // exact recoverability
        let id = parse_handle(r.handle.as_ref().unwrap()).unwrap();
        assert_eq!(&*c.store().get(&id).unwrap(), case.text.as_str(), "{}", case.name);
        // output is deterministic (prompt-cache friendly)
        assert_eq!(c.compact_text(&cfg, case.tool, &case.text).text, r.text, "{}", case.name);
        rows.push((case.name, r.tokens_before, r.tokens_after));
    }
    println!("\n| fixture | tokens before | tokens after | saved |\n|---|---:|---:|---:|");
    let (mut tb, mut ta) = (0, 0);
    for (n, b, a) in &rows {
        println!("| {n} | {b} | {a} | {:.0}% |", 100.0 * (*b - *a) as f64 / *b as f64);
        tb += b;
        ta += a;
    }
    println!("| **total** | {tb} | {ta} | {:.0}% |", 100.0 * (tb - ta) as f64 / tb as f64);
    assert!(ta * 4 < tb, "overall saving should exceed 75%");
}

#[test]
fn lite_mode_is_gentler_and_never_edits_files() {
    let cfg = CompactConfig::gentle();
    let c = Compactor::from_config(&cfg);
    // file reads untouched in lite
    let src = fixtures::rust_source_file();
    assert!(!c.compact_text(&cfg, "read_file", &src).changed());
    // JSON minify only, still valid and equal
    let pretty = fixtures::pretty_json_api();
    let r = c.compact_text(&cfg, "web_fetch", &pretty);
    eprintln!("lite json {} -> {}", r.tokens_before, r.tokens_after);
    assert!(r.changed());
    let a: serde_json::Value = serde_json::from_str(&pretty).unwrap();
    let b: serde_json::Value = serde_json::from_str(r.text.split("\n[compact:").next().unwrap()).unwrap();
    assert_eq!(a, b);
    // logs: no middle elision in lite, errors kept
    let log = fixtures::cargo_test_log();
    let r = c.compact_text(&cfg, "bash", &log);
    if r.changed() {
        assert!(!r.text.contains("lines elided"));
    }
    assert!(r.text.contains("falls_back_on_quota ... FAILED"));
}

#[test]
fn fail_closed_on_small_or_incompressible() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    assert!(!c.compact_text(&cfg, "bash", "ok\n").changed());
    // dense, unique prose: nothing to elide below budget
    let prose: String = (0..60).map(|i| format!("Sentence number {i} says something unique about topic {} here.\n", i * 7919 % 1013)).collect();
    let r = c.compact_text(&cfg, "bash", &prose);
    assert_eq!(r.text, prose);
    // off
    let off = CompactConfig::off();
    assert!(!c.compact_text(&off, "bash", &fixtures::cargo_test_log()).changed());
    // never touches its own recovery tool
    assert!(!c.compact_text(&cfg, RECOVER_TOOL_NAME, &fixtures::cargo_test_log()).changed());
    // already compacted outputs are not compacted twice
    let r1 = c.compact_text(&cfg, "bash", &fixtures::cargo_test_log());
    assert!(!c.compact_text(&cfg, "bash", &r1.text).changed());
}

#[tokio::test]
async fn recover_tool_full_range_grep_and_errors() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    let tool = c.recover_tool();
    assert_eq!(tool.spec().name, "recover_output");
    let log = fixtures::cargo_test_log();
    let r = c.compact_text(&cfg, "bash", &log);
    let h = r.handle.clone().unwrap();

    let full = tool.call(json!({"id": h}), &ctx()).await;
    assert!(!full.is_error);
    assert_eq!(full.content, log, "full recovery must be byte-exact");

    // range from a marker: pick the first elided range in the compact text
    let re = regex::Regex::new(r"lines (\d+)-(\d+)\)").unwrap();
    let cap = re.captures(&r.text).expect("a range marker");
    let nums: Vec<usize> = vec![cap[1].parse().unwrap(), cap[2].parse().unwrap()];
    let part = tool.call(json!({"id": h, "start": nums[0], "end": nums[1]}), &ctx()).await;
    let expect: Vec<&str> = log.split('\n').collect();
    assert_eq!(part.content, expect[nums[0] - 1..nums[1]].join("\n"));

    let g = tool.call(json!({"id": h, "grep": "FAILED", "context": 1}), &ctx()).await;
    assert!(g.content.contains("falls_back_on_quota ... FAILED"));
    assert!(g.content.lines().count() < 20);

    let bad = tool.call(json!({"id": "compact:../../x"}), &ctx()).await;
    assert!(bad.is_error);
    let gone = tool.call(json!({"id": "compact:0123456789abcdef"}), &ctx()).await;
    assert!(gone.is_error);

    let capped = tool.call(json!({"id": h, "maxChars": 1000}), &ctx()).await;
    assert!(capped.content.contains("continue with start="));
    assert!(c.report().recoveries >= 3);
}

#[test]
fn tool_output_metadata_and_report() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    let out = c.compact_tool_output(&cfg, "bash", pm_types::ToolOutput::ok(fixtures::npm_install_log()).with_meta(json!({"exitCode": 0})));
    let meta = out.metadata.unwrap();
    assert_eq!(meta["exitCode"], 0);
    assert!(meta["compact"]["handle"].as_str().unwrap().starts_with("compact:"));
    let r = c.report();
    assert_eq!(r.outputs_compacted, 1);
    assert!(r.percent_saved > 50.0);
    assert!(r.by_kind.contains_key("log"));
}

fn msg(role: Role, parts: Vec<ContentPart>) -> Message {
    Message::new(role, parts)
}

#[test]
fn history_old_outputs_shrink_recent_stay_and_repeats_fold() {
    let cfg = CompactConfig { history_keep_recent_turns: 2, ..free() };
    let c = Compactor::from_config(&cfg);
    let log = fixtures::cargo_test_log();
    let mut h = vec![msg(Role::User, vec![ContentPart::text("run tests")])];
    for i in 0..4 {
        h.push(msg(Role::Assistant, vec![ContentPart::ToolCall { id: format!("c{i}"), name: "bash".into(), arguments: json!({"command": "cargo test"}) }]));
        h.push(msg(Role::Tool, vec![ContentPart::ToolResult { call_id: format!("c{i}"), name: "bash".into(), content: log.clone(), is_error: false }]));
    }
    h.push(msg(Role::Assistant, vec![ContentPart::text("done")]));
    let before: u64 = h.iter().flat_map(|m| &m.parts).map(|p| if let ContentPart::ToolResult { content, .. } = p { estimate_tokens(content) } else { 0 }).sum();
    let out = c.prepare_history(&cfg, h.clone());
    assert_eq!(out.len(), h.len());
    let texts: Vec<&String> = out.iter().flat_map(|m| &m.parts).filter_map(|p| if let ContentPart::ToolResult { content, .. } = p { Some(content) } else { None }).collect();
    assert!(texts[0].contains("[compact:"), "oldest is compacted");
    assert!(texts[1].starts_with("[same output as tool call c0"), "repeat folds: {}", texts[1]);
    assert!(texts[3].contains("[compact:"), "recent still compacted with the normal budget");
    let after: u64 = texts.iter().map(|t| estimate_tokens(t)).sum();
    assert!(after * 2 < before, "{after} vs {before}");
    // input messages are untouched (persisted history keeps originals)
    if let ContentPart::ToolResult { content, .. } = &h[2].parts[0] {
        assert_eq!(content, &log);
    }
    // idempotent
    let again = c.prepare_history(&cfg, out.clone());
    assert_eq!(again, out);
    // off = identity
    let off = CompactConfig::off();
    assert_eq!(c.prepare_history(&off, h.clone()), h);
}

#[test]
fn terse_wiring() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    let s = c.system_with_terse(&cfg, "You are Polymind.", "bu hatayı nasıl düzeltirim?");
    let tr = pm_compact::terse_fragment(cfg.terse, pm_compact::Lang::Tr).unwrap();
    let en = pm_compact::terse_fragment(cfg.terse, pm_compact::Lang::En).unwrap();
    assert!(s.starts_with("You are Polymind.") && s.ends_with(tr));
    let s = c.system_with_terse(&cfg, "You are Polymind.", "fix the bug");
    assert!(s.ends_with(en) && !s.contains(tr));
    assert_eq!(c.system_with_terse(&CompactConfig::off(), "x", "y"), "x");
}

#[test]
fn lite_benchmark_table() {
    let cfg = CompactConfig::gentle();
    let c = Compactor::from_config(&cfg);
    println!("\n| fixture (lite) | before | after | saved |\n|---|---:|---:|---:|");
    for case in cases() {
        let r = c.compact_text(&cfg, case.tool, &case.text);
        println!("| {} | {} | {} | {:.0}% |", case.name, r.tokens_before, r.tokens_after, 100.0 * (r.tokens_before - r.tokens_after) as f64 / r.tokens_before as f64);
        if r.changed() {
            assert_eq!(&*c.store().get(r.handle.as_ref().unwrap()).unwrap(), case.text.as_str());
        }
    }
}

#[test]
fn request_history_counts_one_request_with_terse_cost() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    let h = vec![msg(Role::User, vec![ContentPart::text("hi")])];
    let _ = c.prepare_request_history(&cfg, h.clone(), Some("terse rules here"));
    let r = c.report();
    assert_eq!(r.requests, 1, "one request must be counted once");
    assert!(r.terse_prompt_tokens > 0);
    let off = CompactConfig::off();
    let _ = c.prepare_request_history(&off, h, Some("terse rules here"));
    assert_eq!(c.report().requests, 2);
}

#[tokio::test]
async fn recover_grep_truncation_resumes_after_last_shown_line() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    let tool = c.recover_tool();
    let log = fixtures::cargo_test_log();
    let r = c.compact_text(&cfg, "bash", &log);
    let h = r.handle.unwrap();
    let g = tool.call(json!({"id": h, "grep": "test ", "maxChars": 1000}), &ctx()).await;
    let re = regex::Regex::new(r"continue with start=(\d+) and the same grep").unwrap();
    let next: usize = re.captures(&g.content).expect(&g.content)[1].parse().unwrap();
    let last_shown: usize = g.content.lines().rev().find_map(|l| l.split_once(": ").and_then(|(n, _)| n.parse().ok())).unwrap();
    assert_eq!(next, last_shown + 1);
    let more = tool.call(json!({"id": h, "grep": "test ", "start": next, "maxChars": 1000}), &ctx()).await;
    let first_more: usize = more.content.lines().find_map(|l| l.split_once(": ").and_then(|(n, _)| n.parse().ok())).unwrap();
    assert!(first_more >= next);
}

#[test]
fn html_markers_do_not_cite_wrong_line_numbers() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    let r = c.compact_text(&cfg, "web_fetch", &fixtures::html_page());
    assert!(r.changed());
    assert!(!r.text.contains("original lines"), "{}", r.text);
}

#[tokio::test]
async fn huge_lite_file_read_keeps_footer_and_exact_cut_range() {
    // lite never edits file contents, but a file over the engine's clip limit would lose its end with no
    // handle: it is cut here instead, naming the exact original lines left out
    let cfg = CompactConfig::gentle();
    let c = Compactor::from_config(&cfg);
    let src: String = (0..6000).map(|i| format!("    let value_{i} = compute(\"ğüş\", {i}); // satır {i}\r\n")).collect();
    assert!(src.len() > MAX_BODY_BYTES);
    let r = c.compact_text(&cfg, "read_file", &src);
    assert!(r.changed());
    assert!(r.text.len() < 100_000, "{}", r.text.len());
    let footer = r.text.lines().last().unwrap();
    assert!(footer.starts_with(FOOTER_PREFIX), "{footer}");
    let re = regex::Regex::new(r"original lines (\d+)-(\d+) not shown").unwrap();
    let cap = re.captures(&r.text).expect("exact cut note");
    let (a, b): (usize, usize) = (cap[1].parse().unwrap(), cap[2].parse().unwrap());
    let orig: Vec<&str> = src.split('\n').collect();
    // the lines around the note are verbatim original lines a-1 and b+1
    let body: Vec<&str> = r.text.split('\n').collect();
    let note_at = body.iter().position(|l| l.starts_with("… original lines")).unwrap();
    assert_eq!(body[note_at - 1], orig[a - 2]);
    assert_eq!(body[note_at + 1], orig[b]);
    let tool = c.recover_tool();
    let part = tool.call(json!({"id": r.handle.clone().unwrap(), "start": a, "end": b, "maxChars": 1_000_000}), &ctx()).await;
    assert_eq!(part.content, orig[a - 1..b].join("\n"));
    // small files in lite mode stay untouched
    let small: String = src.split_inclusive('\n').take(300).collect();
    assert!(!c.compact_text(&cfg, "read_file", &small).changed());
}

#[test]
fn huge_lite_log_keeps_head_tail_and_handle() {
    let cfg = CompactConfig::gentle();
    let c = Compactor::from_config(&cfg);
    let mut log = String::from("BUILD START\n");
    for i in 0..5000 {
        log.push_str(&format!("step {i}: compiled module_{i} in {}ms\n", i % 97));
    }
    log.push_str("error: linking failed at the very end\n");
    let r = c.compact_text(&cfg, "bash", &log);
    assert!(r.changed());
    assert!(r.text.len() < 100_000);
    assert!(r.text.starts_with("BUILD START"));
    assert!(r.text.contains("linking failed at the very end"), "the tail with the final error survives");
    assert!(r.text.contains("bytes not shown here"));
    assert!(r.text.lines().last().unwrap().starts_with(FOOTER_PREFIX));
    assert_eq!(&*c.store().get(r.handle.as_ref().unwrap()).unwrap(), log.as_str());
}

#[tokio::test]
async fn history_re_derives_old_outputs_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = CompactConfig { history_keep_recent_turns: 1, persist_dir: Some(dir.path().to_string_lossy().into_owned()), ..free() };
    let log = fixtures::cargo_test_log();
    // first run: the output is compacted at creation time and that text is what the session keeps
    let c1 = Compactor::from_config(&cfg);
    let first = c1.compact_text(&cfg, "bash", &log);
    let id = first.handle.clone().unwrap();
    let file = dir.path().join(format!("{}.txt", parse_handle(&id).unwrap()));
    for _ in 0..100 {
        if file.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(file.exists());
    // restart: a new compactor with an empty memory store
    let c2 = Compactor::from_config(&cfg);
    assert!(c2.store().get(&id).is_none());
    let h = vec![
        msg(Role::User, vec![ContentPart::text("run tests")]),
        msg(Role::Assistant, vec![ContentPart::ToolCall { id: "c0".into(), name: "bash".into(), arguments: json!({}) }]),
        msg(Role::Tool, vec![ContentPart::ToolResult { call_id: "c0".into(), name: "bash".into(), content: first.text.clone(), is_error: false }]),
        msg(Role::Assistant, vec![ContentPart::text("x")]),
        msg(Role::User, vec![ContentPart::text("more")]),
        msg(Role::Assistant, vec![ContentPart::text("y")]),
    ];
    let out = c2.prepare_history(&cfg, h);
    let ContentPart::ToolResult { content, .. } = &out[2].parts[0] else { panic!() };
    assert!(estimate_tokens(content) < first.tokens_after, "old output shrank to the history budget after a restart");
    assert!(content.contains(&id), "same handle: {content}");
    assert!(c2.store().get(&id).is_some(), "the disk hit is cached in memory");
}

#[test]
fn terse_only_config_still_counts_requests() {
    let cfg = CompactConfig { tool_compaction: ToolCompaction::Off, history_compaction: false, ..free() };
    let c = Compactor::from_config(&cfg);
    let h = vec![msg(Role::User, vec![ContentPart::text("hi")])];
    let _ = c.prepare_request_history(&cfg, h.clone(), None);
    let _ = c.prepare_history(&cfg, h);
    assert_eq!(c.report().requests, 2);
}

#[tokio::test]
async fn recover_names_a_single_line_longer_than_max_chars() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    let tool = c.recover_tool();
    let id = handle_for(&c.store().put(&format!("short\n{}\nend", "ç".repeat(5000))));
    let out = tool.call(json!({"id": id, "start": 2, "maxChars": 1000}), &ctx()).await;
    assert!(out.content.contains("line 2 is longer than that"), "{}", out.content);
    assert!(out.content.contains("continue with start=3"));
}

#[test]
fn timestamped_logs_still_surface_real_errors() {
    let cfg = free();
    let c = Compactor::from_config(&cfg);
    let mut log = String::new();
    for i in 0..1500 {
        log.push_str(&format!("2026-12-22 10:{:02}:{:02} INFO request {i} served in 3ms\n", (i / 60) % 60, i % 60));
        if i == 700 {
            log.push_str("2026-12-22 10:11:40 ERROR database connection refused (db1)\n");
        }
    }
    let r = c.compact_text(&cfg, "bash", &log);
    assert!(r.changed());
    assert!(r.text.contains("database connection refused"), "the one error must survive the budget");
    assert!(r.tokens_after < 3000, "{}", r.tokens_after);
}
