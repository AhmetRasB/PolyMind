# PolyMind master roadmap

This file is the plan that AI coding agents and people work from, up to 1.0. The roadmap as it stood on 2026-12-22
is kept verbatim in [ROADMAP_HISTORY.md](ROADMAP_HISTORY.md) and is no longer updated.

Written 2026-12-23 from: the old roadmap, `docs/REMOTE_ACCESS.md`, `docs/RELEASING.md`, `docs/reviews/`, `README.md`,
the four research files in `docs/research/`, and 60 QA reports (kept outside the repository; they are cited below by
file name only).

## How to use this file

1. Read [AGENTS.md](../AGENTS.md) and [docs/AGENT_RULES.md](AGENT_RULES.md) first.
2. Pick the **lowest-numbered unchecked task whose dependencies are all checked**. Work through the stages in order.
   You may take a task from a later stage only when every unchecked task before it is blocked (on the owner or on a
   dependency) or already taken by someone else.
3. Do one task per session. If it turns out bigger than its size, split it here into new tasks (next free number with
   a letter suffix, for example `S2-14a`, `S2-14b`) and do the first part.
4. Tick a task (`- [x]`) only with evidence: the command you ran and its result (for example
   `cargo test -p pm-router` -> `test result: ok. 212 passed`), or the exact manual check and what you saw. The
   evidence goes in the commit message, in this form:
   ```
   <short summary>

   Roadmap: S1-04
   Evidence: cargo test -p pm-router routing::tests::quota -> ok (3 passed)
   ```
   If your session may not commit, put the same lines in your final report so the committer can copy them.
5. If you find a new defect, add it as a task at the end of the right stage with a `source:` (the report or file where
   it came from, or `found during S1-04`). Do not renumber existing tasks.
6. Tasks that need the owner are not agent tasks. They are listed under "Blocked on the owner". A task that depends
   on one (for example `depends on: O-03`) stays unchecked until the owner has done it.
7. Update the status table below when you tick the last open task of a stage or when the exit check passes.

Task line format:
`- [ ] S1-03 <imperative title> — <files/area>; depends on: <ids or —>; done when: <checkable acceptance>; size: S/M/L; source: <file>`

Sizes: S = a short agent session, M = a full session, L = should be split before starting.

## Definition of done

- **Team-ready (end of S4).** A teammate installs a signed and notarised build on macOS (Windows and Linux installers
  checked at least once), finishes onboarding without help, and gets truthful answers: a model marked free really
  works for free, failures and fallbacks are visible, and nothing in the Turkish UI is raw English. The QA areas of S2
  have no open High items.
- **1.0 (end of S8).** Team-ready, plus: the core promise works on long tasks (S3), remote access phases 2 to 4 are
  done or explicitly cut by the owner (S5), parity gaps are closed or listed as "not doing" (S6), the selected
  "beyond" features ship (S7), and the hardening and full QA re-run in S8 pass. A release is published by the owner.

## Status

| Stage | Goal | Tasks | Done | Exit check |
|---|---|---|---|---|
| S0 | Stabilise the tree | 15 | 4 | not run |
| S1 | Truthful routing and provider health | 54 | 10 | not run |
| S2 | QA fix wave by area | 161 | 35 | not run |
| S3 | Core promise: free APIs that keep working | 44 | 0 | not run |
| S4 | Packaging and team hand-off | 26 | 0 | not run |
| S5 | Remote access phases 2 to 4 | 33 | 0 | not run |
| S6 | Parity gaps vs OpenRouter, Cline, OpenClaw | 42 | 0 | not run |
| S7 | Beyond: features from the research | 36 | 0 | not run |
| S8 | Hardening and 1.0 | 30 | 0 | not run |

Order note: the suggested order is kept. One change: S1 comes before the broad S2 QA wave because the real-usage
reports show that wrong routing makes almost every other QA result unreliable.

## Baseline (done before this roadmap, reported)

These are reported as done; they are not tasks. Verify a point only if your task depends on it.

- Rust core (engine, tools, router, providers, store), `pm-ui-server`, council, knowledge library, artifacts, media,
  MCP, local models, skills and plugins, token saver, and the screens on the forked OpenClaw UI.
- Tauri shell, release workflow for macOS/Windows/Linux, in-app updater with signed update bundles.
- Remote access phase 0 and phase 1: relay (live), pairing, desktop link, phone web client code (the phone client is
  not deployed yet; the live relay runs an older build than `main`, see re6-relay-live.md).
- Module sweep 1 (pushed), desktop icon (pushed). Module pass 2 (47 modules) is committed locally as two WIP snapshot
  commits whose messages say "not built or tested as a whole yet"; S0 closes that gap.
- Security review 2026-12-21: findings fixed except the deferred parts of 5, 15, 17 and 18 (see
  `docs/reviews/security-2026-12-21.md`, remediation table).

## Rules that shape every task

- No billing, pricing, credits or money UI, ever. Token, request and latency counts are fine. Providers are only linked
  to their own sign-up pages.
- No unofficial or reverse-engineered free proxies, no reuse of other apps' logins, no shared keys.
- Code may be reused only from MIT, Apache-2.0 or BSD projects (with notices in `THIRD_PARTY_NOTICES.md`). GPL, AGPL,
  custom-licence and closed projects are idea sources only. Tasks below say "idea only" where this applies.
- Never time out into "yes": an approval that expires is denied.
- No telemetry. Every download or install is previewed and approved by the user.
- Tests must not hit the network. Real-provider checks are separate, opt-in runs with keys the owner has already
  stored; agents never type keys.

---

## S0 — Stabilise the tree

Goal: one clean, committed tree where the Rust and UI builds and all tests pass, and the installed app matches it.
Exit check: `git status` clean; CI green on the full pipeline (S0-10); the installed app's About shows HEAD.

- [x] S0-01 Preserve the old roadmap — docs/ROADMAP_HISTORY.md; depends on: —; done when: the file holds the 2026-12-22 roadmap with a history note at the top (verified 2026-12-23 by reading the file); size: S; source: ROADMAP_HISTORY.md
- [x] S0-02 Finish or revert the uncommitted Talk store change — apps/ui/ui/src/polymind/talk/store.ts, store.test.ts; depends on: —; done when: the Talk tests pass with vitest and the change is committed (or reverted with a one-line reason in the commit); size: S; source: git status
- [x] S0-03 Rebuild the phone WASM bundle from current pm-remote-proto — apps/ui/ui/src/remote/wasm, apps/ui/ui/remote-dev/build-wasm.sh; depends on: —; done when: the bundle is rebuilt with `--features wasm`, `pnpm test:remote` passes, and the `.wasm` is committed; size: S; source: sweep1-reports.md
- [x] S0-04 Make the Rust workspace pass on the pass-2 tree — all crates; depends on: —; done when: `cargo test --workspace --locked` reports zero failures; size: M; source: WIP snapshot commit messages
- [ ] S0-05 Fix the UI tsconfig reference to the missing `session-entry.test-compat.d.ts` — apps/ui/ui/tsconfig.json; depends on: —; done when: `pnpm exec tsc -p tsconfig.json --noEmit` (apps/ui/ui) runs without that error; size: S; source: sweep1-reports.md
- [ ] S0-06 Run the full UI test suite with the real config — apps/ui/ui; depends on: S0-05; done when: full vitest passes including `chat-composer-mention-menu-state.polymind.test.ts`, and its exclude is removed from ci.yml; size: M; source: sweep1-reports.md — partial: full vitest runs (738 passed) but ci.yml:60 still excludes chat-composer-mention-menu-state.polymind.test.ts, which fails with "document is not defined"
- [ ] S0-07 Build both UI bundles and add a root `build:remote` script — apps/ui/package.json, crates/pm-relay/deploy/pwa/README.md; depends on: S0-06; done when: `pnpm build` and `pnpm build:remote` both pass from `apps/ui`, and the deploy README uses that command; size: S; source: sweep1-reports.md — partial: `pnpm build` and `pnpm build:remote` pass; the root `build:remote` script in apps/ui/package.json is not added and the deploy README still runs it from apps/ui/ui
- [ ] S0-08 Verify the sweep-1 items marked "likely done in pass 2" — pm-ui-server server.rs (restore_saved_settings), price wording removal, pm-remote revoked-device grant, pm-council process group, pm-router remove_key trim, pm-engine prepare_request_history, feat_logs debug snapshot; depends on: S0-04; done when: each has a named passing test or a new task in this file; size: M; source: sweep1-reports.md — partial: price wording removal is verified (pm-media no_pricing_fields_reach_the_ui, built_in_models_carry_no_pricing_text); the other six items are not checked
- [ ] S0-09 Make clippy clean and drop unused dependencies — workspace, crates/pm-meet-probe (cpal), pm-ui-server test helpers; depends on: S0-04; done when: `cargo clippy --workspace --all-targets -- -D warnings` passes; size: M; source: sweep1-reports.md
- [ ] S0-10 Extend CI to the full pipeline — .github/workflows/ci.yml; depends on: S0-06, S0-07, S0-09; done when: CI runs cargo test, clippy, full vitest, `pnpm build`, `build:remote`, `test:remote` and `scripts/check-release-version.sh`, and is green; size: S; source: sweep1-reports.md
- [ ] S0-11 Add an opt-in, user-confirmed way to attach a browser to the real desktop app for QA — apps/desktop/src-tauri/src/lib.rs, runtime.rs, apps/ui/ui/src/polymind/shell/i18n.ts; depends on: S0-04; done when: a debug setting prints a one-time local URL with token only after the user confirms, release builds ignore it, and the access-gate text no longer mentions an address the desktop never prints; size: M; source: re6-real-routing.md, re6-real-free.md
- [ ] S0-12 Rebuild and reinstall the desktop app from HEAD — apps/desktop; depends on: S0-07; done when: About shows the HEAD SHA and a second launch brings the running app to the front; size: S; source: re6-mac-app.md
- [ ] S0-13 Re-check the QA items that were fixed in the working tree during testing — remote G1/G2/U3, rpc-remote #5, rpc-polymind B8, accounts #6, phone-ui #8/#19, approvals settings restore, terminal limit, skills staging folder; depends on: S0-12; done when: each is noted here as verified, or reopened as an S2 task; size: M; source: re6-remote-manage.md, re6-rpc-remote.md, re6-rpc-polymind.md, re6-accounts.md, re6-phone-ui.md, re6-coding-approvals.md, re6-ide-terminal.md, re6-skills-templates.md
- [ ] S0-14 Bring docs/AGENT_RULES.md and CONTRIBUTING.md up to date — docs/AGENT_RULES.md, CONTRIBUTING.md, ARCHITECTURE.md; depends on: S0-10; done when: no Windows-only setup or "10 parallel engineers" text remains, git rules match AGENTS.md, and the commands match CI; size: S; source: brainstorm.md (docs drift)
- [ ] S0-15 Add a pre-push check script — scripts/prepush-check.sh; depends on: —; done when: it greps for key-shaped strings and for a private word list read from an untracked local file, runs the version check, exits 0 on the clean tree and 1 on a planted fake key in a temp copy; size: S; source: AGENT_RULES.md

## S1 — Truthful routing and provider health

Goal: what the app says about a model is true. Free means free on this account; dead, paid and signed-out models are
not offered; rate limits cool down for the right time; errors are private and readable; every answer says which
model wrote it.
Exit check: S1-49 runs against every provider the owner has a key for: no model labelled free returns 401/402;
no 404/410 model is tried twice; no usage row or notice contains an account id, e-mail or billing URL; a stopped
answer reloads as stopped; every answer names its model.

Labelling
- [x] S1-01 Treat an unknown price on metered gateways as not free — crates/pm-router/src/state.rs (~212-219), catalog/providers.json (requesty, kilo, sambanova, gemini previews); depends on: S0-04; done when: unit tests show requesty deepseek-reasoner, SambaNova gemma-4-31B-it and kilo-auto models are not free, and the free-only route never picks them; size: M; source: re6-real-free.md, re6-real-inventory.md, re6-real-routing.md — evidence: tests.rs only_models_that_are_really_free_are_flagged_free and auto_free_never_picks_a_paid_gateway_or_a_subscription (pm-router); cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S1-02 Stop tagging subscription CLI models as free — crates/pm-router/src/state.rs (~208-210), model picker labels; depends on: S1-01; done when: claude-cli, codex-cli and gemini-cli models carry a "subscription" label, `free = false`, and "Auto (free first)" skips them unless the user enables subscriptions for Auto; size: S; source: re6-real-inventory.md, re6-real-stream.md, re6-meet-transcript.md — partial: free = false and Auto (free first) skips them (pm-router tests.rs:828, :855); no "subscription" label in the picker and no opt-in for Auto
- [ ] S1-03 Add a `trial` tier for one-time or time-limited allowances — pm-types catalog types, catalog/providers.json, accounts UI; depends on: S1-01; done when: a provider can be `free`, `trial` or `paid`; Auto (free first) never uses `trial` unless opted in; a test covers each; size: M; source: brainstorm.md (catalog honesty), free-apis.md
- [ ] S1-04 Apply the owner's Cerebras decision — catalog/providers.json; depends on: S1-03, O-05; done when: Cerebras carries the decided tier and its freeTier numbers match the catalog note; size: S; source: free-apis.md
- [ ] S1-05 Relabel catalog entries that now need a card — catalog/providers.json, catalog/mcp.json (Brave search); depends on: S1-03; done when: Brave and any other card-gated entry are not shown as free; size: S; source: free-apis.md
- [x] S1-06 Keep non-chat models out of chat lists — pm-router catalog parser, model-kind filter; depends on: S0-04; done when: Groq Orpheus TTS and embedding models (for example bge-m3) do not appear in the chat picker or in Auto; size: S; source: re7-inventory-chat.md, ROADMAP_HISTORY.md — evidence: state.rs:358 is_chat_model drops orpheus and bge-; tests.rs embedding_models_are_not_listed_as_chat; cargo test --workspace --locked 1418 passed at f2d94964
- [x] S1-07 Exclude deep-research and agent-only models from chat Auto — pm-router candidate filter; depends on: S1-06; done when: Gemini deep-research models are never Auto candidates (test); size: S; source: re6-real-routing.md, re6-real-free.md — evidence: state.rs:358 drops deep-research from listed chat models (lib.rs:476); tests.rs:824; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S1-08 Add a verified date per free model — catalog/providers.json, pm-router; depends on: S1-03; done when: each free model has `verified: <date>` or shows "unverified" in the picker, and Auto prefers verified models; size: M; source: brainstorm.md (catalog honesty)

Auto routing
- [ ] S1-09 Skip models whose free tokens-per-minute limit is below the prompt size — pm-router routing filter, catalog `freeTier.tpm`; depends on: S1-01; done when: a test with a 46k-token prompt never selects a model with an 8,000 TPM limit; size: M; source: re6-real-free.md, re6-real-routing.md
- [ ] S1-10 Cut the default agent turn size — pm-engine (tool list and context budget per model window); depends on: S1-09; done when: an ordinary agent chat request is under 8,000 input tokens on small-window models (test that measures the built request); size: M; source: re6-real-routing.md
- [ ] S1-11 Rank Auto candidates by recent success — pm-router routing.rs; depends on: S1-09; done when: a model with 3 recent hard failures is ranked after healthy models for a set time (test with a scripted provider set); size: M; source: re6-real-routing.md
- [ ] S1-12 Rank keyless providers last and label them best effort — pm-router, model picker; depends on: S1-11; done when: Auto uses a keyless model only when no keyed free model is healthy, and the picker shows "best effort" on keyless models; size: S; source: ROADMAP_HISTORY.md (M1 live findings), brainstorm.md
- [ ] S1-13 Add an offline routing test with scripted failures — pm-router tests; depends on: S1-11; done when: a scripted set (402, 429 with retry, 404, ok) picks the ok model first after one round and never retries the 402/404 models in the same run; size: M; source: re6-real-routing.md

Rate limits and cooldowns
- [x] S1-14 Parse retry hints from the error body — crates/pm-providers/src/http.rs `retry_after_ms`; depends on: S0-04; done when: bodies like "try again in 10.86s" and "Please retry in 7s" give the right delay (tests with the real body shapes, no ids); size: S; source: re6-real-free.md — evidence: http.rs retry_delay_in_text and groq_per_minute_429_is_a_short_rate_limit_not_a_quota; cargo test --workspace --locked 1418 passed at f2d94964
- [x] S1-15 Never give a per-minute 429 the one-hour quota cooldown — crates/pm-providers/src/http.rs (429 mapping ~298-307), crates/pm-router/src/routing.rs (`QUOTA_COOLDOWN_MS`, ~532); depends on: S1-14; done when: a 429 without headers but with a per-minute wording cools for its retry delay or 60 s; only `insufficient_quota`, 402 and daily-limit wording set the long cooldown; tests cover each; size: S; source: re6-real-free.md — evidence: http.rs groq_per_minute_429_is_a_short_rate_limit_not_a_quota, gemini_per_minute_429_is_a_rate_limit, quota_429; pm-router tests.rs a_per_minute_limit_cools_the_key_for_seconds_and_errors_are_scrubbed, a_402_parks_the_model_not_the_key; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S1-16 Split "not free on this account" from "rate limited" in error kinds — crates/pm-ui-server/src/convert.rs (~375), UI run-errors mapping; depends on: S1-15; done when: a 402 shows "This model is not free on your account" and a 429 shows "Busy, retrying in N s"; size: S; source: re6-real-free.md — partial: the server maps a 402 to error kind payment_required with EN/TR text (convert.rs:395, :438); the chat UI does not handle that kind yet and the "Busy, retrying in N s" text is not checked
- [ ] S1-17 Show the upstream detail behind a generic 400 and shorten its park time — pm-providers http.rs `extract_error_message`, pm-router routing.rs; depends on: S1-27; done when: the (redacted) detail is shown and the model can be retried after a short cooldown; size: S; source: re6-real-free.md

