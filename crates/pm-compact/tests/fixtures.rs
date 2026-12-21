//! Deterministic generators for realistic tool outputs (no network, no files).
#![allow(dead_code)]

pub fn cargo_build_log() -> String {
    let crates = ["proc-macro2", "unicode-ident", "quote", "syn", "serde", "serde_derive", "tokio", "bytes", "mio", "socket2", "regex-syntax", "regex-automata", "regex", "hyper", "tower", "axum", "reqwest", "rustls", "ring", "webpki"];
    let mut s = String::from("    Updating crates.io index\n     Locking 212 packages to latest compatible versions\n");
    for round in 0..9 {
        for (i, c) in crates.iter().enumerate() {
            s.push_str(&format!("   Compiling {c} v{}.{}.{}\n", 1 + round % 3, i, round));
        }
    }
    s.push_str("warning: unused variable: `count`\n  --> crates/pm-engine/src/agentloop.rs:412:13\n   |\n412 |         let count = items.len();\n   |             ^^^^^ help: if this is intentional, prefix it with an underscore: `_count`\n   |\n   = note: `#[warn(unused_variables)]` on by default\n\n");
    s.push_str("error[E0308]: mismatched types\n  --> crates/pm-router/src/lib.rs:88:24\n   |\n88 |     let n: usize = total_ms;\n   |            -----   ^^^^^^^^ expected `usize`, found `u64`\n   |            |\n   |            expected due to this\n\n");
    s.push_str("error: could not compile `pm-router` (lib) due to 1 previous error\n");
    for c in crates.iter().take(6) {
        s.push_str(&format!("   Compiling {c}-extra v0.1.0\n"));
    }
    s.push_str("warning: build failed, waiting for other jobs to finish...\n");
    s
}

pub fn npm_install_log() -> String {
    let mut s = String::new();
    for i in 0..40 {
        s.push_str(&format!("npm warn deprecated inflight@1.0.{i}: This module is not supported, and leaks memory. Do not use it.\n"));
    }
    for i in 0..320 {
        s.push_str(&format!("npm http fetch GET 200 https://registry.npmjs.org/package-{i} {}ms (cache miss)\n", 30 + i % 90));
    }
    s.push_str("\nadded 812 packages, and audited 813 packages in 41s\n\n142 packages are looking for funding\n  run `npm fund` for details\n\n3 high severity vulnerabilities\n\nTo address all issues, run:\n  npm audit fix\n");
    s
}

pub fn cargo_test_log() -> String {
    let mut s = String::from("running 520 tests\n");
    for i in 0..520 {
        if i == 211 {
            s.push_str("test router::tests::falls_back_on_quota ... FAILED\n");
        } else {
            s.push_str(&format!("test engine::tests::case_{i:03}_handles_input ... ok\n"));
        }
    }
    s.push_str("\nfailures:\n\n---- router::tests::falls_back_on_quota stdout ----\nthread 'router::tests::falls_back_on_quota' panicked at crates/pm-router/src/lib.rs:310:9:\nassertion `left == right` failed\n  left: 2\n right: 3\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\nfailures:\n    router::tests::falls_back_on_quota\n\ntest result: FAILED. 519 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.82s\n");
    s
}

pub fn ansi_progress_log() -> String {
    let mut s = String::new();
    for i in 0..30 {
        s.push_str(&format!("\u{1b}[2K\rDownloading model shard {i}/30 \u{1b}[36m[{}{}]\u{1b}[0m {}%", "#".repeat(i), ".".repeat(30 - i), i * 100 / 30));
    }
    s.push('\n');
    for i in 0..120 {
        s.push_str(&format!("\u{1b}[32m  ✓\u{1b}[0m \u{1b}[90m2026-12-21T10:{:02}:{:02}Z\u{1b}[0m health check ok latency=12ms\n", i / 60, i % 60));
    }
    s.push_str("\u{1b}[31mERROR\u{1b}[0m shard 17 checksum mismatch\n");
    s
}

pub fn grep_results() -> String {
    let mut s = String::new();
    for f in 0..40 {
        for h in 0..10 {
            s.push_str(&format!("crates/pm-engine/src/module_{f:02}.rs:{}:    let result = self.provider.chat(request.clone()).await.map_err(PmError::from)?; // call {h}\n", 20 + h * 17));
        }
    }
    s
}

pub fn pretty_json_api() -> String {
    let items: Vec<serde_json::Value> = (0..250)
        .map(|i| serde_json::json!({"id": i, "login": format!("user{i}"), "url": format!("https://api.example.com/users/user{i}"), "type": "User", "site_admin": false, "score": 1.0}))
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({"total_count": 250, "incomplete_results": false, "items": items})).unwrap()
}

pub fn minified_json() -> String {
    let rows: Vec<serde_json::Value> = (0..600).map(|i| serde_json::json!({"ts": 1_700_000_000 + i, "level": if i == 420 { "error" } else { "info" }, "msg": if i == 420 { "payment gateway timeout".to_string() } else { format!("request {i} served") }, "ms": i % 97})).collect();
    serde_json::to_string(&rows).unwrap()
}

pub fn html_page() -> String {
    let mut s = String::from("<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Getting started &mdash; Example Docs</title><style>");
    s.push_str(&".btn{color:#333;padding:4px 8px;border:1px solid #ccc}\n".repeat(80));
    s.push_str("</style><script>window.dataLayer=window.dataLayer||[];");
    s.push_str(&"function track(a){dataLayer.push(a);}\n".repeat(60));
    s.push_str("</script></head><body><nav class=\"top\">");
    for i in 0..40 {
        s.push_str(&format!("<a href=\"/docs/section-{i}\" class=\"nav-link\">Section {i}</a>"));
    }
    s.push_str("</nav><main><article><h1>Getting started</h1><p>Install the CLI with <code>cargo install example</code> and run <code>example init</code>.</p><h2>Configuration</h2><ul>");
    for i in 0..12 {
        s.push_str(&format!("<li><a href=\"https://example.com/docs/opt{i}\">Option {i}</a>: controls behaviour number {i}.</li>"));
    }
    s.push_str("</ul><p>That is all you need.</p></article></main><footer>");
    for i in 0..60 {
        s.push_str(&format!("<a href=\"/legal/{i}\">Legal {i}</a> "));
    }
    s.push_str("</footer></body></html>");
    s
}

pub fn rust_source_file() -> String {
    let mut s = String::new();
    for i in 0..400 {
        s.push_str(&format!("/// Handles case {i}.\npub fn handle_{i}(input: &str) -> Result<usize, String> {{\n    let trimmed = input.trim();\n    if trimmed.is_empty() {{\n        return Err(\"empty input for case {i}\".into());\n    }}\n    Ok(trimmed.len() + {i})\n}}\n\n"));
    }
    s
}

pub fn file_listing() -> String {
    let mut s = String::new();
    for i in 0..600 {
        s.push_str(&format!("apps/desktop/src/components/widgets/Widget{i:03}.tsx\n"));
    }
    for i in 0..200 {
        s.push_str(&format!("apps/desktop/src/assets/icons/icon-{i}.svg\n"));
    }
    for i in 0..30 {
        s.push_str(&format!("crates/pm-engine/src/part{i}.rs\n"));
    }
    s
}