Dead models
- [ ] S1-18 Mark a model unavailable after 404 or 410 — pm-router cooldown handling, pm-store; depends on: S1-11; done when: the model is stored as unavailable with the date, shown as such in the picker, never tried in a fallback chain, and can be re-checked by hand; size: M; source: re6-real-free.md, re6-real-inventory.md, re6-real-stream.md — partial: the router marks 404/410 models unavailable for 3 days, skips them and a Test clears it (tests.rs a_retired_model_is_marked_unavailable_and_not_retried); Accounts shows it; the chat picker never gets the flag because agents.rs model_choices does not send unavailableReason "model-gone"
- [ ] S1-19 Replace dead default models in the catalog — catalog/providers.json (Groq llama-3.3-70b-versatile and llama-3.1-8b-instant, NVIDIA dead ids, SambaNova Llama-3.3-70B, LLM7 `fast`, check Zhipu glm-4.5-flash); depends on: S1-49; done when: every default model id answered in the latest S1-49 run; size: S; source: re6-real-inventory.md, free-apis.md — partial: dead Groq and NVIDIA ids are replaced and SambaNova gemma is not free (tests.rs:833-834); the S1-49 run has not been done
- [ ] S1-20 Replace provider model ids that have announced shutdown dates — catalog (OpenAI gpt-4o-mini-tts, gpt-4o-mini-transcribe, whisper-1); depends on: —; done when: the catalog has successors and a `retires` date field the picker shows; size: S; source: free-apis.md
- [x] S1-21 Update test fixtures that use dead models — crates/pm-ui-server/tests/accounts.rs (~292); depends on: S1-19; done when: fixtures use a live model id and tests pass; size: S; source: re6-real-inventory.md — evidence: tests/accounts.rs:296 uses groq/openai/gpt-oss-120b, no dead llama-3 id in that file; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S1-22 Refresh live model lists on key add and once a day — pm-router, pm-providers models.rs; depends on: S1-18; done when: a new key triggers a listing, removed models are flagged, and the diff against the catalog is logged (no network in tests: fake listing); size: M; source: brainstorm.md (catalog drift), re6-real-inventory.md

CLI providers
- [ ] S1-23a Check CLI readiness for real — crates/pm-providers/src/cli_bridge.rs, accounts readiness; depends on: S0-04; done when: expired login shows "Sign in again", ineligible tier shows "Not available for this account", a missing binary shows "Not installed", and those models are not offered (tests with fake CLIs); size: M; source: re6-real-inventory.md, re7-inventory-chat.md, re6-real-free.md — partial: "Not installed" is shown and a signed-out CLI is not routed (tests.rs a_signed_out_cli_is_not_ready_and_not_routed, cli_bridge.rs:958); no separate "Sign in again" and "Not available for this account" texts
- [ ] S1-23b Report a CLI detection timeout as "couldn't check" — cli_bridge.rs (~732-768, ~864-886); depends on: S1-23a; done when: a slow fake CLI shows "couldn't check", not "Not installed" or "Signed out"; size: S; source: re6-accounts.md, re6-dashboard.md — partial: a slow CLI is reported as installed with unknown sign-in (cli_bridge.rs:975); the UI has no "couldn't check" label
- [ ] S1-24 Use one CLI detection source for Accounts, Dashboard, Systems and Council — pm-router state.rs, feat_system.rs, pm-council; depends on: S1-23a; done when: the same fake CLI shows the same state on all four pages (test on the server methods); size: M; source: re6-dashboard.md, re6-i18n-tr.md, re5-meetings.md
- [ ] S1-25 Resolve CLI binaries with the augmented PATH when launched from Finder — pm-providers cli_bridge.rs, reuse pm-mcp augmented_path; depends on: S1-23a; done when: codex-cli no longer fails with a spawn error when the app starts from Finder (manual check on macOS); size: S; source: re6-real-inventory.md
- [ ] S1-26 Mark CLI bridges other than claude, codex and gemini as experimental — catalog (copilot-cli, grok-cli, antigravity-cli, qwen-code, opencode), picker; depends on: S1-23a; done when: they show "experimental" and Auto never uses them; size: S; source: brainstorm.md

Error text privacy
- [ ] S1-27 Redact provider error texts before storing or showing them — one `redact_provider_error` in pm-providers, used by the pm-router usage writer and pm-ui-server translate.rs; depends on: S0-04; done when: tests show organisation ids, account ids, e-mails, key fragments and billing URLs replaced by placeholders; size: M; source: re6-real-free.md, re6-real-routing.md, re6-real-stream.md — partial: pm_types::scrub_account_ids removes org, account and project ids and e-mails (error.rs:179 test) and the router and pm-store use it; no test for key fragments or billing URLs
- [x] S1-28 Scrub error texts already stored — pm-store migration; depends on: S1-27; done when: a migration rewrites old usage rows through the same redactor, with a test on a seeded database; size: S; source: re6-real-inventory.md — evidence: pm-store tests.rs migration_v4_scrubs_account_ids_from_stored_errors; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S1-29 Show friendly error texts in every language — crates/pm-ui-server/src/translate.rs (~184-189); depends on: S1-27; done when: the English notice reads like "Groq free limit reached, retrying in 11 s" and no raw provider body is shown in any locale; size: S; source: re6-real-routing.md
- [ ] S1-30 Show the real cause when a provider marked "Working" fails — UI run-errors mapping, secret loading; depends on: S1-29; done when: a key that cannot be read shows "Key could not be read", never "No key is added"; size: S; source: re7-inventory-chat.md

Stopped and failed runs
- [x] S1-31 Mark stopped answers as incomplete in storage — pm-engine agentloop.rs (~302-317), pm-store message row; depends on: S0-04; done when: a cancelled run stores the partial text with an `aborted` flag (test); size: M; source: re6-real-stream.md — evidence: pm-engine tests.rs a_stopped_partial_answer_is_stored_as_stopped (msgmeta.rs); cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S1-32 Send `stopReason: "aborted"` for stopped messages in history — crates/pm-ui-server/src/convert.rs (~302); depends on: S1-31; done when: stop, reload: the history JSON has "aborted" and the UI shows a "Stopped" marker with Continue and Retry; size: S; source: re6-real-stream.md — partial: history carries stopReason "aborted" (convert.rs stopped_answer_is_not_a_finished_one); the UI shows "run interrupted" but Continue and Retry on that marker are not checked
- [ ] S1-33 Explain a Stop before the first token — agentloop.rs (~452-460), chat message view; depends on: S1-32; done when: no user bubble is left without a note and a Retry; size: S; source: re6-real-stream.md
- [ ] S1-34 Never drop a message typed after a failed run — chat composer and store; depends on: —; done when: after an error the next Send creates a bubble and a run (or a visible error), and the text is never lost (UI test); size: M; source: re7-inventory-chat.md

Fallback visibility
- [ ] S1-35 Emit fallback events on Auto routes and fix the empty run id — pm-engine agentloop.rs (~469-476), pm-router routing.rs (~766), pm-ui-server translate.rs; depends on: S1-29; done when: an Auto run with two fallbacks shows "Answered by X after 2 fallbacks" with the real reasons (test with scripted providers); size: M; source: re6-real-routing.md, re6-real-stream.md — partial: Auto runs now get a fallback note with a reason code (translate.rs router_and_engine_fallbacks_make_one_note, an_unclaimed_router_switch_goes_to_the_run_answered_by_its_target) and the footer shows "Answered by"; no "after N fallbacks" count, and the router events still have no session id (see S1-51)
- [ ] S1-36 Show the answering model and basic usage in the message footer — convert.rs (~300-311), chat message timestamp view; depends on: S1-35; done when: every assistant message shows provider/model, tokens, time to first token and tokens per second; size: S; source: re6-real-stream.md
- [ ] S1-37 Replace "router fallback" jargon and unify arrows — translate.rs (~184), en-chat-composer.ts; depends on: S1-35; done when: the Turkish notice has no English words and all fallback notices use the same arrow; size: S; source: re6-real-routing.md — partial: notices are plain EN/TR sentences from a reason code (convert.rs:448); the engine still sends "router fallback" as its reason (agentloop.rs:560) and the arrows are not checked

Provider health
- [ ] S1-38 Add a "Test all keys" action with a per-provider health state — pm-ui-server accounts methods, accounts UI; depends on: S1-16, S1-18, S1-23a; done when: each provider shows working / busy until hh:mm / sign in again / not free on this account / unavailable model, from one small request each; size: M; source: brainstorm.md (QoL8), free-apis.md
- [ ] S1-39 Show provider health in the model picker and let Auto skip unhealthy providers — model picker, pm-router; depends on: S1-38; done when: an unhealthy provider is greyed with its reason and is not an Auto candidate; size: S; source: brainstorm.md

Image and audio out of the box
- [x] S1-40 Let media read keys from Accounts under any label — crates/pm-media/src/util.rs (~46-50), polymind_accounts.rs (~286); depends on: S0-04; done when: a key added in Accounts with a custom label unlocks that provider's media models (test); size: S; source: re6-studio-media.md — evidence: pm-media tests.rs accounts_key_with_a_custom_label_unlocks_media_models; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S1-41 Add a media readiness card per modality — Studio media panel, pm-media; depends on: S1-40; done when: on a fresh profile the card says truthfully, for image, speech and transcription, what works now and the one step that makes it work (OS voices, local whisper.cpp, or a named key); size: M; source: re6-real-image.md, re6-real-tts.md, re6-real-stt.md — partial: the named-key step is done (studio/media-panel.tsx:570 KeyStep); OS voices and local whisper.cpp steps are not
- [ ] S1-42 Make at least one speech path work with no key — pm-media tts (OS voices or local), Talk; depends on: S1-41; done when: a fresh profile can read a Turkish and an English sentence aloud; size: M; source: re6-real-tts.md
- [ ] S1-43 Make local transcription the zero-key default when whisper.cpp is installed — pm-local whisper.rs, pm-media stt.rs; depends on: S1-41; done when: with the local server running, a short file transcribes without any key; size: S; source: re6-real-stt.md
- [ ] S1-44 Send each image model only sizes it supports — media-panel.tsx (~168-172, ~216-219), catalog/media.json; depends on: S1-40; done when: each provider receives a valid size (test on the request builder); size: S; source: re6-real-image.md
- [ ] S1-45 Make the image job timeout cover retries and rate-limit waits — crates/pm-media/src/lib.rs (~46, ~319-352); depends on: S1-40; done when: a scripted slow provider with count 4 completes without the 3-minute timeout firing early; size: S; source: re6-real-image.md
- [ ] S1-46 Reject silence and non-audio files in transcription — feat_meetings.rs transcribe, pm-media stt.rs (~158), util.rs (~252); depends on: —; done when: a silent WAV gives "no speech found" and a text file is rejected before upload; size: S; source: re6-real-stt.md — partial: non-audio files are refused with NOT_AUDIO (tests/feat_meetings.rs:353) and a hallucination-only result is TRANSCRIPTION_EMPTY; a silent WAV giving "no speech found" is not tested

Local runtimes
- [ ] S1-47 Classify local and remote servers by the parsed host — crates/pm-ui-server/src/methods/polymind_accounts.rs (~197-204); depends on: —; done when: `localhost.example.com` is remote, a LAN IP is local, and neither is called paid (tests); size: S; source: re6-real-local.md, re6-local-setup.md
- [x] S1-48 Probe custom local servers and check HTTP status in Ollama detection — crates/pm-router/src/local.rs `targets()`, crates/pm-local/src/runtime.rs (~229-237, ~393); depends on: S1-47; done when: a running custom server shows ready with its models; an Ollama 500 reads as not running; empty model names are filtered; size: M; source: re6-real-local.md — evidence: pm-router local.rs:169 probes keyless local providers (test every_keyless_local_provider_is_probed); pm-local runtime.rs:270 non-success is not running; runtime.rs ollama_tags drops empty names; cargo test --workspace --locked 1418 passed at f2d94964

Verification
- [ ] S1-49 Add a provider doctor command — crates/pm-cli (`polymind doctor providers`); depends on: S1-27; done when: it sends one tiny prompt per enabled model (opt-in flag, rate-limited), prints a redacted table (status, kind, latency), never prints keys, and has an offline test with a fake provider; size: M; source: re6-real-free.md, re6-real-inventory.md
- [ ] S1-50 Run the S1 exit check with the owner's stored keys — pm-cli doctor, the desktop app; depends on: S1-01..S1-49, O-12; done when: the exit check above passes and the redacted doctor table is in the commit message; size: M; source: re6-real-*.md
- [ ] S1-51 Put the session and run id on router fallback events and report skipped candidates — crates/pm-router/src/routing.rs (~778); depends on: S1-35; done when: a test shows that a candidate skipped for cooldown or a missing key and a failed one each emit ModelFallback with the session id; size: S; source: fixwave1 (chat engine), fixwave2 (chat server)
- [ ] S1-52 Check the new media-only catalog entries — catalog/providers.json (fal, replicate, runway, elevenlabs); depends on: S1-49, O-12; done when: base URLs and docs links are confirmed by a real check and the owner has decided the ElevenLabs tier; size: S; source: fixwave2 (media and catalog)
- [ ] S1-53 Check the new NVIDIA default model's window and tools — catalog/providers.json; depends on: S1-49; done when: its context window and tool support come from a live listing, not an estimate; size: S; source: fixwave1 (routing)

## S2 — QA fix wave by area

Goal: close the High and Medium findings of the 60 QA reports, starting with the patterns that repeat across areas.
Exit check: every High item below is ticked; a fresh click-through of each area in Turkish and English, light and
dark, at 1280 px and 375 px, shows no raw English server text, no double runs from double clicks, and no stale data
across two tabs.

Cross-cutting
- [x] S2-01 Add one server-error-code to localized-text map and use it for gateway transport errors — apps/ui/ui/src/polymind/server-text.ts, gateway protocol client; depends on: S0-06; done when: "gateway not connected" and close codes show Turkish text in TR; size: M; source: re6-i18n-tr.md, re6-rpc-auth.md — evidence: packages/gateway-client/src/transport-error.ts; polymind/common/server-errors.test.ts (closed 4000 and NOT_CONNECTED give TR text); vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-02 Map server errors for Meetings and Calendar — meetings/server-i18n.ts, calendar; depends on: S2-01; done when: no English fragment in TR toasts for the error cases in the reports; size: S; source: re6-meet-record.md, re6-meet-transcript.md, re6-calendar.md, re5-meetings.md — partial: meetings errors map through meetings/server-i18n.ts serverCode; calendar NO_EVENTS and the truncated list are not mapped in the UI
- [ ] S2-03 Map server errors for Automation, Channels and Local runtimes (reason codes, not English prefixes) — pm-local install_plan, feat_automation, feat_channels; depends on: S2-01; done when: TR shows Turkish for each error case in the reports; size: M; source: re6-automation.md, re6-channels.md, re6-local-setup.md, sweep1-reports.md — partial: channels (channels/store.ts:126) and automation (feat_automation.rs:108) have EN/TR texts; not checked against every report case
- [ ] S2-04 Map server errors for MCP, Media and Updates — Studio panels, update store; depends on: S2-01; done when: raw rmcp and job errors are collapsed behind a translated headline; size: S; source: re6-studio-mcp.md, re6-studio-media.md, re6-updates.md — partial: media request and job errors are coded (studio/media-logic.ts:110, :134) and MCP has err.demo/err.gone; collapsed raw rmcp text is not checked
- [ ] S2-05 Map server errors for IDE files, git and terminal — ide store and panels; depends on: S2-01; done when: git and OS errors have a translated headline with the raw text collapsed; size: S; source: re6-ide-files.md, re6-ide-git.md, re6-ide-terminal.md — partial: IDE server errors map to EN/TR (ide/i18n.ts:551 serverErrorText); the raw text is not collapsed under a headline
- [ ] S2-06 Map server errors for Memory, Skills, Templates, Council, Workboard, Worktrees and Talk — those areas; depends on: S2-01; done when: TR shows Turkish for each error case in the reports; size: M; source: re6-memory.md, re6-skills-templates.md, re6-council.md, re6-workboard.md, re6-worktrees.md, re6-talk.md — partial: memory, templates, council (council/errors.ts:82), skills and Talk map their errors; the new worktree and template codes are not mapped (see S2-131)
- [x] S2-07 Add a shared in-flight guard helper (plain flag, not a signal) — apps/ui/ui/src/polymind/common; depends on: S0-06; done when: a unit test shows three clicks in one tick start one call; size: S; source: re6-secrets.md, re6-skills-templates.md — evidence: polymind/common/rpc.ts createLoader; rpc-loader.test.ts:5 three loads in one tick make one call; vitest@5.1.2 run 738 passed at f2d94964
- [x] S2-08 Apply the guard to Templates, Council Convene/Execute, Memory Add, terminal "+", Secrets save — those pages; depends on: S2-07; done when: a triple click starts one action on each; size: M; source: re6-skills-templates.md, re6-council.md, re6-memory.md, re6-ide-terminal.md, re6-secrets.md — evidence: plain guards: council/store.ts:713, templates-page.tsx:107, memory-page.tsx:185, ide/terminal-panel.tsx:41, secrets-page.tsx:107; council/store.test.ts:305 and :326; vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-09 Apply the guard to Media Generate, Meetings Stop and "Send open items", Dashboard/Systems Refresh, remote pairing and the phone composer — those pages; depends on: S2-07; done when: a triple click starts one action on each; size: M; source: re6-studio-media.md, re6-meet-record.md, re6-meet-transcript.md, re6-dashboard.md, re6-remote-pair.md, re6-phone-ui.md — partial: guards added for Media Generate (media-panel.tsx:228), Meetings Stop (record-global.tsx:23), Send open items (meetings-page.tsx:863), Refresh (createLoader) and pairing; the phone composer has none
- [ ] S2-10 Push change events for sessions, grants, templates and worktrees — pm-ui-server hub, UI stores; depends on: S0-04; done when: a delete or revoke in tab A updates tab B without reload; size: M; source: re6-chat-sessions.md, re6-coding-approvals.md, re6-skills-templates.md, re6-worktrees.md
- [ ] S2-11 Push change events for secrets, routing presets, Talk settings, meetings and terminal tabs — same; depends on: S2-10; done when: same check for each; size: M; source: re6-secrets.md, re6-routing.md, re6-talk.md, re6-meet-transcript.md, re6-ide-terminal.md
- [ ] S2-12 Make `--demo` free of side effects for local runtimes — crates/pm-ui-server/examples/ui_dev.rs, polymind_local.rs (~362-437); depends on: S0-04; done when: approving an install in demo runs no brew and no model pull (test with a fake `brew` on PATH that writes a marker: marker absent); size: S; source: re6-local-setup.md — partial: demo fakes all local runtime work (tests/local_demo.rs demo_install_pull_tune_delete_are_scripted); the fake-brew marker test is not written, and the router's own probe still runs after a fake install
- [ ] S2-13 Make `--demo` free of side effects for MCP, IDE "Open in", "Show in folder" and host CLI detection — polymind_studio.rs (~219-514), feat_ide.rs openIn; depends on: S2-12; done when: demo toggles spawn no process and open no connection (test); size: M; source: re6-studio-mcp.md, re6-rpc-chat.md, re6-studio-media.md, re6-accounts.md — partial: demo MCP servers are saved off and refuse to start; ui_dev seals PATH and sets POLYMIND_IDE_OPEN_DRY_RUN (ui_dev.rs:608 test); files_reveal, files_open and cli_detect have no demo guard of their own, so Windows still runs explorer.exe
- [ ] S2-14 Stop demo mode leaking the real host name and temp folders — feat_logs.rs, remote fake, attachment temp handling; depends on: S2-12; done when: demo shows a fixed host name and leaves no temp folder after exit; size: S; source: re6-remote-manage.md, re6-usage-logs.md, re6-rpc-polymind.md
- [ ] S2-15 Use Turkish-aware case folding in every search — one helper in UI and server (session, message, memory, MCP, palette search); depends on: —; done when: "istanbul" finds "İstanbul" and "İNCELER" finds "inceler" (tests); size: S; source: re6-memory.md, re6-chat-sessions.md, re6-studio-mcp.md — partial: memory, MCP and skills search fold Turkish capitals (skills/logic.ts:81); session, message and palette search are not checked
- [ ] S2-16 Localize names the server seeds — ctx.rs (~420), sched.rs (~167), council roles.rs, user-profile display; depends on: S2-01; done when: TR shows Turkish for Main, New chat, (fork), Proactive check and role names; size: M; source: re6-i18n-tr.md, re6-chat-basic.md, re6-shell-nav.md — partial: Main shows "Ana oturum", forks read "(çatal N)" and council roles are Turkish; "New chat" and the "Proactive check" name are not checked
- [x] S2-17 Use locale number, plural and duration formats — apps/ui/ui/src/polymind/common/format.ts, lib/format.ts, usage views; depends on: —; done when: TR shows "1,9 MB", "17 dk", "%0,00" and correct plurals for n=1 in EN; size: M; source: re6-i18n-tr.md, re6-perf.md, re6-dashboard.md, sweep1-reports.md — evidence: common/format.test.ts:50 (1,9 MB), lib/format.polymind.test.ts:17 (17 dk), pages/usage/usage-format.test.ts:17 (%0,00), dashboard/logic.test.ts:113 (1 round); vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-18 Share one name-validation rule — UI logic and server (remote, devices, channels, secrets, accounts labels); depends on: —; done when: bidi and zero-width characters are refused, length is counted in characters, Unicode letters like "kişisel" are accepted (tests); size: M; source: re6-remote-manage.md, re6-channels.md, re6-secrets.md, re6-accounts.md — partial: channels (feat_channels.rs:864 test), phone names and session labels each refuse bidi and invisible characters; there is still no single shared rule, and accounts labels are not covered
- [ ] S2-19 Show disconnects as "Reconnecting" and keep panels mounted — Studio shell, IDE page, Meetings, Local, Devices; depends on: —; done when: a socket drop keeps form state and never shows "not installed" or a green "Connected"; size: M; source: re6-studio-mcp.md, re6-studio-media.md, re6-ide-files.md, re6-devices.md — partial: Studio keeps panels mounted with a Reconnecting note, IDE stays mounted, Access and Accounts say "Connecting to Polymind…"; Meetings, Local and Devices are not checked
- [ ] S2-20 Show errors where the user is looking — webhook secret panel, channel toggle error, calendar field error, local offline error; depends on: —; done when: each message is in the viewport and focused where it needs action; size: S; source: re5-ops.md, re6-channels.md, re6-calendar.md, re6-local-setup.md — partial: the webhook secret shows in its row (channels-page.tsx:198), the switch error shows under its row, the calendar error box scrolls into view; the local offline error is not checked
- [ ] S2-21 Add unsaved-changes guards and consistent Esc handling in dialogs — automation editor, channel form, MCP import, meeting notes, calendar rename; depends on: —; done when: leaving with edits asks "Discard changes?" and Esc closes only the innermost layer; size: M; source: re5-ops.md, re6-automation.md, re6-channels.md, re6-calendar.md
- [ ] S2-22 Fix the 375 px layout of the composer toolbar and approval controls — styles/chat/composer-mobile.css; depends on: —; done when: Send, Dictation, Talk and the approvals button are inside the viewport at 375 px; size: S; source: re6-chat-basic.md, re6-a11y.md, re6-coding-approvals.md — partial: the resting 375 px composer fits (coding.css fix, checked in the demo); the focused Turkish layout and the approvals button are not checked
- [ ] S2-23 Show "N more hidden" wherever a list is capped — memory, workboard, quick open, attachments, approval history; depends on: —; done when: every cap is visible to the user; size: S; source: re6-memory.md, re6-workboard.md, re6-ide-editor.md, re6-coding-approvals.md — partial: memory shows "newest N of M" (memory/strings.ts:63) and Quick open caps at 60 with a hint; the Workboard column, attachments and approval history are open
- [ ] S2-24 Remove promises the product does not keep, or keep them — "archived copy", Undo/trash, "Always allow", "30 days", "synthesis is ready"; depends on: —; done when: each wording matches behaviour (list in the commit); size: S; source: re6-chat-sessions.md, re6-ide-git.md, re6-chat-approvals.md, re6-council.md — partial: "synthesis is ready" now names the last role (council-page.tsx:1100) and dangerous cards have no "Always allow"; "archived copy", Undo/trash and "30 days" are not checked

Chat
- [x] S2-25 Lock chat.send per session and make the idempotency key atomic — crates/pm-ui-server/src/methods/send.rs (~119-157); depends on: S0-04; done when: 5 concurrent sends give 1 run and 4 queued; the same key twice gives one run (test); size: M; source: re6-rpc-chat.md — evidence: tests/srv_chat.rs:468 quick_sends_run_one_after_another_and_one_key_makes_one_run; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-26 Make Esc never freeze the thread or deny a pending approval — chat-position-rail-controller.ts, chat-pane-shared.ts, chat-composer-keydown.ts; depends on: —; done when: after Esc, messages render live and a pending card stays pending; size: M; source: re6-chat-slash.md, re6-chat-approvals.md — partial: Esc no longer stops the run while an approval card is pending (pages/chat/pending-approval-dom.ts); the thread freeze is not fixed
- [ ] S2-27 Make session delete honest about forks and the archived copy — sessions.rs (~503-528), en-session-deletion.ts; depends on: —; done when: deleting a session with 2 forks names them, and the archived copy exists or the text no longer promises it; size: S; source: re6-chat-sessions.md
- [x] S2-28 Handle binary and oversized attachments — pm-engine lib.rs (~567-587), send.rs (~79-111), convert.rs (~259-268); depends on: —; done when: PDF/ZIP get a warning or extraction, cut files say so, 12 files are refused, temp files are removed after the run; size: M; source: re6-chat-files.md, re6-rpc-chat.md — evidence: pm-engine tests.rs:1853 binary_and_cut_attachments_say_so; send.rs:404 attachments_are_checked_on_the_server (max 8); srv_chat too_many_or_too_big_attachments_are_refused_with_a_code; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-29 Make Retry regenerate in place and Edit really edit or branch — resend-buttons.tsx, resend.ts; depends on: —; done when: Retry on an older message does not append a duplicate at the end; size: M; source: re6-chat-basic.md — partial: the labels now say what happens ("Send again", "Edit a copy"); Retry still appends at the end
- [ ] S2-30 Fix slash commands — commands.ts, chat-send-submit.ts, pm-engine slash.rs, orchestrate.rs; depends on: —; done when: unknown `/foo` makes no model call, `/model default` returns to Auto, `/stop` and `/help` work on a new chat, `/model @unknown` gives a clear error; size: M; source: re6-chat-slash.md, re6-real-routing.md — partial: unknown /foo makes no model call (lib/chat/commands-unknown.polymind.test.ts); /model default, /stop and /help on a new chat and /model @unknown are open
- [ ] S2-31 Protect the Main session and hide menu actions with no server method — session-row.tsx, sessions.rs; depends on: —; done when: Main cannot be archived on any path and "Assign to…"/"Icon & color" are hidden or work; size: S; source: re6-chat-sessions.md
- [ ] S2-32 Auto-title chats from the first user message and unmount the previous pane — server auto-title, chat pane keep-alive; depends on: —; done when: new chats get distinct titles and only one composer is in the DOM; size: M; source: re6-chat-basic.md, re6-chat-sessions.md
- [ ] S2-33 Make /fork chats load and the new-session composer get ready — chat and session views; depends on: —; done when: a forked chat shows its history and the composer is ready in under 2 s; size: M; source: re7-inventory-chat.md
- [ ] S2-34 Keep the model-switch dialog modal and apply the switch — model picker; depends on: —; done when: dismissing the dialog never silently cancels the switch without notice; size: S; source: re7-inventory-chat.md
- [ ] S2-35 Fix the empty @-menu and keep large images after reload — chat-composer-mention-menu-state.ts (~313), convert.rs (~252); depends on: —; done when: Enter on an empty menu does not send "@part" and a 3 MB PNG is visible after reload; size: S; source: re6-chat-files.md
- [ ] S2-36 Make "Back to app" leave Settings and highlight the right menu item — settings shell; depends on: —; done when: Back returns to the last chat; size: S; source: re7-inventory-chat.md

Approvals
- [ ] S2-37 Accept the `remote` resolver kind in the approval history schema — approvals.rs (~45-50), gateway protocol schema approvals.ts, approval-history-row.tsx; depends on: —; done when: after a phone approval the history loads and shows the device name; size: S; source: re6-chat-approvals.md, re6-coding-approvals.md — partial: the server writes a phone resolver as {kind: "device", id} (approvals.rs:451 test); the history row does not show the device name
- [ ] S2-38 Require the YOLO acknowledgement on the config path too — crates/pm-ui-server config.rs (~393, ~671); depends on: —; done when: enabling YOLO from Settings > Advanced asks for the same acknowledgement (test); size: S; source: re6-coding-approvals.md — partial: config.set and config.patch refuse YOLO without acknowledgeYolo (config.rs:713 test); Settings > Advanced does not ask the user and send it yet
- [ ] S2-39 Show a dangerous tool's input and hide "Always allow" on dangerous cards — translate.rs on_permission_requested, exec-approval-card-solid.tsx; depends on: —; done when: the card shows the path argument, has no "Always allow", and buttons are in one order everywhere; size: S; source: re6-chat-approvals.md — partial: dangerous cards show their input and only allow-once and deny (translate.rs:1685 test); the button order in exec-approval-card-solid.tsx is not unified
- [ ] S2-40 Rebuild pending-approval state after reload and disable expired cards — run-lifecycle.ts, translate.rs (~805-851); depends on: —; done when: after reload the status says "Waiting for approval", expired cards have disabled buttons, no fake diff for unreadable files; size: M; source: re6-chat-approvals.md — partial: the waiting state is rebuilt after reload (pages/chat/tool-stream-snapshot.ts), inline expired cards are disabled (pages/chat/approval-expiry.ts), no fake diff (translate.rs:1676); the keyboard shortcut on an expired card is not blocked
- [ ] S2-41 Track grant use counts, page the history, record timeouts — approvals.rs (~217, ~278-288, ~323), ctx.rs; depends on: —; done when: use counts go up, "Load more" works past 50 rows, a timeout row appears; size: M; source: re6-coding-approvals.md — partial: the server pages history with nextCursor, returns useCount and records timeouts; the UI has no "Load more" yet
- [ ] S2-42 Align the phone confirmation timeout with the desktop card — remote.rs (~484), remote-confirm.tsx; depends on: —; done when: both show the same deadline; size: S; source: re6-chat-approvals.md

Council
- [x] S2-43 Clear busy banners at run end and restore results only for their round — council-page.tsx, store.ts (~418, ~694, ~759); depends on: S2-08; done when: a double click starts one run with no error banner, and a new discussion after reload does not show "synthesis ready"; size: M; source: re6-council.md — evidence: council/store.test.ts:305, :353, :402; vitest@5.1.2 run 738 passed at f2d94964
- [x] S2-44 Adopt a project's running council run and keep the question after reload — store.ts (~347, ~577-597); depends on: S2-43; done when: the approval card appears and the round header shows the task; size: S; source: re6-council.md — evidence: council/store.test.ts:370 (adopts the running run) and :402 (question back); vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-45 Use the augmented PATH for council shell commands — crates/pm-council/src/process.rs (~84-97, ~240); depends on: —; done when: the test stage finds cargo when the app starts from Finder; size: S; source: re5-meetings.md
- [ ] S2-46 Exclude internal data folders from council projects and show the prompt limit — pm-council projects.rs (~84-114), polymind_council.rs (~404, ~1031); depends on: —; done when: "meetings" and "media" are not listed and a 60k-character prompt is stopped before sending; size: S; source: re5-meetings.md, re6-council.md — partial: the council composer blocks a task over 60,000 characters (MAX_TASK_CHARS); "meetings" and "media" are not checked in the project list
- [x] S2-47 Use a safe code fence in council reports and include the execution outcome — pm-council history.rs (~83), engine.rs; depends on: —; done when: a ``` line in the task does not break the report; size: S; source: re6-council.md — evidence: pm-council history.rs:60 code_fence, test report_content; cargo test --workspace --locked 1418 passed at f2d94964

IDE
- [x] S2-48 Keep the IDE workspace mounted through reconnects — ide-page.tsx (~48-60), parent route; depends on: S2-19; done when: unsaved text and diff tabs survive a socket drop; size: M; source: re6-ide-files.md, re6-ide-git.md, re6-ide-editor.md — evidence: ide/ide-page.tsx:50-60 keeps the workspace mounted once connected (wasConnected)
- [x] S2-49 Warn before deleting an open file with unsaved edits and let it be recreated — ide store.ts (~415-465, ~563); depends on: —; done when: "Keep mine" + Save recreates the file; size: S; source: re6-ide-editor.md, re6-ide-files.md — evidence: ide/store.ts:482 Keep mine writes with create:true; ide/logic.test.ts:291; vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-50 Make IDE writes atomic against the expected hash and create exclusive — feat_ide.rs (~555-600, ~624-645); depends on: —; done when: 20 parallel trials give one OK and one CONFLICT/"exists" (test); size: M; source: re6-rpc-polymind.md
- [ ] S2-51 Drop missing paths from the expanded tree and stop error polling — ide store.ts (~173-201, ~502, ~550); depends on: —; done when: no repeating failed tree calls after delete or rename; size: S; source: re6-ide-files.md
- [x] S2-52 Fix dialog focus, Quick open focus trap and case-only renames — ide ui.tsx, quick-open.tsx, feat_ide.rs (~530, ~663); depends on: —; done when: typing works right after "+", Esc closes Quick open, renaming "padded.txt" to "Padded.txt" works on macOS; size: S; source: re6-ide-files.md, re6-ide-editor.md — evidence: ide/quick-open.tsx:30 Esc, ide/file-tree.tsx:261 initialFocus, tests/feat_ide.rs:516 a_case_only_rename_works; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-53 Add a Trash list in the IDE — feat_ide.rs (~140, `trash.list`), IDE UI; depends on: —; done when: deleted items can be restored after the toast is gone; size: S; source: re6-ide-files.md, re6-ide-git.md
- [ ] S2-54 Make Undo after "Revert file" work — ide store.ts (~798), feat_ide.rs (~571); depends on: —; done when: Undo restores the pre-revert text (test); size: M; source: re6-ide-git.md — partial: Undo after revert writes with expectedHash and restores a removed file from the trash (ide/store.ts:876-888); there is no test
- [ ] S2-55 Handle staged-new and renamed files on revert, and keep paths exact — feat_ide.rs git_discard_rpc, (~242, ~246); depends on: —; done when: an added file offers Unstage/Delete, no stray checkpoint, `\` and `:` in names on macOS/Linux are kept; size: M; source: re6-ide-git.md — partial: staged-new and renamed files revert and `\` and `:` names work (tests/feat_ide.rs:450, :492); "no stray checkpoint" is not checked
- [x] S2-56 List files inside untracked folders and refresh stale diffs — feat_ide.rs (~1062), changes-panel.tsx, diff-pane.tsx; depends on: —; done when: the badge count equals the rows and diffs refresh when the hash changes; size: S; source: re6-ide-git.md — evidence: tests/feat_ide.rs:450 git_lists_files_in_new_folders_and_reverts_staged_new_and_renamed_files; ide/diff-pane.tsx:67 refreshes on gitHashes; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-57 Confirm or allow Undo before a rejected hunk is written — checkpoints-dialog.tsx; depends on: —; done when: Reject can be undone and checkpoint restore defaults to "files only"; size: S; source: re6-ide-git.md — partial: checkpoint restore defaults to "files" (coding/checkpoints-dialog.tsx:54); Undo for a rejected hunk is not done
- [ ] S2-58 Fix terminal locale, zsh history and panel state — feat_ide.rs (~1650-1703), terminal-panel.tsx, ide-page.tsx (~305); depends on: —; done when: `echo çığır` works, history goes to ~/.zsh_history, at most 4 terminals under rapid clicks, panel state survives reload; size: M; source: re6-ide-terminal.md — partial: UTF-8 locale and zsh history are fixed (feat_ide.rs:1961, :1985 tests) and "+" is capped at 4 (terminal-panel.tsx:14, :41); panel state after reload is not done

Memory, Skills, Templates, Talk, Workboard, Worktrees
- [x] S2-59 Import one memory per line, dedupe before the cap, keep the off state — feat_memory.rs (~233, ~510, ~610), pm-knowledge store.rs (~195); depends on: —; done when: 1,200 bullets import in two passes and the list shows its total; size: M; source: re6-memory.md — evidence: tests/feat_memory.rs:329 memory_fixes_search_edit_import_and_off_state (1200 lines, 1000 per pass, off state kept); cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-60 Handle a memory deleted in another tab — memory-page.tsx (~201-218); depends on: S2-11; done when: the edit form closes with a friendly message and no internal id is shown; size: S; source: re6-memory.md
- [x] S2-61 Make catalog search filter in Skills — packs-page.tsx (~400-460); depends on: —; done when: "zzzz" shows the empty state; size: S; source: re6-skills-templates.md — evidence: skills/logic.ts:81-94 word filter; skills/logic.test.ts:59; vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-62 Use a unique staging folder per plugin install and confirm same-name replacement — pm-engine skills.rs (~676, ~847); depends on: —; done when: two installs at once both succeed and a same-name install asks first; size: S; source: re6-skills-templates.md — partial: a same-name install from another source is refused (pm-engine skills.rs:1285 test); the UI does not offer Replace yet, and marketplace updates must pass the first source string
- [ ] S2-63 Show a real Skills list with per-skill toggle and correct install source labels — packs-page.tsx, polymind_skills.rs (~879, ~920); depends on: —; done when: relative paths say they will be cloned, `~` is expanded, marketplace ids cannot clash with bundled ones; size: M; source: re6-skills-templates.md — partial: an "Own skills" list with switches, `~` paths and id suffixes for marketplaces are done; the relative-path label is not checked
- [x] S2-64 Make a Talk interrupt silent and the transcript scroll — talk store.ts (~242, ~419, ~689), talk-page.tsx, talk.css; depends on: —; done when: an early interrupt shows no red alert, the transcript auto-scrolls, 375 px has no overflow; size: S; source: re6-talk.md — evidence: talk/store.ts:295-297 a gateway abort counts as an interrupt; vitest@5.1.2 run 738 passed at f2d94964
- [x] S2-65 Roll back failed Talk settings and prefer on-device voices — talk store.ts (~184-195), logic.ts (~213-222); depends on: —; done when: a failed save restores the old value and "Best available" picks an on-device voice; size: S; source: re6-talk.md — evidence: talk/store.ts:233-241 reloads saved settings after a failed save; talk/logic.ts:249 prefers on-device voices, logic.test.ts:171; vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-66 Improve Talk Turkish handling — feat_talk.rs (~38, ~219, ~519-556); depends on: —; done when: "Günaydın" picks a Turkish voice, "2*3=6" is read correctly, truncation over 4,000 characters is reported; size: S; source: re6-real-tts.md — partial: Turkish detection and markdown cleaning are fixed (feat_talk.rs:223, :492); truncation over 4,000 characters is not reported
- [x] S2-67 Record cancelled background runs as cancelled — pm-gateway sched.rs (~363); depends on: —; done when: a stopped run shows "stopped", not Done; size: S; source: re6-workboard.md — evidence: pm-gateway sched.rs:738 a_stopped_run_is_recorded_as_cancelled; feat_automation.rs:1732 stopped_runs_are_not_successes_or_errors; cargo test --workspace --locked 1418 passed at f2d94964
- [x] S2-68 Make "Run now" and "Next run" follow active hours, one row per running run — sched.rs (~300, ~450), feat_automation.rs, feat_access/workers.rs (~22-54); depends on: —; done when: the help text and behaviour match and "Running now" shows one row per run; size: M; source: re6-workboard.md — evidence: tests/feat_automation.rs:433 run_now_follows_the_active_hours; feat_automation.rs:1745 next_run_skips_slots_outside_the_active_hours; workers.rs:166 an_automation_claims_its_own_run_only; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-69 Keep a manual "Run now" from cancelling a one-shot job's scheduled run — pm-gateway sched.rs; depends on: —; done when: test shows the scheduled run still happens; size: S; source: sweep1-reports.md
- [ ] S2-70 Validate worktree branch names and session working folders — feat_system.rs (~602, ~815), sessions.rs (~304), methods/mod.rs (~329, ~355); depends on: —; done when: `@` and `refs/heads/...` names are refused, a missing cwd is refused, a folder cannot be registered twice, no empty folder is left after a failed create; size: M; source: re6-worktrees.md, re6-rpc-chat.md — partial: bad branch names are refused before the disk is touched (tests/feat_system.rs:313) and sessions.create refuses a missing cwd; a folder can still be registered twice (users.rs compares raw paths)
- [ ] S2-71 Fix Worktrees dialogs at 375 px and Enter to submit — worktrees-page.tsx, hub.css; depends on: —; done when: the Remove dialog fits and Enter submits; size: S; source: re6-worktrees.md — partial: the Remove dialog wraps at 375 px and hub.css rows wrap; Enter to submit is not checked

Server contract (pm-ui-server)
- [x] S2-72 Answer malformed frames with an error and bound unknown-method logging — conn.rs (~266-303), methods/mod.rs (~433); depends on: —; done when: a lone surrogate or `{nope` gets an error reply or a close, and log lines cannot be forged (tests); size: S; source: re6-rpc-chat.md, re6-rpc-auth.md — evidence: conn.rs:436 malformed_frames_are_told_apart (lone surrogate, {nope); methods/mod.rs:476 unknown_method_names_cannot_forge_log_lines; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-73 Keep queued input on Stop without a run id — send.rs (~207); depends on: —; done when: queued messages survive a Stop from the phone (test); size: S; source: re6-rpc-chat.md — partial: abort_session keeps the queue unless clear_queued is set (send.rs:318); there is no test
- [x] S2-74 Validate sessions.create and groups.put inputs — sessions.rs (~247-319, ~390, ~550, ~648); depends on: —; done when: wrong types are refused without wiping groups, permissionMode and model are validated the same way on create and patch, an unparsable model gives an error; size: M; source: re6-rpc-chat.md, re6-real-routing.md — evidence: sessions.rs:940 list_params_must_be_lists, sessions.rs:866/877 unknown_model code; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-75 Do not count unauthenticated sockets toward the connection cap — conn.rs (~174-180); depends on: —; done when: 16 idle pre-auth sockets do not stop the real UI from connecting (test); size: S; source: re6-rpc-auth.md
- [ ] S2-76 Cap pre-auth frame size and add a write timeout with a bounded send queue — server.rs (~155-157), conn.rs (~248, ~311); depends on: —; done when: memory stays flat under the big-frame and slow-reader probes (test); size: M; source: re6-rpc-auth.md
- [ ] S2-77 Reply in each client's own language — translate.rs (~73-75); depends on: —; done when: a TR tab stays Turkish after an EN client connects; size: S; source: re6-rpc-auth.md — partial: RPC replies follow each connection's language (translate.rs:1600 test); broadcast events (hub.rs) still use one language
- [ ] S2-78 Explain the connection-cap lockout and ignore non-loopback gateway URLs — gateway-connect-errors.ts, startup-settings.ts (~186); depends on: —; done when: close 1013 shows "too many windows" with Retry and `#gatewayUrl=wss://...` to a remote host is ignored; size: S; source: re6-rpc-auth.md
- [ ] S2-79 Restrict file paths for meetings, files.open and files.reveal to known locations — feat_meetings.rs (~855), polymind_studio.rs (~931-1002); depends on: —; done when: system files are refused without revealing whether they exist, `.html` is not openable; size: M; source: re6-rpc-polymind.md
- [ ] S2-80 Align meetings upload size with the frame limit — conn.rs (~23), feat_meetings.rs (~68), meetings-page.tsx; depends on: —; done when: a 30 MB file uploads in chunks or gets a clear error, never a 1006 close; size: M; source: re6-rpc-polymind.md
- [ ] S2-81 Refuse private-network webhook URLs, too-frequent cron and unknown memory project ids — feat_channels.rs (~417), feat_automation.rs, polymind_studio.rs (~867); depends on: —; done when: a link-local webhook URL, a per-second cron and a ghost project id are refused (tests); size: S; source: re6-rpc-polymind.md
- [ ] S2-82 Stop shipping source maps and build-input files — UI dist build; depends on: S0-07; done when: the bundle has no `.map` files or `.build-inputs.json`; size: S; source: re6-rpc-auth.md, re6-mac-app.md

Access, Devices, Secrets, Accounts, Routing
- [ ] S2-83 Close a revoked phone's live session and refuse calls from unknown device ids — feat_access/remote.rs (~133), conn.rs (~137-145) `effective_principal`, FakeRemote; depends on: S0-13; done when: after Revoke any call from that device fails and its socket closes, in demo and real stack (test); size: M; source: re6-remote-manage.md, re6-rpc-remote.md — partial: conn.rs:308 refuses calls from a revoked device with device_revoked and closes the socket; there is no test in demo or real stack
- [ ] S2-84 Decline a revoked phone's pending confirmations — remote.rs, methods/approvals.rs (~221-288); depends on: S2-83; done when: revoke during a pending confirmation closes the dialog with a toast and Allow is impossible; size: S; source: re6-remote-manage.md — partial: revoke declines the phone's pending confirmations and the toast says so (access/remote-section.tsx:676); no test for revoke during a pending confirmation
- [ ] S2-85 Limit phone file access to registered projects — feat_ide.rs (~170-195) `scope()`, files.rs (~40-52), methods/mod.rs (~224-235), pm-engine lib.rs (~377-380); depends on: —; done when: a read-scope phone is denied `ide.file.read` outside registered folders and a chat phone's child session cannot escape (tests); size: M; source: re6-rpc-remote.md
- [ ] S2-86 Strip host diagnostics from what a phone can read — feat_logs.rs (~173-193), council binPath, portals dir; depends on: —; done when: a read phone's `status` returns only ok, version and active runs; size: S; source: re6-rpc-remote.md
- [x] S2-87 Drop `approveDangerous` below the approve scope and type-check remote params — remote.rs (~135-153), wire.rs (~94-102); depends on: —; done when: setting read + approveDangerous then approve leaves the flag off, and `"true"` as a string is refused; size: S; source: re6-rpc-remote.md, re6-remote-manage.md — evidence: tests/remote.rs:704 (flag dropped below approve); feat_access/remote.rs:66 opt_bool refuses a string; cargo test --workspace --locked 1418 passed at f2d94964
- [x] S2-88 Handle "approved elsewhere" and offline in the pairing dialog — remote-dialogs.tsx; depends on: —; done when: approving in another tab closes this dialog with "X is paired", offline shows a clear error with no "new code" button; size: S; source: re6-remote-pair.md — evidence: access/remote-dialogs.tsx:351-354 offline shows errNotConnected with no retry; :527 approved elsewhere shows success and Close only
- [ ] S2-89 Make Devices "Disconnect" match its wording — feat_logs.rs (~377-384), clients.rs, devices strings; depends on: O-11; done when: the owner's decided behaviour is implemented and the dialog says exactly that; size: S; source: re6-devices.md
- [ ] S2-90 Use a stable device id and remove disconnected rows at once — early-gateway.ts, gateway-store.ts, clients.rs, devices page; depends on: —; done when: an alias survives reload, a second tab lists every screen, a closed client disappears at once; size: M; source: re6-devices.md, re6-rpc-auth.md
- [x] S2-91 Close stale Secrets dialogs and stop Replace from re-creating a deleted key — secrets-page.tsx (~127-145), feat_system.rs (~408); depends on: S2-11; done when: a delete in another tab closes or warns, no silent re-create; size: S; source: re6-secrets.md — evidence: secrets/logic.test.ts:58 Replace after delete refused; tests/feat_system.rs Replace after delete gives not_found; vitest@5.1.2 run 738 passed at f2d94964; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-92 Refuse duplicate key labels, custom endpoint ids and preset slugs — pm-router lib.rs (~315, ~513), polymind_accounts.rs (~181, ~623); depends on: —; done when: a second add with the same id gives "already exists" (tests); size: S; source: re6-accounts.md, re6-routing.md — partial: duplicate preset slugs are refused (tests/accounts.rs a_new_preset_does_not_replace_a_saved_one_and_numbers_are_checked) and the Local form asks before replacing a custom id; duplicate key labels are not covered
- [x] S2-93 Make preset routing toggles override global routing — pm-router routing.rs `merge_prefs` (~83-114); depends on: —; done when: a preset with "Allow fallbacks" falls back when the global setting is off (test); size: S; source: re6-routing.md — evidence: pm-router tests.rs a_preset_can_turn_fallbacks_back_on; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-94 Validate model and provider refs at save time and name the blocking filter — polymind_accounts.rs (~496, ~598, ~626), routing.rs (~116), translate.rs (~234); depends on: —; done when: unknown refs are refused, `Groq` normalizes to `groq`, "no usable model" names the filter; size: M; source: re6-routing.md, re6-rpc-polymind.md — partial: provider lists are normalised (tests/accounts.rs routing_provider_lists_are_normalised) and "not available" says why; unknown refs are not refused at save time
- [ ] S2-95 Revert a provider switch when saving fails and handle a deleted preset — accounts store setEnabled, routing-tab.tsx (~201-224); depends on: —; done when: the toggle reflects the saved state and deleting a preset in use warns; size: S; source: re6-accounts.md, re6-routing.md
- [ ] S2-96 Apply the owner's decision on price-based routing filters — routing UI and pm-router prefs; depends on: O-07; done when: the filters are removed or renamed per the decision and no "rate"/price wording remains; size: S; source: re6-accounts.md, re6-routing.md — partial: the routing editor has no price sort or filters (accounts/routing-tab.tsx:14); the prefs still carry maxPrice fields and O-07 is open

Phone web client
- [ ] S2-97 Fix the phone chat scroll container and code block contrast — apps/ui/ui/src/remote css (remote.css ~39, ~81-83); depends on: S0-07; done when: new replies land at the newest message and code in user bubbles passes contrast in both themes; size: S; source: re6-phone-ui.md
- [x] S2-98 Send a 401 on refresh to Sign in and keep pinned computers while the relay is down — computers.ts (~60-81), app.ts; depends on: —; done when: a fresh relay database leads to Sign in and offline shows the computer as Offline; size: S; source: re6-phone-ui.md — evidence: remote/qa-re6.test.ts:37 (refused refresh signs out) and :69 (pinned computers kept, offline); vitest@5.1.2 run 738 passed at f2d94964
- [x] S2-99 Park a tab that lost the connection to another tab — reconnect.ts (~83, ~111); depends on: —; done when: a second tab leaves the first in a stable "use here" state; size: S; source: re6-phone-ui.md — evidence: remote/qa-re6.test.ts:28 the losing tab stays parked; vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-100 Handle NOT_PAIRED by code and let Back leave a failed pair page — chat.ts, approvals.ts, pair.ts, shell.ts; depends on: —; done when: an unknown `#/c/<id>` shows "not paired" and Back works; size: S; source: re6-phone-ui.md
- [ ] S2-101 Sync removal both ways between desktop and phone — pm-remote, phone app; depends on: S2-83; done when: each side shows the removal within about 10 s; size: M; source: re6-phone-ui.md — partial: the desktop syncs revocations from the relay at most every 60 s (pm-remote control.rs); not within 10 s, and the phone side is not checked

Usage, Updates, Mac app, Shell
- [ ] S2-102 Load Usage on connect and handle offline lazy routes — pages/usage/route-loader.ts, debug/logs/usage routes; depends on: —; done when: opening `/usage` directly fills the counters and `/debug` offline shows an offline state; size: S; source: re6-usage-logs.md, re5-ops.md — partial: opening /usage directly loads (pages/usage usage-page-state.ts); the /debug offline state is not done
- [ ] S2-103 Validate date ranges and record stopped runs separately in Usage — view-controls.tsx, feat_usage.rs; depends on: —; done when: start after end is swapped or refused, stopped runs have their own count; size: S; source: re6-usage-logs.md
- [x] S2-104 Keep the update popup off the composer and make it keyboard-safe — polymind/update/update-toast.tsx, update.css; depends on: —; done when: Send is clickable at 1280 and 375 px in every state, Esc closes the popup, focus returns, the running-tasks dialog traps focus; size: M; source: re6-updates.md, re6-a11y.md, re6-mac-app.md — evidence: update/update-toast.tsx:79 Esc, update/popup-focus.ts focus return, shell-wave2.test.ts:136; popup moved to the top right (update.css); vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-105 Release notes per locale — pm-ui-server update.rs (~27-30), release.yml RELEASE_BODY format; depends on: —; done when: `latest.json` notes carry EN and TR sections and a TR user sees TR notes; size: S; source: re6-updates.md
- [ ] S2-106 Fix the Mac window lifecycle and the tray switch — apps/desktop/src-tauri/src/lib.rs (~235-275), runtime.rs (~211-216); depends on: O-08; done when: close behaves as the owner decided, window size is remembered, the origin is stable when port 17890 is busy, the tray switch works without the remote link; size: M; source: re6-mac-app.md — partial: close hides when the switch is on (lib.rs:353 hide_on_close), ports 17891-17899 are tried first, the tray switch works without the phone link; window size is not remembered and O-08 is open
- [ ] S2-107 Show a not-found page for unknown agents and fix routes — pages/chat agent resolution, app-route-paths.ts; depends on: —; done when: `/chat/does-not-exist` and `/dashboard/zzz` show not-found and `/settings` opens Settings; size: S; source: re6-shell-nav.md, re6-dashboard.md — partial: /settings and /dashboard redirect (polymind/shell/settings-route.test.ts); /chat/does-not-exist and /dashboard/zzz have no not-found page
- [ ] S2-108 Make the command palette and shortcuts complete — command-palette files, keyboard-shortcut-contract.ts; depends on: —; done when: ⌘K opens Search, "council" finds the page, every shortcut listed works, ⌘⇧S does not create several sessions; size: M; source: re6-shell-nav.md — partial: Polymind pages are found in the palette (palette-pages.test.ts), Compose is used once, missing panels are hidden from the shortcuts list; ⌘K and ⌘⇧S are not checked

Meetings, Calendar, Studio, Automation, Channels, Dashboard, Local, Accessibility, Performance
- [x] S2-109 Fix recording state on disconnect and double Stop — meetings/record-global.tsx, record-panel.tsx; depends on: S2-09; done when: a lost server freezes the timer with "connection lost" and a double Stop shows no error; size: M; source: re6-meet-record.md — evidence: meetings/record-global.tsx:21-39 timer freezes on lost connection, :23 stopInFlight guard; vitest@5.1.2 run 738 passed at f2d94964
- [x] S2-110 Block transcript edits while recording and send action items as per-item updates — meetings-page.tsx (~668-670, ~1241), feat_meetings.rs update; depends on: —; done when: two fast toggles both persist and an edit during recording cannot drop segments (tests); size: M; source: re6-meet-record.md, re6-meet-transcript.md — evidence: feat_meetings.rs:1094 MEETING_RECORDING; tests/feat_meetings.rs:310 action_items_change_one_at_a_time_and_two_clients_keep_both_changes; cargo test --workspace --locked 1418 passed at f2d94964
- [x] S2-111 Use the local date and summary language in meeting exports — feat_meetings.rs (~1169-1242); depends on: —; done when: a 01:30 local meeting exports the local date, TR exports have Turkish headings, file names lowercase non-ASCII letters; size: S; source: re6-meet-transcript.md, re6-real-meeting-file.md — evidence: feat_meetings.rs:1993 exports_use_the_local_date_and_the_ui_language; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-112 Show summary progress, cancel, and a labelled fallback summary — feat_meetings.rs (~71-137, ~523-747), meetings-page.tsx; depends on: —; done when: a chunked summary shows "part 3/9", can be cancelled, and a heuristic summary is labelled; size: M; source: re6-real-meeting-file.md, re6-meet-record.md
- [ ] S2-113 Lock calendar createMeeting per event and show hidden events — feat_calendar.rs (~827, ~889-925), calendar-panel.tsx; depends on: —; done when: 3 concurrent calls create 1 record and a cap shows "N more"; size: S; source: re6-calendar.md — partial: the server locks per event (tests/feat_calendar.rs:262) and returns total and truncated; the page does not show "N more"
- [x] S2-114 Route calendar and detection "Record" through the consent dialog — record-detect.ts, rec.rs (~790), calendar-panel.tsx (~216); depends on: —; done when: without consent the dialog opens first; size: S; source: re6-meet-record.md, re6-calendar.md — evidence: meetings/record-start.ts:15 startRecordingWithNotice, used by record-detect.ts:9 and calendar-panel.tsx:27
- [x] S2-115 Ignore imported MCP autoApprove lists and escape bidi in the command review — pm-mcp config.rs (~218), mcp-panel.tsx, polymind_studio.rs (~142); depends on: —; done when: an imported destructive tool needs a confirm and U+202E is shown visibly (tests); size: M; source: re6-studio-mcp.md — evidence: polymind_studio.rs:1113-1130 (U+202E shown escaped, imported autoApprove emptied); cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-116 Add a short MCP start timeout and keep Stop available while starting — pm-mcp lib.rs (~32), mcp-panel.tsx; depends on: —; done when: a hanging server errors within seconds and can be switched off; size: S; source: re6-studio-mcp.md — partial: interactive MCP actions wait at most 10 s (pm-mcp lib.rs:36) and Remove stays enabled; switching off a server that is still starting is not checked
- [x] S2-117 Keep Once automation history and guard the editor — schedule-sentence.ts, feat_automation.rs (~600-631), view-detail.tsx; depends on: —; done when: a past Once job keeps a "Ran once" record; size: M; source: re6-automation.md — evidence: automation/strings.ts:99 ranOnce; tests/feat_automation.rs:327 keeps the one-time job with its run; cargo test --workspace --locked 1418 passed at f2d94964
- [ ] S2-118 Show new automations at once and fix the delivery form — sidebar automations, view-delivery.tsx, cron decimal.ts; depends on: —; done when: a new job appears without reload, "1,5" works in TR, a never-firing cron is refused; size: M; source: re6-automation.md, re5-ops.md — partial: "1,5" is read as 1.5 (lib/cron/decimal.ts) and a never-firing cron is refused (feat_automation.rs:297); a new job showing without reload is not checked
- [ ] S2-119 Show the one-time webhook secret in view and channel failure details — channels-page.tsx; depends on: S2-20; done when: the secret panel is in the viewport with Copy focused and a failed test shows its reason; size: S; source: re6-channels.md, re5-ops.md — partial: the secret panel shows in its row and takes focus (channels-page.tsx:198), and a failed test shows its reason; focus goes to the panel, not to Copy
- [ ] S2-120 Close the deferred channel pairing gaps — pm-gateway channels.rs (`allow_from` by stable id, `*` semantics); depends on: —; done when: allow lists match sender ids, not names, and `*` warns (tests); size: S; source: security-2026-12-21.md (finding 18) — partial: the channel form warns about "*" (channels/logic.ts:102); allow lists still match names, not stable sender ids
- [x] S2-121 Show the dashboard setup nudge and load once per connect — dashboard-page.tsx, systems-page.tsx, feat_system.rs; depends on: S1-24; done when: zero free models shows the nudge and one overview request is sent per open; size: S; source: re6-dashboard.md — evidence: dashboard/logic.ts:30 needsSetupNudge, logic.test.ts:123; common/rpc-loader.test.ts:31 one load per ready edge; vitest@5.1.2 run 738 passed at f2d94964
- [ ] S2-122 Fix local setup wizard validation and the Whisper port — setup-page.tsx, auth.rs (~105), pm-local whisper.rs (~11); depends on: —; done when: a bad key says "invalid key", Whisper does not default to 8080, the install card shows the real 5-minute expiry with no "Always allow"; size: S; source: re6-local-setup.md, re6-real-local.md — partial: key checks give form messages, the install card shows the gate's expiry and offers only allow-once (translate.rs:1593); Whisper still defaults to 8080
- [ ] S2-123 Fix the dark-mode focus ring, session rename and focus return — accent-contrast.ts, chat-pane-header.ts (~659), app-shell-chrome.ts; depends on: —; done when: the ring is at least 3:1 on dark buttons, Enter on "Rename session" opens the input, focus returns to the drawer trigger; size: M; source: re6-a11y.md — partial: the dark ring reaches 3:1 and focus returns to the drawer trigger (shell/a11y-shell.test.ts:42, :66); Enter on "Rename session" is not fixed
- [ ] S2-124 Fix the chat header and Usage page memory leaks — chat-pane-header.tsx, portaled-hovercard.ts, usage-page.tsx; depends on: —; done when: heap is flat after 40 session switches and 8 Usage visits (measured); size: M; source: re6-perf.md
- [ ] S2-125 Run the S2 exit click-through — all areas; depends on: all other S2 tasks; done when: the exit check passes and the findings list (if any) is added as new tasks; size: L (split per area when started); source: ROADMAP_HISTORY.md
- [ ] S2-126 Fix the service worker registration error in the demo server — apps/ui/ui service worker registration; depends on: —; done when: the demo server no longer logs 'An unknown error occurred when fetching the script' on every page load (seen in an embedded browser); Chrome and the desktop app are checked too; size: S; source: fixwave2 (manual check)
- [ ] S2-127 Show media-only providers in Accounts as "Studio only, no chat models" — pm-types ProviderConfig or the server catalog flag, accounts/provider-text.ts, setup-page.tsx; depends on: —; done when: fal, Replicate, Runway and ElevenLabs show that label with Turkish descriptions, and the setup wizard does not list them as chat providers; size: M; source: fixwave2 (media and catalog)
- [ ] S2-128 Drop costUsd from media answers and list Pollinations in the key steps — crates/pm-ui-server/src/methods/polymind_studio.rs (media_generate, media_jobs, key_setup); depends on: —; done when: a test shows no costUsd in either answer (use pm_media::jobs_json) and Pollinations in the "no model ready" list (use util::setup_info); size: S; source: fixwave2 (media and catalog)
- [ ] S2-129 Remove the price fields from the media types — pm-types MediaJob.cost_usd, MediaModelInfo.price_hint; depends on: S2-128; done when: the fields are gone, the owner approved the contract change and ARCHITECTURE.md notes it; size: S; source: fixwave2 (media and catalog)
- [ ] S2-130 Use the Turkish local catalog notes — crates/pm-local/src/recommend.rs (note_tr, license_tr), local/strings.ts catalogText; depends on: —; done when: the local page reads noteTr and licenseTr and the English-keyed map is gone; size: S; source: fixwave2 (media and catalog)
- [ ] S2-131 Map the new server codes in Worktrees and Templates — worktrees/logic.ts, strings.ts, templates/logic.ts errorKey; depends on: S2-01; done when: GIT_FAILED, GIT_TIMEOUT, PERMISSION, GIT_BUSY, UNKNOWN_REF, EXISTS, CANNOT_CREATE, MAIN_CHECKOUT, PICK_BRANCH, BRANCH_NOT_MERGED, branchErrorCode, folder_gone and not_found have EN and TR text (tests); size: S; source: fixwave2 (system server)
- [ ] S2-132 Show the new chat server codes in the UI — chat and settings UI; depends on: S2-01; done when: error kind payment_required, the detail codes attachment_*, session_not_found, unknown_model, malformed_request, device_revoked and message_empty, and the notice frame code show translated text, and an exec card shows its title for local installs; size: M; source: fixwave2 (chat server)
- [ ] S2-133 Compare gateway transport errors by code, not text — lib/format-error.ts, session-describe.ts, session-placement-startup.ts, chat-send-queue-runtime.ts; depends on: S2-01; done when: none of them compares the English "gateway not connected" text; size: S; source: fixwave2 (shell)
- [ ] S2-134 Replace the remaining offline "not available on this gateway" texts — memory, council, secrets, local, setup, worktrees, templates, skills, channels and Talk pages; depends on: —; done when: each page says "Connecting to Polymind…" while disconnected; size: M; source: fixwave2 (panels)
- [ ] S2-135 Finish the Turkish wording leftovers — apps/ui/polymind/tr-overrides.json, studio/i18n.ts, memory/strings.ts, channels/strings.ts; depends on: —; done when: tr-overrides.json has the Sunucu, Sunucu ayarları, Başlangıç saati and Vazgeç rows, no page uses "İptal" for Cancel, channel rows show Turkish built-in agent names, and the demo release notes and the /setup mobile header are Turkish; size: S; source: fixwave1 (channels, secrets), fixwave2 (shell, studio)
- [ ] S2-136 Add a way to undo an update "Later" — crates/pm-ui-server/src/methods/polymind_system/update.rs, accounts/update-card.tsx; depends on: —; done when: the card can undo "Later" (test on the server method); size: S; source: fixwave2 (panels)
- [ ] S2-137 Keep the update warning above open modals — polymind/update; depends on: S2-104; done when: the warning is visible over an open modal (a `<dialog>` or a shared modal layer); size: S; source: fixwave1 (studio and updates #6)
- [ ] S2-138 Record the real method in debug.call — feat_logs.rs; depends on: —; done when: the log row names the called method (test); size: S; source: fixwave1 (shell), fixwave2 (shell)
- [ ] S2-139 Record stopped automation runs from the engine's own outcome — pm-gateway sched.rs, feat_access/workers.rs; depends on: —; done when: the scheduler uses Engine::run_headless_outcome and no longer matches runs by chat title (test); size: S; source: fixwave1 (automation), fixwave2 (chat server)
- [ ] S2-140 Fix the automation editor leftovers — automation pages; depends on: —; done when: "Runs in" lists no run sessions, Edit shows the saved model, and the "already running" notice goes away; size: M; source: fixwave1 (automation BUG 4, 5, 7a)
- [ ] S2-141 Fix the Workboard leftovers — workboard-page.tsx, feat_automation.rs; depends on: —; done when: a failed delivery shows as failed, Run now on a paused job is refused or explained, cards show a readable schedule, and dates carry the year when needed; size: M; source: fixwave1 (automation)
- [ ] S2-142 Give council errors stable codes and fix the inbox council approval labels — polymind_council.rs, council/errors.ts, inbox; depends on: —; done when: the UI matches council errors by details.code and inbox council cards show no "Always allow here" or "New session"; size: S; source: fixwave1 (chat engine and council)
- [ ] S2-143 Give edit-review approvals their own history kind — translate.rs, approvals schema, approval card; depends on: —; done when: a diff approval is not recorded as Plugin; size: S; source: fixwave1 (chat engine and council)
- [ ] S2-144 Translate the phone's approval warning and confirmation arguments — translate.rs; depends on: —; done when: warningText and the confirmation arguments follow the device language (test); size: S; source: fixwave1 (remote)
- [ ] S2-145 Fix the remaining phone page findings — apps/ui/ui/src/pages/remote; depends on: S0-07; done when: re6-phone-ui items 4, 5, 10, 11, 12, 14, 16, 17, 20, 21 and 24 are fixed or added as tasks, and sign-out says when the relay was not told; size: M; source: fixwave1 (remote)
- [ ] S2-146 Handle a null permissionMode in the remote method policy — policy.rs; depends on: —; done when: a test covers a null permissionMode sent by a phone (rpc-remote B5); size: S; source: fixwave1 (remote)
- [ ] S2-147 Refuse invisible characters in keys on the server and split its key errors — auth.rs keys.add, valid_key; depends on: —; done when: U+200B to U+200D, U+2060 and U+FEFF are refused, and too long and spaces get separate errors (tests); size: S; source: fixwave1 (secrets and local)
- [ ] S2-148 Show less of short keys — pm-router state.rs mask_key; depends on: —; done when: a short key shows only its last few characters (test); size: S; source: fixwave1 (secrets and local)
- [ ] S2-149 Use one default port for llama.cpp — pm-router local.rs and the other local defaults; depends on: —; done when: one default is used everywhere and it does not clash with Whisper (see S2-122); size: S; source: fixwave1 (secrets and local)
- [ ] S2-150 Keep the setup wizard state on Back and reload — setup-page.tsx; depends on: —; done when: Back and reload keep the chosen provider and step; size: S; source: fixwave1 (secrets and local)
- [ ] S2-151 Check channel model refs and keep subscription models out of public bots — channels page model picker, feat_channels.rs; depends on: —; done when: an unknown model ref is refused on the server, and a public bot cannot pick a subscription CLI model without a warning; size: S; source: fixwave1 (channels UX 8, UX 9)
- [ ] S2-152 Fix the chat stop leftovers — chat pane; depends on: —; done when: Esc stops a streaming reply, and a stopped reply always shows the Stopped marker, also when its text was fully delivered; size: S; source: fixwave1 (chat-basic 8 and 9)
- [ ] S2-153 Fix the chat attachment leftovers in the composer — chat composer; depends on: —; done when: the size toast names the file, a file that only claims to be an image is refused, and the count limit is checked before sending; size: S; source: fixwave1 (chat-files)
- [ ] S2-154 Do not read a message that starts with a path as an unknown command — lib/chat/commands.ts; depends on: —; done when: "/tmp is full" is sent as a message while "/foo" is still caught (test); size: S; source: fixwave2 (chat UI)
- [ ] S2-155 Record meeting summary tokens and show meeting jobs in Studio — feat_meetings.rs, Studio; depends on: —; done when: a summary records its tokens in Usage and its job is listed in Studio; size: M; source: fixwave1 (meetings)
- [ ] S2-156 Fix the media panel leftovers — studio/media-panel.tsx; depends on: —; done when: each media type keeps its own prompt, gallery items can be deleted and retried, one type's error does not block Generate for another, and the language can be chosen; size: M; source: fixwave1 (studio)
- [ ] S2-157 Fix the MCP panel leftovers — studio/mcp-panel.tsx; depends on: —; done when: a server can be edited in place, the Filesystem folder is checked, and the keyboard flows work; size: M; source: fixwave1 (studio)
- [ ] S2-158 Hide the fake head of a repository with no commits — worktrees page, feat_system.rs; depends on: —; done when: the main row of an empty repository shows "no commits yet", not 00000000; size: S; source: fixwave2 (system server, worktrees UX 13)
- [ ] S2-159 Focus the calendar rename field after it is in the page — meetings/calendar-sources.tsx; depends on: —; done when: it uses focusWhenConnected (access/logic.ts) instead of one queueMicrotask, and Esc works right after opening; size: S; source: fixwave2 (panels)
- [ ] S2-160 Keep pm-store's account key prefix equal to pm-router's — pm-store migration v4, pm_router::KEYS_PREFIX; depends on: —; done when: a test in a crate that sees both fails if they differ; size: S; source: fixwave2 (system server)
- [ ] S2-161 Click through the fix-wave UI changes that were only unit-tested — all areas in the fixwave1 and fixwave2 UNVERIFIED lists; depends on: S0-12; done when: each listed item is seen working in the running app (TR and EN, 1280 and 375 px) or reopened as a task; size: L (split per area); source: fixwave1, fixwave2 (UNVERIFIED)

## S3 — Core promise: free APIs that keep working

Goal: long tasks finish on free tiers. The router knows each key's headroom, repairs weak tool calls, hands a run to
the next model without losing work, and the catalog grows with verified free APIs.
Exit check: a 40-step coding task on a real repo finishes using only free models across at least 3 providers, with
every handover shown in the route chip, and no failed call caused by a known limit.

Request lanes and quota
- [ ] S3-01 Add purpose and session id to ChatRequest — pm-types, pm-engine, pm-router usage writer; depends on: S1-50; done when: usage rows carry session id and source (chat, council, meeting, automation), tests pass (contract change noted in ARCHITECTURE.md); size: M; source: brainstorm.md, ROADMAP_HISTORY.md
- [ ] S3-02 Keep a quota ledger per key — pm-router, pm-store; depends on: S3-01; done when: per-key request and token windows (minute, day) are updated from responses and from rate-limit headers on success, with tests; size: M; source: brainstorm.md, repos.md (freellmapi, MIT)
- [ ] S3-03 Learn limits from 429s and headers — pm-router; depends on: S3-02; done when: a learned limit overrides the catalog value after two observations and is shown in Accounts; size: M; source: brainstorm.md
- [ ] S3-04 Score Auto candidates by headroom — pm-router routing.rs; depends on: S3-03; done when: a key at 95% of its minute window is ranked after a key at 10% (test); size: M; source: brainstorm.md, repos.md
- [ ] S3-05 Show a free-tier headroom radar (requests and resets only) — Accounts page; depends on: S3-03; done when: each provider shows remaining requests and the reset time, with no money figures; size: S; source: trends.md
- [ ] S3-06 Show rate limits as a calm state with a countdown, plus "Retry now" and "Switch now" — chat run notices; depends on: S1-35; done when: a rate-limited run shows the countdown and both buttons work; size: S; source: brainstorm.md (QoL3), repos.md (opencode, MIT)

Route chip
- [ ] S3-07 Add a route chip on every answer — chat message view, pm-ui-server convert.rs; depends on: S1-36, S3-01; done when: the chip shows model, lane, why it was chosen and what was skipped with reasons; size: M; source: brainstorm.md (QoL2)
- [ ] S3-08 Let the user pin or exclude a model from the chip — chip menu, routing prefs; depends on: S3-07; done when: "Always use for this chat" and "Never use" work and persist; size: S; source: brainstorm.md

Tool-call repair
- [ ] S3-09 Record tool-call validity per model — pm-engine, pm-store; depends on: S3-01; done when: invalid JSON, unknown tool and wrong-argument counts are stored per model; size: S; source: brainstorm.md, repos.md (freellmapi, MIT)
- [ ] S3-10 Repair common broken tool calls — pm-engine tool-call parser; depends on: S3-09; done when: tests show trailing commas, fenced JSON, single quotes and text-embedded calls repaired, and unrepairable calls get one corrective retry; size: M; source: repos.md (freellmapi, MIT; openinterpreter, Apache)
- [ ] S3-11 Add a small-model prompt profile — pm-engine prompts; depends on: S3-09; done when: models under a set size get shorter tool descriptions and fewer tools, measured by token count in a test; size: M; source: repos.md
- [ ] S3-12 Feed tool reliability into routing for agent turns — pm-router; depends on: S3-10, S3-04; done when: a model with a high invalid-call rate is ranked lower for tool turns only (test); size: S; source: brainstorm.md
- [ ] S3-13 Show an agent-readiness badge per model — model picker; depends on: S3-12; done when: models show "good with tools", "limited" or "unknown" from measured data; size: S; source: trends.md

Mid-run handover
- [ ] S3-14 Allow fallback after the first streamed event — pm-router, pm-engine; depends on: S1-35; done when: a mid-stream quota failure continues on the next model with the partial text kept (test); size: L (split: router side, engine side); source: brainstorm.md, ROADMAP_HISTORY.md
- [ ] S3-15 Hand over a run with a state capsule — pm-engine; depends on: S3-14; done when: the next model gets a short capsule (goal, done steps, open files, last tool results) and the handover shows in the route chip; size: M; source: brainstorm.md
- [ ] S3-16 Keep sessions sticky to a model with a handoff note when it changes — pm-router, chat; depends on: S3-15; done when: a chat stays on one model while healthy and shows a note when it moves; size: S; source: repos.md (freellmapi, MIT)
- [ ] S3-17 Make compaction work on small windows — pm-compact, pm-engine; depends on: S3-11; done when: a test matrix at 8K, 32K and 128K windows finishes a scripted 20-step task without overflow; size: M; source: repos.md (caveman, Apache; cline, Apache)

Keys and catalog
- [ ] S3-18 Detect the provider from a pasted key — accounts UI, pm-router; depends on: —; done when: known key prefixes fill the provider, unknown ones ask; the key is never logged; size: S; source: brainstorm.md (QoL1)
- [ ] S3-19 Merge the catalog with models.dev data — catalog tooling script, catalog/providers.json; depends on: S1-08; done when: a script updates context sizes and modalities from models.dev (MIT) and the diff is reviewable; size: M; source: repos.md
- [ ] S3-20 Add a catalog drift check in CI (no keys) — .github/workflows, script; depends on: S3-19; done when: a scheduled job lists base URLs that stopped answering and keyless model lists that changed; size: S; source: brainstorm.md
- [ ] S3-21 Offer a one-click switch to a successor model — catalog `successor` field, picker; depends on: S1-20; done when: a retired model in a preset shows "Switch to X"; size: S; source: trends.md
- [ ] S3-22 Ship signed catalog updates between releases — catalog loader, release workflow; depends on: S3-19; done when: the app accepts a catalog file only with a valid signature from the updater key family and falls back to the bundled one; size: M; source: brainstorm.md, repos.md
- [ ] S3-23 Add a deferred-work queue that runs at quota resets or idle time — pm-gateway scheduler, Workboard; depends on: S3-03; done when: a queued task runs after the named provider's reset and shows in Workboard; size: M; source: brainstorm.md (night-shift queue)
- [ ] S3-24 Add tool search to cut context use — pm-engine; depends on: S3-11; done when: with more than 30 tools, the model gets a search tool and a short list, measured token saving in a test; size: M; source: trends.md, repos.md (goose, Apache)

Free API additions (each: catalog entry, live probe in S1-49, sign-up link only, caveat label; no billing UI)
- [ ] S3-25 Add the new Gemini chat models and Gemma 4 ids — catalog/providers.json (gemini); depends on: S1-49; done when: ids are confirmed by a live listing and carry the data-use note; size: S; source: free-apis.md
- [ ] S3-26 Move Pollinations to its keyed host with an optional key and drop `community/*` ids — catalog, pm-providers; depends on: S1-49; done when: chat, image, speech and transcription use the new host and no community model is listed; size: M; source: free-apis.md
- [ ] S3-27 Add Cloudflare image, speech (aura-2) and transcription (nova-3) models — catalog/media.json, pm-media; depends on: S1-40; done when: each produces one output in a real run; size: M; source: free-apis.md
- [ ] S3-28 Probe OVH keyless image, speech and whisper endpoints and add those that answer — catalog, pm-media; depends on: S1-49; done when: only probed models are listed; size: S; source: free-apis.md
- [ ] S3-29 Add an embeddings lane and OVH, Gemini, Jina, Voyage, Cohere, NVIDIA and Cloudflare embedding models — pm-router (embed kind), pm-knowledge; depends on: S3-01; done when: the knowledge library can embed with any of them and falls back between them; size: L (split: lane, then providers); source: free-apis.md
- [ ] S3-30 Add rerank from Jina, Voyage, Cohere and NVIDIA — pm-knowledge; depends on: S3-29; done when: library search reranks top results when a rerank key exists; size: M; source: free-apis.md
- [ ] S3-31 Add the keyless documentation MCP servers — catalog/mcp.json (AWS Knowledge, Cloudflare Docs, OpenAI Docs, Google Developer Knowledge, Jina); depends on: —; done when: each connects and lists tools in a manual check; size: S; source: free-apis.md
- [ ] S3-32 Add Firecrawl hosted MCP and Firecrawl cloud search — catalog/mcp.json, web search providers; depends on: S3-31; done when: both work with the user's own key or keyless session; size: S; source: free-apis.md
- [ ] S3-33 Add Jina Reader as a keyless web reader and Jina Search — pm-tools web; depends on: —; done when: `web_fetch` can use Jina Reader as an opt-in backend; size: S; source: free-apis.md
- [ ] S3-34 Add Exa and Serper search (Serper labelled trial) — web search providers; depends on: S1-03; done when: both work with a user key; size: S; source: free-apis.md
- [ ] S3-35 Add Deepgram, AssemblyAI and Speechmatics transcription as trial providers — pm-media stt; depends on: S1-03; done when: each is labelled trial and transcribes a sample in a real run; size: M; source: free-apis.md
- [ ] S3-36 Add Azure Speech F0 for speech and transcription — pm-media; depends on: —; done when: TTS and STT work with a user key and region; size: M; source: free-apis.md
- [ ] S3-37 Add Cohere Transcribe and Deepgram Aura speech (trial) — pm-media; depends on: S3-35; done when: each works in a real run; size: S; source: free-apis.md
- [ ] S3-38 Add document parsing: Docling MCP (local), LlamaParse, Cohere Parse — catalog/mcp.json, pm-knowledge import; depends on: —; done when: a PDF imports into the library through each; size: M; source: free-apis.md
- [ ] S3-39 Add OCR.space and MinerU as opt-in OCR with region and terms notes — pm-knowledge; depends on: S3-38; done when: both are off by default and show where data goes; size: S; source: free-apis.md
- [ ] S3-40 Add NVIDIA visual models and AI Horde image (opt-in, privacy warning) — pm-media; depends on: S3-27; done when: AI Horde shows "volunteer workers can see prompts" before first use; size: M; source: free-apis.md
- [ ] S3-41 Add Gemini code execution and Riza as sandboxed code runners — pm-tools; depends on: —; done when: a `run_code` tool uses them with approval; size: M; source: free-apis.md
- [ ] S3-42 Add Semgrep (local), Apify and Qdrant (local) MCP entries — catalog/mcp.json; depends on: S3-31; done when: each installs with a pinned version and connects; size: S; source: free-apis.md
- [ ] S3-43 Add the Alibaba "free quota only" note to the qwen provider — catalog/providers.json; depends on: —; done when: the provider card explains the region and the switch; size: S; source: free-apis.md
- [ ] S3-44 Run the S3 exit check — real repo, owner's stored keys; depends on: all other S3 tasks, O-12; done when: the exit check passes and the route chip log is in the commit message; size: M; source: brainstorm.md

## S4 — Packaging and team hand-off

Goal: a teammate can install, set up and use PolyMind without help, on a signed build.
Exit check: on a clean Mac, a teammate installs the notarised dmg, finishes onboarding and a first task in under
5 minutes; the Windows and Linux installers install and open; updating from the previous release keeps permissions.

- [ ] S4-01 Wire Developer ID signing and notarisation into the release workflow — .github/workflows/release.yml; depends on: O-01; done when: a tag build produces a notarised dmg and `spctl -a -vv` accepts the app; size: M; source: RELEASING.md, re6-mac-app.md
- [ ] S4-02 Verify that permissions survive an update — release builds; depends on: S4-01; done when: updating from one signed build to the next does not ask for microphone, calendar or keychain access again; size: S; source: RELEASING.md
- [ ] S4-03 Fix Info.plist leftovers — Info.plist, entitlements; depends on: —; done when: the unused calendar entitlement is dropped if unused, `LSMinimumSystemVersion` is correct, TR `InfoPlist.strings` is bundled; size: S; source: re6-mac-app.md
- [ ] S4-04 Use macOS menu terms and a monochrome tray template icon — menu.rs, icons; depends on: —; done when: menus follow macOS naming and the tray icon adapts to dark mode; size: S; source: re6-mac-app.md
- [ ] S4-05 Check the Windows installer on a real Windows 11 machine — release artifact; depends on: S0-10; done when: install, first launch, keychain save, a chat, and uninstall work; findings added as tasks; size: M; source: ROADMAP_HISTORY.md, sweep1-reports.md
- [ ] S4-06 Check Windows paths, locale compile and WebView2 behaviour — desktop shell, pm-tools; depends on: S4-05; done when: UNC refusal, long paths and a Turkish Windows locale work; size: M; source: sweep1-reports.md
- [ ] S4-07 Check the Linux AppImage/deb on Ubuntu 24.04 — release artifact; depends on: S0-10; done when: install, Secret Service keyring save (or a clear message when none), a chat and the updater work; size: M; source: ROADMAP_HISTORY.md
- [ ] S4-08 Hide or explain keep-awake off macOS — power.rs, settings UI; depends on: —; done when: the toggle is hidden or says it is macOS-only on Windows/Linux; size: S; source: sweep1-reports.md
- [ ] S4-09 Make the first run reach a finished task within 5 minutes — setup wizard, dashboard; depends on: S1-38; done when: a timed run on a clean profile with one free key reaches a finished answer and a file edit in under 5 minutes; size: M; source: trends.md
- [ ] S4-10 Add a sample project and a demo conversation for an empty install — onboarding; depends on: S4-09; done when: an empty install offers "Try with a sample project" that runs with no key on a keyless or local model, or explains why not; size: S; source: brainstorm.md (QoL7)
- [ ] S4-11 Import keys from environment variables, MCP configs and rules files with a preview — setup wizard, pm-mcp import; depends on: S3-18; done when: a preview lists what will be imported and nothing is saved without confirmation; size: M; source: brainstorm.md (QoL5)
- [ ] S4-12 Show separate validation and test errors in the setup wizard and list extra provider steps — setup-page.tsx, guides.ts; depends on: S2-122; done when: Cloudflare's account-id step is explained; size: S; source: re6-local-setup.md
- [ ] S4-13 Apply the owner's Labs decision to rarely used pages — sidebar, routes; depends on: O-06; done when: the chosen pages move under Labs and the sidebar has the agreed core list; size: M; source: brainstorm.md
- [ ] S4-14 Add "Copy diagnostic report" with keys masked — Settings > About; depends on: S1-27; done when: the report has versions, OS, enabled providers and last errors (redacted) and no key material (test); size: S; source: brainstorm.md
- [ ] S4-15 Add a team pack in `.polymind/` — presets, MCP list, rules, templates, no secrets; depends on: —; done when: a second machine opening the repo gets the shared setup after a confirmation; secrets are never written there (test); size: M; source: brainstorm.md, trends.md
- [ ] S4-16 Write the user guide — docs/USER_GUIDE.md; depends on: S4-13; done when: install, keys, routing, coding, council, meetings and remote are covered in short pages, EN and TR; size: M; source: README.md
- [ ] S4-17 Write a troubleshooting page — docs/TROUBLESHOOTING.md; depends on: S4-14; done when: the top errors from S1 and S2 each have a cause and a fix; size: S; source: re6 reports
- [ ] S4-18 Update README install steps for macOS, Windows and Linux — README.md; depends on: S4-01, S4-05, S4-07; done when: steps match the signed builds and the Gatekeeper workaround is removed; size: S; source: README.md
- [ ] S4-19 Add a licence check to CI — cargo-deny or equivalent, pnpm licence check, THIRD_PARTY_NOTICES.md; depends on: S0-10; done when: CI fails on a GPL/AGPL dependency and notices are regenerated; size: M; source: REMOTE_ACCESS.md (O3)
- [ ] S4-20 Remove the third-party copyright line from the About page where it does not belong — en-about.ts; depends on: O-10; done when: About matches the owner's decision and the notices file; size: S; source: re6-mac-app.md
- [ ] S4-21 Test the update path end to end — release workflow, updater; depends on: S4-01, O-09; done when: an installed lower version updates to a published pre-release test channel or a real release, following RELEASING.md "Testing it"; size: S; source: RELEASING.md
- [ ] S4-22 Write a "if the maintainer stops" note — docs/CONTINUITY.md; depends on: —; done when: it lists how to build, sign with a new key, and self-host the relay; size: S; source: repos.md
- [ ] S4-23 Add a release checklist — docs/RELEASING.md; depends on: S4-21; done when: the checklist covers tests, notes per locale, version check, pre-push check and owner publish; size: S; source: RELEASING.md
- [ ] S4-24 Merge the two memory surfaces into one module and page — pm-ui-server memory methods, memory UI; depends on: S2-60; done when: one set of methods and one page remain, data migrated (test); size: M; source: brainstorm.md
- [ ] S4-25 Add opt-in "agent needs you" signals — sound and OS notification on approval and run end; depends on: —; done when: both are off by default, work when enabled, and never auto-answer; size: S; source: repos.md
- [ ] S4-26 Run the team-ready exit check — clean Mac, Windows, Linux; depends on: all other S4 tasks, O-09; done when: the exit check passes and the timings are in the commit message; size: M; source: this file

## S5 — Remote access phases 2 to 4

Goal: the phone is a real second seat: it gets pushes, approves with context, and the relay can be self-hosted.
Design and acceptance tests: [REMOTE_ACCESS.md](REMOTE_ACCESS.md), section 9.
Exit check: the Phase 2, 3 and 4 acceptance tests in REMOTE_ACCESS.md pass (Phase 3 only if the owner keeps it).

Relay and phase 1 follow-up
- [ ] S5-01 Expose the build SHA in `/healthz` — crates/pm-relay app.rs (~113); depends on: —; done when: `/healthz` returns the SHA set at build time (test); size: S; source: re6-relay-live.md
- [ ] S5-02 Detect the real client IP behind the container proxy — pm-relay util.rs (~77-88), deploy/compose.yml; depends on: —; done when: audit logs show client IPs and five idle sockets from one source do not lock out others (test with forwarded headers from a trusted proxy only); size: M; source: re6-relay-live.md
- [ ] S5-03 Redirect HTTP to HTTPS and send HSTS from the relay — pm-relay app.rs (~84-108); depends on: —; done when: `http://` gives 301 and HSTS is present (test); the Cloudflare zone settings are O-03; size: S; source: re6-relay-live.md
- [ ] S5-04 Return JSON for fallback, 405 and 413 errors and fix relay page language and dark mode — app.rs (~59-72), util.rs, auth.rs; depends on: —; done when: an unknown route gives JSON 404 and a 70 KB body gives 413 JSON; size: S; source: re6-relay-live.md
- [ ] S5-05 Close sockets of phones removed for never finishing pairing — pm-relay; depends on: —; done when: test shows the socket closes on delete; size: S; source: sweep1-reports.md
- [ ] S5-06 Make the first answer win when Approve and Deny overlap on the relay path — pm-remote; depends on: —; done when: a race test resolves to the first answer, never to Approve by default; size: S; source: sweep1-reports.md
- [ ] S5-07 Set the final terms version id — pm-relay config.rs (~109), compose.yml, .env.example; depends on: O-13; done when: `/v1/auth/terms` returns the final id; size: S; source: re6-relay-live.md
- [ ] S5-08 Run the phase 1 acceptance tests against the live relay — REMOTE_ACCESS.md section 9; depends on: O-02, O-04, S2-83..S2-101; done when: all 10 tests pass and results are in the commit message; size: M; source: REMOTE_ACCESS.md
- [ ] S5-09 Implement the nightly relay database backup — deploy (SQLite `.backup`, encrypted with age, off-box copy); depends on: O-15; done when: a restore drill from the backup works on a test VM; size: M; source: REMOTE_ACCESS.md (T5)

Phase 2: push notifications
- [ ] S5-10 Spike Web Push (VAPID) on iOS Home Screen PWAs and Android Chrome — remote-dev; depends on: S5-08; done when: a test push reaches both with the screen locked; size: S; source: REMOTE_ACCESS.md
- [ ] S5-11 Store push subscriptions in the relay — pm-relay (table, endpoints, expiry cleanup); depends on: S5-10; done when: subscribe, unsubscribe and expired-subscription removal are tested; size: M; source: REMOTE_ACCESS.md
- [ ] S5-12 Send push hints from the desktop for approvals and run completion — pm-remote; depends on: S5-11; done when: the payload has only `v`, `k`, `c`, `n` (test on the wire format); size: M; source: REMOTE_ACCESS.md, brainstorm.md
- [ ] S5-13 Coalesce bursts and skip pushes while the phone has a live session — pm-relay; depends on: S5-12; done when: tests show one push per burst window and none with a live session; size: S; source: REMOTE_ACCESS.md
- [ ] S5-14 Stop pushes to revoked phones — pm-relay; depends on: S5-11; done when: a revoked phone receives nothing (test); size: S; source: REMOTE_ACCESS.md
- [ ] S5-15 Add service worker handlers and the approval deep link — apps/ui/ui/src/remote sw.js, routes; depends on: S5-12; done when: tapping the notification opens and resolves the approval; size: M; source: REMOTE_ACCESS.md
- [ ] S5-16 Add notification settings on phone and desktop — phone settings, Access page; depends on: S5-15; done when: per-kind toggles work and are stored; size: S; source: REMOTE_ACCESS.md
- [ ] S5-17 Show approval context on the phone and allow "deny with a note" — phone approvals view, approval protocol; depends on: S5-15; done when: the phone shows tool, arguments summary and diff stats, and a deny note reaches the agent; size: M; source: brainstorm.md
- [ ] S5-18 Add a per-session run digest on the phone (no model call) — phone chat list; depends on: S5-15; done when: each session shows last step, files changed and pending approvals; size: S; source: brainstorm.md
- [ ] S5-19 Add away mode with batched approvals and a "while you were away" card — desktop and phone; depends on: S5-17; done when: low-risk approvals can be batched and the card lists what happened; dangerous ones still need the T4 rule; size: M; source: brainstorm.md
- [ ] S5-20 Run the phase 2 acceptance test — REMOTE_ACCESS.md; depends on: S5-10..S5-19, O-02; done when: it passes on Android and iOS PWAs; size: S; source: REMOTE_ACCESS.md

Phase 3: iOS app (only if the owner keeps it, O-14)
- [ ] S5-21 Spike the Tauri 2 iOS target with snow and the bundled UI — apps/mobile (new); depends on: O-14; done when: a simulator build pairs with a local relay; size: M; source: REMOTE_ACCESS.md
- [ ] S5-22 Store keys in the iOS Keychain with biometry — mobile app; depends on: S5-21; done when: keys need Face ID or Touch ID and a deleted app leaves no usable session after revocation; size: M; source: REMOTE_ACCESS.md
- [ ] S5-23 Add the in-app QR scanner and universal-link pairing — mobile app; depends on: S5-21; done when: both pairing paths work on a device; size: M; source: REMOTE_ACCESS.md
- [ ] S5-24 Add APNs delivery in the relay — pm-relay; depends on: S5-12, O-14; done when: a test notification arrives with only the fixed localized text; size: M; source: REMOTE_ACCESS.md
- [ ] S5-25 Run the method-policy and revocation tests against the iOS client — tests; depends on: S5-22, S5-23; done when: the Phase 1 policy tests pass for iOS; size: S; source: REMOTE_ACCESS.md
- [ ] S5-26 Prepare App Review notes and privacy labels — docs; depends on: S5-25; done when: notes cover account method, no purchases and data use; size: S; source: REMOTE_ACCESS.md

Phase 4: self-hosting
- [ ] S5-27 Add a `single_user` auth mode to the relay — pm-relay config; depends on: —; done when: a relay in this mode needs no GitHub or e-mail sign-in and is documented as single-user (tests); size: M; source: REMOTE_ACCESS.md
- [ ] S5-28 Add a desktop "Relay URL" setting that refuses plain HTTP — pm-remote, Access page; depends on: —; done when: an `http://` URL is refused and a custom `https://` relay works; size: S; source: REMOTE_ACCESS.md
- [ ] S5-29 Build the phone client for a custom origin — vite.remote.config.ts, docs; depends on: S0-07; done when: one documented variable sets the origin and the build passes; size: S; source: REMOTE_ACCESS.md
- [ ] S5-30 Write docs/SELF_HOSTING.md — Compose, systemd, Caddyfile and Cloudflare Tunnel examples, config reference, upgrades, backups; depends on: S5-27, S5-28, S5-29; done when: every config key is documented; size: M; source: REMOTE_ACCESS.md
- [ ] S5-31 Run the stranger test on a clean VM — docs only; depends on: S5-30; done when: following only the docs, a working relay pairs a phone and approves a request in under 30 minutes; size: S; source: REMOTE_ACCESS.md
- [ ] S5-32 Run the S5 exit check — all phases; depends on: S5-20, S5-31, (S5-26 if O-14 keeps iOS); done when: the exit check passes; size: S; source: REMOTE_ACCESS.md
- [ ] S5-33 Check the relay's trusted-proxy setup under Docker and note it in the release notes — crates/pm-relay/deploy/compose.yml, PM_RELAY_TRUSTED_PROXIES; depends on: O-02; done when: audit logs show real client IPs behind the bridge network, and the release notes name PM_RELAY_TRUSTED_PROXIES and the GIT_SHA build arg; size: S; source: fixwave1 (remote)

## S6 — Parity gaps vs OpenRouter, Cline and OpenClaw

Goal: a user moving from OpenRouter, Cline or OpenClaw finds the features they rely on.
Exit check: every row of docs/PARITY.md is "done" or "not doing" with a reason.

- [ ] S6-01 Write the parity matrix — docs/PARITY.md; depends on: S4-26; done when: each OpenRouter, Cline and OpenClaw feature has a row with status and a task id; size: M; source: repos.md, trends.md

OpenRouter
- [ ] S6-02 Add OpenAI Responses, embeddings and completions endpoints to the gateway — crates/pm-gateway; depends on: S3-29; done when: each endpoint passes a compatibility test with the official SDK request shapes (offline); size: M; source: repos.md (freellmapi, MIT), ROADMAP_HISTORY.md
- [ ] S6-03 Add image and audio endpoints to the gateway — pm-gateway, pm-media; depends on: S6-02; done when: `/v1/images/generations` and `/v1/audio/*` route to media providers; size: M; source: repos.md
- [ ] S6-04 Add "Connect an app" that writes client configs for the local gateway — Access/Gateway page; depends on: S6-02; done when: it shows and, after confirmation, writes configs for Claude Code, Codex and Cline pointing at the gateway; size: M; source: repos.md (claude-code-router, MIT)
- [ ] S6-05 Add an OpenAI Responses API provider — pm-providers; depends on: —; done when: a provider using Responses streams text and tool calls (offline tests); size: M; source: ROADMAP_HISTORY.md
- [ ] S6-06 Unify reasoning-effort control across providers — pm-types request, providers; depends on: —; done when: one low/medium/high setting maps to each provider's parameter (tests); size: M; source: repos.md
- [ ] S6-07 Make `@model` and `@preset` mentions work in the composer — chat composer, pm-engine; depends on: —; done when: `@groq` and `@preset-name` resolve and route the turn; size: S; source: brainstorm.md (QoL4)
- [ ] S6-08 Improve custom providers: model auto-discovery, extra headers, several connections of one type — accounts, pm-router; depends on: S2-92; done when: two connections of one type coexist and list their models; size: M; source: repos.md
- [ ] S6-09 Add per-request provider preferences (order, only, ignore, data policy) — routing prefs; depends on: S3-04; done when: a preset can require a "no training on my data" policy and Auto respects it; size: M; source: brainstorm.md (privacy lanes)
- [ ] S6-10 Add a `polymind/fusion` virtual model — pm-router; depends on: S3-04; done when: it asks two models and a third merges, shown in the route chip; size: M; source: repos.md (freellmapi, MIT)
- [ ] S6-11 Add an opt-in response cache on the gateway — pm-gateway; depends on: S6-02; done when: identical deterministic requests are served from cache when enabled (off by default); size: S; source: repos.md
- [ ] S6-12 Verify the Codex app-server provider against a real codex — pm-providers codex_app.rs; depends on: O-12; done when: a real session streams and uses tools; size: M; source: ROADMAP_HISTORY.md
- [ ] S6-13 Fix argument loss for interleaved parallel tool calls in Anthropic streaming — pm-gateway anthropic.rs; depends on: —; done when: per-tool buffering has a test with interleaved deltas; size: S; source: sweep1-reports.md

Cline
- [ ] S6-14 Fork and rewind from any message, with undo of a rewind — sessions, checkpoints; depends on: S2-29; done when: rewind restores chat and files together and can be undone; size: M; source: trends.md, repos.md (idea from claude-code, idea only)
- [ ] S6-15 Discover AGENTS.md, CLAUDE.md, GEMINI.md and `.agents/skills` — pm-engine; depends on: —; done when: files found in the project are listed and loaded with consent; size: S; source: repos.md
- [ ] S6-16 Add a workspace trust prompt — project open flow; depends on: —; done when: an untrusted folder runs no project-defined commands or hooks; size: S; source: repos.md (cline, Apache)
- [ ] S6-17 Add `.polymindignore` — pm-tools file tools, search; depends on: —; done when: ignored paths are not read, listed or sent; size: S; source: repos.md
- [ ] S6-18 Add user hooks compatible with the Claude Code hook format — pm-engine; depends on: S6-16; done when: pre/post tool hooks run, agents cannot edit hook files, tests cover blocking; size: M; source: trends.md, repos.md (format compatibility; claude-code is idea only)
- [ ] S6-19 Add a tree-sitter repo map and a `find_symbol` tool — new crate pm-repomap; depends on: —; done when: the map for this repo builds in under 5 s and the tool finds symbols; size: L (split: map, tool); source: repos.md (aider, Apache), brainstorm.md
- [ ] S6-20 Add LSP diagnostics after edits — new crate pm-lsp; depends on: —; done when: after an edit to a Rust or TS file, diagnostics are fed back to the agent; size: L (split per language); source: repos.md
- [ ] S6-21 Add a git flow: commit message, push and PR with confirmation — pm-tools git, IDE; depends on: —; done when: each step shows a preview and needs a click; size: M; source: repos.md (t3code, MIT)
- [ ] S6-22 Add line comments on agent diffs that go back to the agent — diff view; depends on: —; done when: a comment on a line becomes part of the next turn; size: S; source: repos.md (orca, MIT)
- [ ] S6-23 Add custom modes and subagent roles each with its own model and a parallel cap — pm-engine; depends on: —; done when: a mode file defines prompt, tools and model, and subagents respect a max-parallel setting; size: M; source: repos.md (Roo-Code, Apache)
- [ ] S6-24 Add queue-and-steer while running and a side question — chat; depends on: S2-73; done when: a message sent during a run is queued or steers at the next step, and a side question does not enter the main context; size: M; source: repos.md
- [ ] S6-25 Add a browser tool via a pinned Playwright MCP entry — catalog/mcp.json; depends on: —; done when: the agent can open a page and take a screenshot with approval; size: S; source: repos.md
- [ ] S6-26 Add a context meter by source with steerable compaction — chat header; depends on: S3-17; done when: the meter shows system, tools, files and history parts and "compact now" works; size: M; source: trends.md
- [ ] S6-27 Add spec mode (requirements, design, tasks files) on top of Plan — pm-engine, UI; depends on: —; done when: Plan can write three files and Act works through the tasks list; size: M; source: trends.md
- [ ] S6-28 Add goal mode with a finish check and limits in turns, time and tokens — pm-engine; depends on: S3-15; done when: a run stops at its limit or when its check command passes; size: M; source: trends.md, repos.md
- [ ] S6-29 Add MCP OAuth 2.1 and drop the `npx mcp-remote` bridge — pm-mcp; depends on: —; done when: an OAuth MCP server connects natively (manual check) and SSE servers no longer need mcp-remote; size: L (split: OAuth, transport); source: repos.md, trends.md
- [ ] S6-30 Add MCP elicitation and progress — pm-mcp, UI; depends on: S6-29; done when: form and URL elicitation show a dialog and progress shows on tool cards; size: M; source: trends.md
- [ ] S6-31 Support the 2026-07-28 MCP spec changes — pm-mcp; depends on: S6-29; done when: the conformance cases listed in the spec pass; size: M; source: trends.md
- [ ] S6-32 Install from the official MCP Registry with hash-checked bundles — Studio MCP; depends on: —; done when: a registry entry installs only after its hash matches; size: M; source: trends.md
- [ ] S6-33 Add Sentry and Vercel MCP entries — catalog/mcp.json; depends on: S6-29; done when: both connect with OAuth; size: S; source: free-apis.md
- [ ] S6-34 Add an agent inbox board of every run with per-provider concurrency caps — Workboard; depends on: S3-01; done when: all runs show with status and caps apply; size: M; source: trends.md, repos.md (paperclip, MIT)
- [ ] S6-35 Store a lesson when a hunk is rejected or a checkpoint restored — pm-engine, memory; depends on: S4-24; done when: the next run in that project sees the lesson, which the user can edit or delete; size: S; source: brainstorm.md
- [ ] S6-36 Add inline completion in the Code view — IDE editor; depends on: —; done when: a small local or free model gives completions that the user accepts with Tab, off by default; size: M; source: repos.md (continue, Apache)
- [ ] S6-37 Support multi-root workspaces — sessions, IDE; depends on: —; done when: a session can have two folders with separate permissions; size: M; source: repos.md

OpenClaw
- [ ] S6-38 Add more channels using official bot APIs only, and a read-only channel mode — pm-gateway channels; depends on: S2-120; done when: one new channel and read-only mode work with tests; size: M; source: repos.md
- [ ] S6-39 Add proactive heartbeat check-ins through channels — pm-gateway; depends on: S6-38; done when: a scheduled check-in sends a summary only when something changed; size: S; source: trends.md
- [ ] S6-40 Offer to save a successful task as a skill — pm-engine, skills; depends on: —; done when: after a finished task the user can save it as a SKILL.md with variables; size: M; source: trends.md, brainstorm.md
- [ ] S6-41 Keep memory as editable Markdown files with a "remembered" card and source link — memory; depends on: S4-24; done when: memories are files the user can edit and each shows where it came from; size: M; source: trends.md
- [ ] S6-42 Add a prompt library with variables and `/name` invocation, plus chat folders, pins and tags — chat sidebar, templates; depends on: —; done when: a saved prompt runs via `/name` and chats can be pinned and tagged; size: M; source: repos.md

## S7 — Beyond: features from the research

Goal: the features that make PolyMind more than the sum of its parts, mostly "weak models, strong checks".
Exit check: each shipped feature has a by-hand success test on a real repo with free keys, recorded in its task.

Evidence before "done" (replaces the old M11 debate plan)
- [ ] S7-01 Require evidence before an agent says "done" — pm-engine; depends on: S6-28; done when: a run ends with a verification record (commands run and results), or says it could not verify; size: M; source: brainstorm.md, ROADMAP_HISTORY.md (M11)
- [ ] S7-02 Ask a model from a different provider to sign off on "done" — pm-engine, pm-council; depends on: S7-01; done when: the critic's verdict shows on the run and a reject reopens the task once; size: M; source: trends.md, brainstorm.md
- [ ] S7-03 Turn a reviewer objection into a failing test that decides — pm-engine; depends on: S7-02; done when: an objection produces a test, and the test result settles it; size: M; source: brainstorm.md
- [ ] S7-04 Add a second opinion on any answer with a disagreement view — chat, catalog `family` field; depends on: S3-07; done when: "Second opinion" asks a model from another family and highlights differences; size: M; source: brainstorm.md
- [ ] S7-05 Let council review diffs inside the approval card — pm-council, approval card; depends on: S7-02; done when: the card shows reviewer notes before Approve; size: M; source: brainstorm.md
- [ ] S7-06 Pick council rosters by model family, headroom and track record — pm-council; depends on: S3-04, S3-12; done when: a roster never has two members from one family when others are healthy; size: S; source: brainstorm.md
- [ ] S7-07 Add a review queue with a pre-review by a second model and risk-ordered hunks — IDE review; depends on: S7-05; done when: hunks are ordered by risk and large diffs get a size warning; size: M; source: trends.md
- [ ] S7-08 Re-run a step with another model from a checkpoint and compare diffs — checkpoints; depends on: S6-14; done when: two diffs show side by side and one can be kept; size: M; source: brainstorm.md

Learning router
- [ ] S7-09 Add a personal eval harness that sets routing quality per task class — new crate pm-eval; depends on: S3-12; done when: a user's saved tasks are rerun on chosen models and scores feed routing (local only); size: L (split: harness, scoring, routing input); source: brainstorm.md
- [ ] S7-10 Add a blind arena with a personal leaderboard — chat; depends on: S7-09; done when: two anonymous answers are shown and the vote feeds the local leaderboard; size: M; source: trends.md, repos.md (open-webui arena: idea only)
- [ ] S7-11 Add a Turkish quality lane to the eval harness — pm-eval; depends on: S7-09; done when: Turkish tasks have their own scores used for TR prompts; size: S; source: brainstorm.md

Meetings loop
- [ ] S7-12 Turn meeting action items into drafts, reminders, tasks and calendar entries — meetings; depends on: S2-110; done when: each item has these actions and nothing is sent without confirmation; size: M; source: brainstorm.md
- [ ] S7-13 Index meetings in the knowledge library with citations and a decision log — pm-knowledge, meetings; depends on: S3-29; done when: "ask my meetings" answers with cited meetings; size: M; source: brainstorm.md, trends.md
- [ ] S7-14 Check summary items against transcript quotes with a second model — meetings; depends on: S7-04; done when: each decision and action shows a supporting quote or a warning; size: S; source: brainstorm.md
- [ ] S7-15 Write a pre-meeting brief from past meetings and project activity — meetings, calendar; depends on: S7-13; done when: an upcoming meeting shows a brief on demand; size: M; source: brainstorm.md
- [ ] S7-16 Add an evidence standup automation that is sent only after confirmation — automation; depends on: S7-01; done when: a daily draft lists real commits and runs and waits for Send; size: S; source: brainstorm.md
- [ ] S7-17 Add speaker labels, meeting templates and cross-meeting search — meetings; depends on: S7-13; done when: speakers are labelled in transcripts where the source allows; size: M; source: repos.md (meetily, MIT)
- [ ] S7-18 Add channel triage that prepares draft replies instead of auto-replying — channels; depends on: S6-38; done when: incoming messages get drafts the user sends by hand; size: M; source: brainstorm.md

Work across models
- [ ] S7-19 Run independent plan steps in parallel across worktrees and models — pm-engine, worktrees; depends on: S6-34; done when: two independent steps run in two worktrees and merge after approval; size: L (split); source: brainstorm.md, repos.md (emdash, Apache)
- [ ] S7-20 Map-reduce large inputs across several providers — pm-engine; depends on: S3-04; done when: a document larger than any free window is summarised by parts across providers; size: M; source: brainstorm.md
- [ ] S7-21 Race two providers for the first token on interactive turns (opt-in) — pm-router; depends on: S3-04; done when: the slower stream is cancelled and both attempts show in the route chip; size: S; source: brainstorm.md
- [ ] S7-22 Add a code mode that runs short scripts over tools to cut round trips — pm-engine; depends on: S3-24; done when: a scripted multi-tool step runs in one turn inside the sandbox rules; size: L (split); source: repos.md (goose, Apache), trends.md
- [ ] S7-23 Add a deep research mode — pm-engine, web tools; depends on: S3-33; done when: a research run produces a cited report and shows its sources; size: M; source: repos.md

Local-first
- [ ] S7-24 Make offline mode a first-class state with a local readiness check — shell, router; depends on: S1-48; done when: with no network, the app says so, routes to local models and hides network-only features; size: M; source: brainstorm.md
- [ ] S7-25 Make llama.cpp server a first-class local runtime — pm-local; depends on: S1-48; done when: install (approved), start and model listing work like Ollama; size: M; source: trends.md
- [ ] S7-26 Improve the local models tab: context slider, Hugging Face pull, unload, out-of-memory message — pm-local, local page; depends on: S7-25; done when: each control works on Ollama; size: M; source: repos.md (LM Studio: idea only)
- [ ] S7-27 Add a local voice loop with push-to-talk and spoken status — Talk; depends on: S1-42, S1-43; done when: a full turn works with local STT and TTS only; size: M; source: trends.md

Workbench
- [ ] S7-28 Add an artifact preview pane for HTML, SVG and Mermaid with versions — chat, pm-artifacts; depends on: —; done when: previews render in a sandboxed frame and versions can be compared; size: M; source: repos.md (LibreChat, MIT)
- [ ] S7-29 Add watched folders and hybrid search to the knowledge library — pm-knowledge; depends on: S3-30; done when: a watched folder re-indexes on change and search combines FTS and embeddings; size: M; source: repos.md
- [ ] S7-30 Add a global quick-ask hotkey — desktop shell; depends on: —; done when: a hotkey opens a small window that answers with the default route; size: M; source: repos.md (cherry-studio selection assistant: idea only)
- [ ] S7-31 Add import from other chat apps, export, and an encrypted local backup — store; depends on: —; done when: export and backup are passphrase-encrypted and restore works; size: M; source: repos.md
- [ ] S7-32 Add a notes area linked to chats and meetings — new page; depends on: S7-13; done when: notes can be created, searched and cited; size: M; source: repos.md
- [ ] S7-33 Add an opt-in local run timeline with optional export to an endpoint the user names — pm-engine; depends on: S3-01; done when: a run can be replayed step by step and nothing is sent unless configured; size: M; source: trends.md, repos.md
- [ ] S7-34 Add issue-to-PR runs from GitHub issues — automation, git flow; depends on: S6-21; done when: a labelled issue starts a run that opens a draft PR after approval; size: M; source: repos.md (OpenHands, MIT)
- [ ] S7-35 Let the agent check its own UI change in a browser and attach a proof bundle — browser tool; depends on: S6-25; done when: a UI task ends with screenshots and a short log; size: M; source: trends.md
- [ ] S7-36 Add phone capture: text, voice and photo inbox — phone client; depends on: S5-20; done when: captures arrive in a desktop inbox and can start a chat; size: M; source: brainstorm.md

## S8 — Hardening and 1.0

Goal: safe to use on real projects by people who did not build it.
Exit check: a fresh security review has no open High; the full QA re-run (same areas as the 60 reports) has no open
High; the 1.0 release is published by the owner.

- [ ] S8-01 Add an OS sandbox for the bash tool on macOS (Seatbelt) with secrets out of reach — pm-tools; depends on: —; done when: commands cannot read the keychain, home dotfiles outside the project or the network unless allowed (tests); size: L (split); source: trends.md, repos.md (openai/codex, Apache)
- [ ] S8-02 Add the Linux (Landlock) and Windows (AppContainer) sandbox backends — pm-tools; depends on: S8-01; done when: the same tests pass on both; size: L (split per OS); source: trends.md
- [ ] S8-03 Add an egress allow-list for sandboxed commands — pm-tools; depends on: S8-01; done when: only listed hosts are reachable from bash; size: M; source: repos.md
- [ ] S8-04 Add shell allow/ask/deny patterns — pm-tools risk; depends on: —; done when: user patterns override the classifier with tests; size: M; source: repos.md (gemini-cli policies, Apache)
- [ ] S8-05 Add per-parameter permission rules and a warning for private data + untrusted input + outbound network in one session — pm-engine; depends on: S8-04; done when: the warning shows when all three are enabled; size: M; source: trends.md
- [ ] S8-06 Show a diff when an MCP server's tools change after approval and run a static scan — pm-mcp, Studio; depends on: S2-115; done when: a changed tool description blocks auto-approval until reviewed; size: M; source: trends.md
- [ ] S8-07 Check skills and plugins before install and pin them to a commit — skills install; depends on: S2-62; done when: install shows a scan result and the pinned commit; size: M; source: trends.md
- [ ] S8-08 Add `secret://` references so keys never enter prompts or files — pm-tools, MCP config; depends on: —; done when: configs can reference secrets and the raw value never reaches a model (test); size: M; source: repos.md
- [ ] S8-09 Redact secrets and personal data before cloud calls, with sensitive projects routed to local only — pm-router; depends on: S6-09; done when: a sensitive project never calls a cloud model and redaction tests pass; size: M; source: brainstorm.md, trends.md
- [ ] S8-10 Close the deferred parts of security finding 15 — pm-engine ask_model, council; depends on: S8-09; done when: forwarding context to a provider outside the session's privacy lane needs approval; size: S; source: security-2026-12-21.md
- [ ] S8-11 Close the deferred parts of security finding 17 — pm-gateway; depends on: —; done when: remaining items in the remediation table are fixed or documented as accepted; size: S; source: security-2026-12-21.md
- [ ] S8-12 Recheck security finding 5 for the current shell — pm-ui-server CSP, tauri.conf.json, capabilities; depends on: —; done when: a note in the review confirms the server CSP and IPC surface with a test; size: S; source: security-2026-12-21.md, sweep1-reports.md
- [ ] S8-13 Decide the MCP server Host check when the gateway binds to LAN and the `mcp_server` default — pm-gateway, pm-types; depends on: —; done when: allowed hosts are configured or LAN binding is documented as unsupported, and the default is the same in code and serde; size: S; source: sweep1-reports.md
- [ ] S8-14 Fuzz the WebSocket protocol and the relay frame parser — pm-ui-server, pm-remote-proto; depends on: —; done when: a fuzz target runs in CI for a set time with no crash; size: M; source: re6-rpc-auth.md
- [ ] S8-15 Run a fresh security review — whole repo; depends on: S8-01..S8-14; done when: a new file in docs/reviews/ has no open High; size: L (split by area); source: security-2026-12-21.md
- [ ] S8-16 Warn when the database was written by a newer schema — pm-store; depends on: —; done when: opening a newer database shows a warning and does not write (test); size: S; source: sweep1-reports.md
- [ ] S8-17 Cap and rotate logs and free finished background jobs — pm-tools bash.rs, misc.rs, logging; depends on: —; done when: logs rotate at a size limit and memory is bounded in a long-run test; size: S; source: sweep1-reports.md, repos.md
- [ ] S8-18 Decode non-UTF-8 web pages and fix remaining document writer issues — pm-tools web.rs, pm-artifacts pptx.rs, ics.rs; depends on: —; done when: tests cover a Latin-1 page, pptx line breaks and mixed UTC/local .ics times; size: S; source: sweep1-reports.md
- [ ] S8-19 Add a choice of data folder and XDG paths on Linux — desktop shell, pm-store; depends on: —; done when: the data folder can be moved and Linux uses XDG directories; size: M; source: repos.md
- [ ] S8-20 Add Homebrew, winget and Flatpak packages — packaging; depends on: S4-26; done when: each installs the signed release; size: M; source: repos.md
- [ ] S8-21 Make the app usable by keyboard only and with a screen reader — whole UI; depends on: S2-123; done when: an audit of the core pages passes with VoiceOver and keyboard only; size: L (split per area); source: repos.md, re6-a11y.md
- [ ] S8-22 Add a CI check that fails on missing Turkish strings — apps/ui polymind/tr-coverage.mts; depends on: S2-06; done when: CI fails when a new English string has no Turkish row; size: S; source: brainstorm.md
- [ ] S8-23 Set performance budgets and check them in CI — UI build, server; depends on: S2-124; done when: bundle size, first paint and memory after 40 sessions have limits that CI checks; size: M; source: re6-perf.md
- [ ] S8-24 Cache hashed assets as immutable and serve compressed files — pm-ui-server server.rs (~259, ~325-363); depends on: —; done when: assets have long max-age and br/gzip encoding; size: S; source: re6-perf.md
- [ ] S8-25 Click through every route and decide core, Labs or remove — UI routes; depends on: S4-13; done when: every route has a decision in docs/PARITY.md and upstream leftovers are removed; size: M; source: brainstorm.md
- [ ] S8-26 Apply the owner's decision on the council execute-plan deploy stage and the two council forms — pm-council, council UI; depends on: O-16; done when: the decision is implemented with tests; size: M; source: brainstorm.md
- [ ] S8-27 Run the full QA re-run over the same areas as the 60 reports — all areas; depends on: S8-01..S8-26; done when: no High finding is open; size: L (split per area); source: QA reports
- [ ] S8-28 Run the 1.0 real-usage check — doctor, a 40-step task, meetings, media, remote; depends on: S8-27, O-12; done when: the S1, S3 and S5 exit checks pass again on the release candidate; size: M; source: this file
- [ ] S8-29 Prepare the 1.0 release candidate — version, notes in EN and TR, checklist; depends on: S8-28; done when: the release checklist (S4-23) passes and a draft release exists; size: S; source: RELEASING.md
- [ ] S8-30 Update this roadmap for after 1.0 — docs/ROADMAP.md; depends on: S8-29, O-09; done when: the status table is final and open ideas move to a post-1.0 list; size: S; source: this file

---

## Blocked on the owner

These need the owner's hands, accounts or decision. Agents do not do them; tasks that depend on them say so.

| Id | What | Unblocks |
|---|---|---|
| O-01 | Developer ID signing: click "Always Allow" for the signing key in the keychain, then provide notarisation credentials as repository secrets | S4-01, S4-02 |
| O-02 | Server (VDS) SSH access or a deploy run: update the relay to current `main` and deploy the phone client | S5-08, S5-20 |
| O-03 | Edge settings for the relay host: always HTTPS, minimum TLS 1.2, HSTS | S5-03 (server side) |
| O-04 | First real sign-in test on the live relay (GitHub and e-mail code) | S5-08 |
| O-05 | Decide how Cerebras is labelled (free, trial or paid) | S1-04 |
| O-06 | Decide which rarely used pages move under Labs | S4-13, S8-25 |
| O-07 | Decide whether price-based routing filters stay (renamed) or go | S2-96 |
| O-08 | Decide Mac close behaviour (hide to tray or quit) | S2-106 |
| O-09 | Publish releases (each push and each publish needs the owner's approval) | S4-21, S4-26, S8-30 |
| O-10 | Decide the copyright lines on the About page | S4-20 |
| O-11 | Decide whether Devices "Disconnect" should block a device | S2-89 |
| O-12 | Keep provider keys stored for real-usage runs (agents never type keys) and approve each real run | S1-50, S3-44, S6-12, S8-28 |
| O-13 | Legal review of the Turkish privacy and terms drafts, controller details, final terms version | S5-07 |
| O-14 | Decide whether the native iOS app (phase 3) stays in scope; if yes, the APNs key and TestFlight account | S5-21..S5-26 |
| O-15 | Decide the nightly relay database backup and its off-box target | S5-09 |
| O-16 | Decide whether to drop the council deploy stage and merge the two council forms | S8-26 |
| O-17 | Decide where the relay code lives (this repository or a separate one) | S5-27..S5-31 if moved |
| O-18 | Mail hosting facts for e-mail sign-in (send limit, SMTP access from the server) | S5-08 |
| O-19 | Windows code-signing certificate (optional; without it SmartScreen warns) | S4-05 (warning only) |

## Not doing, or parked

Each line has a one-line reason. Parked items can come back if the reason goes away.

Not doing (rules of the project)
- Money UI of any kind (usage cost dashboards, prices, credits): the product has no billing or pricing.
- A LAN or team key-sharing gateway and a hosted model proxy: they amount to shared keys.
- Reusing other apps' logins or reverse-engineered free proxies (two such repos are listed in repos.md): against the rules.
- Pollinations `community/*` models: third-party relays behind a first-party name.
- Uploading scores or usage anywhere: no telemetry.

Parked (research ideas)
- Video and music generation providers: no free API exists today (free-apis.md).
- New document writers beyond what chat and meetings need: frozen to keep scope small.
- New relay sign-in methods such as passkeys: wait until push and iOS are settled.
- Generative UI from a component catalog (A2UI): overlaps MCP Apps; renderer licences unchecked.
- MCP Apps (`ui://`) inside chat: after S7-28 gives a sandboxed preview pane; revisit then.
- A2A endpoint and skills over MCP: specs still moving, low demand.
- Shared multi-person rooms over the relay: a new trust surface; the team pack (S4-15) covers most needs.
- Desktop computer use: needs the OS sandbox first and free models lack reliable vision.
- Remote SSH targets: large effort; revisit after 1.0.
- ACP agent and client: protocol still settling; revisit after S6 (Apache spec, code reuse allowed then).
- More UI languages beyond EN and TR: after 1.0, once the TR coverage check exists.
- Themes: low value before 1.0.
- Agent marketplace (lobehub idea): custom licence; the skills catalog covers it.
- Split chats and branching UI (Msty idea): closed source; fork from message (S6-14) covers it.

Parked (free APIs, from free-apis.md)
- Vertex AI express: only new accounts, 90 days, then billing starts.
- Google Cloud TTS: needs billing enabled; overage is charged.
- Bright Data MCP and search: charges a prepaid balance after the free credits.
- Browserbase: card required.
- Modal: billed beyond the allowance.
- E2B and its MCP: card asked on some accounts; MCP archived.
- Upstash: adding a card switches to pay-as-you-go.
- Chroma Cloud: shutting down.
- Inception, Ollama Cloud, Moonshot, Upstage, AI21, Sarvam, Vaaya, Piston: no free tier, ending, or removed.
- Dahl Inference: operator not named; terms unclear.
- Nous Portal, CLoD, Kiro CLI, LangSearch, Ollama web search: base URL, limits or headless use not verified.
- Gladia: training on user data is on by default.
- Linkup and Datalab: require a work or professional e-mail.
- Cartesia and Vercel Sandbox: commercial use needs a paid plan.
- Inworld, Daytona, Mixedbread, Pinecone Inference: small one-time allowance; other providers cover these modalities.
- Speechmatics TTS: covered by Azure F0 and Cloudflare; add only if those fail.
- Azure Document Intelligence F0: two-page cap; weak fit.
- Unstructured and LandingAI: one-time allowance; Docling (local) covers parsing.
- Hosted vector stores (Qdrant Cloud, Zilliz, Pinecone, Weaviate, Cloudflare Vectorize, Neon): the library is local SQLite; revisit if S7-29 needs an external store.
- Cloudflare Browser and Containers MCP: auth model unclear.
- GitMCP: operator and licence not stated.
- The unverified leads in free-apis.md (AMD Token Lab, InferX, Aion Labs, AxForge, Runcrate, Inpherio, Synap, Speka, AIHubMix, ModelScope, SiliconFlow, Baidu Qianfan, Tencent Hunyuan, SCNet, OpenCSG, Gonka Broker): a person must verify terms and limits first.
- Providers already rejected in docs/catalog-audit (GitHub Models, Mistral free API, Hugging Face, Together, Chutes, Venice, DeepInfra, Featherless, AIMLAPI, Targon, Kluster, Puter, ZenMux, LLMGateway, Glama, Stability): see the audit for reasons.

Licence notes for ideas taken from repos.md: zed (GPL/AGPL parts), claude-code (no open licence), open-webui and
lobehub (custom licences), LM Studio and Msty (closed), cherry-studio, khoj, claudecodeui, opcode and chatbox
(AGPL/GPL) are idea sources only. Code may be reused from the MIT and Apache projects named in the tasks, with
notices.
