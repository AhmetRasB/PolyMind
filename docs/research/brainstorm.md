> Date: 2026-12-22. Copied verbatim from the research session scratchpad so roadmap links stay valid; the text below the line is unchanged.
> How it was produced: one AI research agent read the repo docs and parts of the code (router, council, remote, scheduler, catalog) and reasoned from first principles; no web research, nothing run.
> How far to trust it: Medium. Code observations were true for the tree of 2026-12-22 but were not all re-checked; ideas and effort sizes are opinions, not measurements. docs/ROADMAP.md says where each idea landed.

---

# Polymind product brainstorm (first-principles angle)

Date: 2026-12-22. Based on a read of README, ARCHITECTURE, docs/ (ROADMAP, REMOTE_ACCESS, REMOTE_CONTRACTS, MEETINGS_PLAN,
site-facts, security review), `apps/ui/ui/src/app-routes.ts`, `crates/pm-ui-server/src/methods/*`, `pm-router`,
`pm-council`, `pm-remote`, `pm-gateway/src/sched.rs`, `catalog/providers.json`. Nothing in the repo was changed.

## 0. The thesis

Cline + OpenRouter + OpenClaw each assume one thing Polymind's users do not have: a model that is always there.
Their designs are "pick a model, pay, retry on error". Polymind's users have the opposite resource shape:

- **many weak, rationed, unreliable suppliers** (about 50 providers, each with rpm / rpd / tpm / tpd caps, changing weekly),
- **zero marginal cost per extra opinion** (asking a second free model costs quota, not money),
- **one trusted computer** that holds the keys, the code, the meetings and the calendar,
- **one phone** that can reach that computer through an end-to-end encrypted tunnel.

So the product should not be "a router with fallback". It should be a **scheduler and a verifier**:

1. *Scheduler*: treat free quota as a budget with reset times, and plan work against it (what runs now, what runs on
   which lane, what waits for the daily reset, what moves to another model mid-task without losing state).
2. *Verifier*: weak models are fine when their output is checked. Polymind has the three checkers nobody else has in one
   place: other model families (council), the machine itself (tests, build, checkpoints, worktrees) and the human on the
   phone (approvals with context).
3. *Work loop*: meetings, calendar, channels and automations live next to the code. Decisions said out loud can turn into
   tracked work without a SaaS in the middle.

What the code does today, which matters for the ideas below:

- The router is **reactive**. It counts `requests_today` / `tokens_today` per provider (`pm-router/src/state.rs`
  `bump_usage`, shown by `polymind.providers.list`) and the catalog carries `freeTier {rpm, rpd, tpm, tpd}` for 23
  providers, but candidate scoring (`routing.rs` `score` / `cmp_scored`) does not use either. A model is skipped only
  after a 429 puts it in cooldown. Rate-limit headers are parsed only on the error path (`pm-providers/src/http.rs`
  `retry_after_ms`).
- Quality is a **tag heuristic** (`routing.rs` `quality`: +3 for "reasoning", -3 for "small", context window bonus).
  Nothing measured feeds it except TTFT, tokens/sec and error rate.
- "The router never falls back after the first event" (ROADMAP integration notes). A quota death mid-stream ends the run.
- `UsageRecord.session_id` is always `None` and `source` is always "chat" (open item in ROADMAP): the router does not
  know whether a request is an agent turn, a title, a summary or a council member.
- Council has two forms: the engine tool `council` (`pm-engine/src/orchestrate.rs` `council_answers`) and the
  AgentCouncil port (`pm-council`: `Council::discuss`, `PlanExecutor::execute_plan`). Neither is wired to diff approvals.
- Meetings produce `ActionItem {text, owner, due, done, source}`; the only exit is `polymind.meetings.sendActionItems`
  (to a chat). Automations (`Automation`, `Schedule::{Cron, Every, At, Webhook}`, `Delivery`) are a separate island.
- Remote: scopes, `NeverRemote` method table (`pm-ui-server/src/policy.rs`), desktop second confirmation for dangerous
  approvals. Push (Phase 2) is not built, so a phone only helps if the PWA is open.
- Security finding 15 is only partly fixed: `ask_model` / `council` / sub-agents can forward conversation context to any
  configured provider. Several catalog entries say in their own notes that prompts may be logged or used for training.

Constraints respected in every idea: no billing / pricing / credits UI (quota is shown as *requests and tokens left*,
never as money); no unofficial proxies or shared keys; provider keys never leave the computer; uncensored models stay
behind the existing opt-in (`local.showUncensored`); only MIT / Apache / BSD code.

Effort: **S** = up to about a week for one engineer, **M** = two to four weeks, **L** = more than a month.

---

## 1. Thirty feature ideas

### A. The free-tier engine (router becomes a scheduler)

**1. Quota ledger with headroom-aware routing** — effort M
- Problem: users learn a provider's limit by hitting it. Every 429 costs a round trip, a cooldown and often the turn.
- How: add sliding windows per (provider, key, model) for requests and tokens per minute and per day in
  `pm-router/src/state.rs` (next to `usage_today`). Seed limits from `catalog freeTier`, then correct them from what the
  provider says: parse `x-ratelimit-remaining-*` / `x-ratelimit-limit-*` on **successful** responses too (extend
  `pm-providers/src/http.rs`), and learn from each 429. Add `headroom` to `Scored` and sort on it inside `FreeFirst`.
  Estimate the request's tokens before sending (`pm-compact/src/tokens.rs`) so a 30k-token turn is not sent to a model
  with 8k tpm. UI: a small "left today / resets in" bar per provider on Accounts & models and the Dashboard.
- Data: per-key window counters, learned limits, reset times. All local (kv store, like `KV_COOLDOWNS`).
- Risks: limits differ per account and model; the ledger must be advisory (a wrong estimate may only reorder, never
  block). Must stay wording-clean: "requests left", not a cost meter.

**2. Request lanes (know what a request is for)** — effort S/M
- Problem: a strong free model's 50 daily requests get spent on session titles, compaction summaries and heuristics.
- How: finish the open ROADMAP item: add a request context to `ChatRequest` (additive, `#[serde(default)]`):
  `purpose` = interactive | agent_step | background | utility, plus `session_id`. The engine, `pm-compact`, meetings
  summarizer, automations and council set it. Router maps lanes to policy: utility goes to "small/fast" or local models,
  background may wait for headroom, interactive may hedge (idea 6). Also fixes usage attribution (`source` is always "chat").
- Data: none new beyond the field; usage records become meaningful.
- Risks: touches `pm-types` (contract change, additive). Wrong lane = worse answers; keep a per-lane override in routing presets.

**3. Mid-run handoff with a state capsule** — effort M
- Problem: a long agent task dies when the model's quota runs out mid-run. This is the single biggest reason free tiers
  feel like toys for agent work.
- How: in `pm-engine/src/agentloop.rs`, when a turn fails with RateLimited / QuotaExhausted (including after the first
  event), build a capsule: goal, plan and todo state, files touched (from checkpoints), last tool results in compacted
  form (`pm-compact` recoverable compaction already exists), open approvals. Restart the turn on the next candidate with
  the capsule as context instead of the full history when the new model's window is smaller. Show a quiet line in chat:
  "continued on <model> (quota on <model> reset in 3 h)".
- Data: capsule stored with the session; partial stream discarded or kept as a note.
- Risks: partial tool calls must not be executed twice (only hand off at tool boundaries; discard an unfinished tool
  call). Behaviour drift between models; keep the option per session.

**4. Night shift: a deferred work queue tied to quota resets and idle time** — effort M
- Problem: plenty of work does not need to happen now (re-indexing, summaries, evals, large reviews), but today it
  competes with interactive chat for the same quota.
- How: a queue in `pm-gateway/src/sched.rs` (it already has automation runs, active hours, run history). Jobs carry a
  lane and an estimated token need; the runner asks the ledger (idea 1) for a slot, prefers idle time and the period
  after daily resets, and uses keep-awake (`apps/desktop/src-tauri/src/power.rs`) only if the user allowed it. The
  Automation board gets a "Queued" column. The ROADMAP "request queue with visible position" is the same mechanism.
- Data: job table (kind, payload ref, lane, earliest start, status).
- Risks: laptops sleep; jobs must be resumable and never run with wider permissions than the headless restricted profile.

**5. Measured tool-call reliability, plus a repair layer** — effort M
- Problem: many free models emit broken tool calls (bad JSON, wrong argument names, endless loops, edits that do not
  apply). The catalog flag `capabilities.tools: true` says nothing about this.
- How: record per model in `pm-router/src/stats.rs`: tool-call parse failures, schema-invalid arguments, edit-apply
  failures (`pm-tools` edit), repeated identical calls. For agent-step lanes, filter and rank on these. In the engine add
  one repair step before giving up: tolerant JSON repair, one re-ask with the validation error, then fall to the next
  model. For models without native tools, an optional text protocol (fenced tool blocks) in `pm-providers/src/openai_compat.rs`.
- Data: four counters per model, decayed over time like `StatAcc`.
- Risks: repair can hide a bad model; always count the repaired call as a failure in stats.

**6. Hedged first token for interactive turns** — effort S
- Problem: free endpoints have wild latency; the user waits 20 s and then gets a 429.
- How: for the interactive lane only, and only when the ledger shows headroom on both, start two candidates from
  different providers and keep whichever streams first; cancel the other (cancellation is already honoured). Off by default
  for agent steps and anything with tools.
- Data: none new.
- Risks: wastes scarce quota; some providers count cancelled requests. Gate on headroom and make it a routing preset option.

**7. Fan-out across providers for big inputs (parallelism instead of fallback)** — effort M
- Problem: a 200-page PDF or a whole repo does not fit one free model's tpm; one provider would take an hour of waiting.
- How: a `map_reduce` orchestration next to `run_parallel` in `pm-engine/src/orchestrate.rs`: split the input, send
  chunks to different providers at the same time (each has its own budget), reduce with the strongest model that has
  headroom. Use it in the knowledge library ("summarize collection"), meetings (long transcripts) and Code view ("explain
  this folder").
- Data: chunk results cached by content hash so a retry does not re-spend quota.
- Risks: uneven chunk quality; the reducer must be told which model wrote which part and re-ask weak parts.

**8. Privacy lanes: route by how sensitive the project is** — effort S/M
- Problem: several free endpoints log prompts or train on them (the catalog notes say so). A team cannot safely point
  the agent at a client's repo. Also the still-open half of security finding 15.
- How: add `dataPolicy` to catalog entries (no_training_stated | may_log | may_train | unknown, with the source link).
  A project gets a sensitivity level (open | internal | confidential). The router filters candidates per level;
  confidential = local models and providers the user marked as trusted. `ask_model`, `council`, sub-agents and compare
  inherit the session's lane instead of using any configured provider. The route chip (QoL 2) shows the lane.
- Data: per-project level (project config), per-provider policy (catalog + user override).
- Risks: policy data goes stale; show "as stated by the provider on <date>" and never promise more than that.

**9. Outbound redaction before a prompt leaves the computer** — effort M
- Problem: `.env` values, tokens, customer emails, national ID numbers and IBANs end up in prompts through file reads
  and terminal output.
- How: a filter stage in the engine before `ModelRouter::chat_stream` for non-local providers: detect secrets (known key
  prefixes, values of env files the checkpoint exclude list already knows, high-entropy strings) and personal data
  (email, phone, TCKN with its checksum, TR IBAN), replace with stable placeholders, and map them back in the response
  and in tool arguments. A per-turn "3 values were masked" note with a reveal list that stays local.
- Data: per-session placeholder map, in memory only.
- Risks: false positives break code (hashes, UUIDs); allow per-project exceptions. Not a guarantee; word it as "masking", not "protection".

**10. Catalog drift watch and a verified tier** — effort S/M
- Problem: free model lists change every week; ROADMAP admits most of the catalog came from memory and only three
  providers were tested live. A new user who picks a dead provider blames Polymind.
- How: (a) nightly `polymind.models.refresh` diff per provider the user has a key for: "2 new free models, 1 removed"
  on the Dashboard. (b) Split the catalog into **verified** (a CI job in the repo runs a tiny probe with the
  maintainers' own keys weekly and writes `docs/catalog-audit/` results) and **community**. (c) Ship catalog updates as a
  signed data file through the existing updater key, separate from app releases.
- Data: last-seen model lists; probe results in the repo.
- Risks: remote catalog is a supply-chain surface (signature check is mandatory, and a catalog must never be able to add
  a base URL for an existing provider id without the user confirming). CI keys are the maintainers' own, never shipped.

### B. Evidence instead of trust (council, consensus, tests)

**11. Personal eval harness: pick the best free model per task from your own work** — effort M/L
- Problem: public leaderboards say nothing about "which free model writes the best Rust in my repo" or "which one
  summarizes Turkish meetings properly".
- How: a new module (suggest `crates/pm-eval`, depends on `pm-types` only) and a page under Accounts & models.
  Task sets come from three sources: built-in small sets per task class (code edit, tool use, JSON extraction, Turkish
  summary, vision), the user's own past prompts picked from local sessions (opt-in per item), and failed turns ("this
  answer was bad" becomes a test). Scoring is mostly mechanical: does the patch apply, do tests pass in a throwaway
  worktree, is the JSON valid, did the tool sequence reach the goal; plus a blind side-by-side where the user picks A or
  B without seeing names. Results replace the tag heuristic in `routing.rs` `quality` with a per-task-class score.
  Runs go through the night-shift queue (idea 4) so they never eat interactive quota.
- Data: task sets and scores, local. Optional export of scores as a plain JSON file the user may attach to a catalog PR by
  hand (no upload from the app).
- Risks: small samples mislead; show confidence and sample count. Running untrusted generated code needs the worktree
  plus the existing risk gate. Effort grows fast if the UI is ambitious; start with code-edit and summary classes.

**12. Council as diff reviewer inside the approval card** — effort M
- Problem: approval fatigue. People click "approve" on diffs from weak models without reading; that is where damage happens.
- How: when the engine raises `PermissionRequested` for a write, run a short review in parallel on one or two models
  from a **different family** than the author (reuse `council_answers` with a fixed finding schema: severity, file, line,
  claim). Render findings as annotations in `apps/ui/ui/src/polymind/coding/approval-diff.tsx` and in Code view's hunk
  review. Policy option: auto-approve hunks when all reviewers pass and the risk class is plain Write; always ask when
  any reviewer objects. The same verdict line travels to the phone (idea 17).
- Data: findings stored with the approval history (`approval.history`).
- Risks: doubles or triples quota per write (use the utility lane and small diffs only); reviewers also hallucinate, so
  a finding must cite a line or it is dropped.

**13. "Done" needs evidence (the practical form of M11 debate mode)** — effort M
- Problem: agents declare victory. M11 plans a debate before done; a debate between weak models can converge on a wrong
  answer politely.
- How: before `RunFinished` in Act mode, the engine collects a verification record: tests or build run (reuse
  `pm-council` `detect_test_command` / `detect_ui_build_command`), exit codes, changed files, and a short claim list.
  A critic from another family attacks the claims; a claim survives only with evidence (test output, file:line). Debate
  rounds happen **only where critic and author disagree**. The chat shows a badge: verified / partly verified /
  unverified, with the record behind it.
- Data: verification record per run.
- Risks: slow and quota-hungry for small tasks; apply above a size threshold or on demand ("verify" button).

**14. Second opinion on any answer, with a disagreement view** — effort S/M
- Problem: a free model's factual answer may be wrong and the user has no cheap way to know.
- How: a message action in chat: "check with other models". Two models from other families get the question and the
  answer, return claim-level verdicts; the UI underlines sentences where they disagree and shows each side. Needs a
  `family` field in the catalog so "three opinions" are not three hosts of the same weights. Extends `polymind.compare.*`.
- Data: `family` per model (catalog), verdicts stored with the message.
- Risks: agreement is not truth; label it "models agree / disagree", never "verified".

**15. Tests as the tie-breaker** — effort M
- Problem: in the council pipeline, coder and reviewer can loop on opinions.
- How: when `review_approved` is false twice (`pm-council/src/engine.rs`), instead of swapping coder, ask the reviewer to
  express the objection as a failing test, run it in a git worktree (`worktrees.*`), and let the result decide. Works in
  the coding agent too: "prove it" button on a reviewer finding.
- Data: generated test files live in the worktree until accepted.
- Risks: projects without a test command; generated tests may be wrong (the author may contest once).

**16. Council roster picked by diversity, headroom and track record** — effort S
- Problem: `default_council_members` picks members without knowing who is available or who has been right.
- How: choose members from distinct families with ledger headroom; record outcomes (reviewer finding accepted or
  dismissed, user picked answer A in compare) per model and role; weight future picks. Show "why these three" on the
  Council page.
- Data: per model and role: accepted / dismissed counts.
- Risks: feedback loops (a model never picked never improves its score); keep an exploration share.

**17. Parallel plan execution across worktrees and models** — effort L
- Problem: a plan with five independent steps runs serially on one rate-limited model.
- How: the planner marks independent steps; each runs as a sub-agent (`spawn_agent`) in its own worktree on a different
  provider; a merge step applies them in order, the diff reviewer (idea 12) checks each, conflicts open in Code view.
  Wall-clock time drops because provider budgets are independent.
- Data: step graph, worktree per step.
- Risks: merge conflicts, disk use, harder to follow; needs ideas 1, 3 and 12 first.

### C. The phone as a second seat

**18. Approvals that can be decided from a lock screen glance** — effort S/M
- Problem: push must carry no content (correct), and today's approval on the phone shows the raw request. Deciding
  safely needs context; without it people either approve blindly or wait until they are back.
- How: the approval payload sent through the encrypted tunnel gains: one-line intent ("wants to run `cargo test` in
  project X to check the fix"), risk class, the diff summary (files, +/-), the council reviewer verdict (idea 12), and
  what happens if denied. Three answers in `apps/ui/ui/src/pages/remote/approvals.ts`: approve once, deny, **deny with a
  note** (the note becomes the next user message, so the agent keeps working in a better direction). Dangerous class
  keeps the desktop second confirmation.
- Data: none new; derived from the pending approval.
- Risks: a summary written by the same model that wants the approval can mislead; always show the literal command or
  diff one tap away, and build the summary from the tool input, not from model prose.

**19. Web Push, minimal (Remote Phase 2)** — effort M
- Problem: without push the phone is only useful while the PWA is open; this blocks ideas 18, 20 and 22.
- How: as designed in REMOTE_ACCESS section 6: content-free payload, relay stores the subscription, the desktop triggers.
  Add notification classes the user can switch per phone: approval waiting, run finished, run stuck, meeting brief ready.
- Data: push subscription at the relay (already in the design), per-device notification settings on the desktop.
- Risks: iOS PWA push needs "Add to Home Screen"; say so in the install page.

**20. Away mode** — effort M
- Problem: an agent run stops at the first approval when the user leaves the desk.
- How: when the screen locks or the user switches it on, the engine changes behaviour for running sessions: keep going on
  steps that need no approval, collect approvals into one batch, send a single push, and park after a time limit. On
  return, a "while you were away" card: what ran, what waits, what was skipped. Uses `power.rs` keep-awake and the tray.
- Data: per-session away log.
- Risks: must never widen permissions by itself; batching must not turn into "approve all" for mixed risk classes
  (group by class, dangerous items always single).

**21. Phone as a capture device** — effort M/L
- Problem: ideas and tasks appear away from the desk; in-person meetings have no laptop microphone in the right place.
- How: (a) quick capture in the phone client: text, voice note, photo; arrives in a desktop inbox as a draft task bound
  to a registered project (`param_cwd` rule already limits phones to registered projects), started only if the phone has
  the chat scope. (b) Phone microphone as a meeting recorder: audio chunks go through the tunnel to the desktop, which
  transcribes with the same pipeline as `polymind.meetings.record.*`.
- Data: inbox items; audio stream (64 KiB frame cap and backpressure rules in REMOTE_CONTRACTS apply).
- Risks: bandwidth and battery; background audio in a PWA is unreliable on iOS (part (b) may need the native app).
  Recording consent flow must be the same as on the desktop.

**22. Run digest instead of a live feed** — effort S
- Problem: watching a token stream on a phone is useless; the user wants "is it done, is it stuck, what changed".
- How: a per-session digest view in the phone client: state, steps done, files changed with counts, tests status, the
  model handoffs that happened, next blocker. Generated mechanically from run events, no model call.
- Data: derived.
- Risks: low.

### D. Meetings, calendar, channels and automations as one loop

**23. Action items that become tracked work** — effort M
- Problem: action items die in the summary. "Send to a chat" is the only exit today.
- How: each `ActionItem` gets typed follow-ups in the meeting page: reminder (creates `Schedule::At` automation),
  coding task (a session draft in a chosen project, created but not started), message draft to a channel (sent only after
  confirmation), calendar entry (`polymind.calendar.createMeeting` / `.ics`). Everything is created **disabled or as a
  draft**, matching the ROADMAP rule for task proposals. A weekly automation lists open items per owner. Items keep a
  link back to the transcript line they came from.
- Data: `ActionItem` gains `links` (automation id, session id, transcript segment id).
- Risks: owner and due date extraction is weak; never create anything without a click.

**24. Pre-meeting brief** — effort M
- Problem: people walk into recurring meetings without remembering what was decided or promised last time.
- How: for a calendar event starting soon (calendar sources already feed `polymind.calendar.events`), find earlier
  meetings with the same series or title, collect open action items, decisions, and since-then activity in linked
  projects (git log, finished agent sessions). Produce a short brief card; push "brief ready" to the phone (idea 19).
  Runs on the utility lane or a local model.
- Data: link between calendar series and meeting records; project links per meeting.
- Risks: wrong matching by title; let the user pin a meeting series to a project once.

**25. Meetings as a cited knowledge source and a decision log** — effort S
- Problem: "what did we decide about X?" needs someone to remember which meeting it was.
- How: index transcripts and summaries into a system collection of the knowledge library (`pm-knowledge`, FTS5 already)
  with segment timestamps as citation anchors; the coding agent and chat can cite `[K3] Sprint review, 14:32`. A
  "Decisions" view per project lists decisions with date and source, and marks a decision superseded when a later one
  contradicts it (a council check on the two texts, shown as a suggestion).
- Data: collection entries; decision records.
- Risks: private meetings leaking into unrelated chats; scope the collection per project and respect the privacy lane (idea 8).

**26. Summary checked against the transcript** — effort S/M
- Problem: a weak model invents an action item or an owner; the summary prompt forbids it but nothing checks.
- How: after `polymind.meetings.summarize`, a second model from another family must attach a transcript quote to every
  decision and action item; items without a supporting quote are flagged "not found in transcript" instead of silently
  kept. Clicking an item jumps to the segment.
- Data: quote span per item.
- Risks: paraphrase vs quote matching; use fuzzy match on the segment text and keep the flag soft.

**27. Evidence standup** — effort S/M
- Problem: daily status messages are written from memory and take time.
- How: an automation template: collect yesterday's commits in registered projects, finished agent sessions, closed action
  items and today's calendar; draft a standup in the team's language; deliver to Slack / Telegram **after the user
  confirms** on desktop or phone. Built from `cron.*`, channels and the meeting store; mostly a template plus two tools.
- Data: none new.
- Risks: leaking private repo names into a channel; the confirmation step shows the exact text.

**28. Channel triage with drafts, not auto-replies** — effort M
- Problem: channels let people talk to agents, but a team wants help answering people, with a human in control.
- How: an inbox for incoming channel messages: a small model classifies (question, request, noise), searches the
  knowledge library, and prepares a cited draft. Confident, read-only answers may be sent automatically if the channel
  owner enabled it per channel; everything else waits for approve or edit, also from the phone.
- Data: inbox items, drafts, per-channel policy.
- Risks: prompt injection through channel text (already fenced as untrusted for webhooks; apply the same and keep the
  headless restricted profile); auto-send must be off by default.

### E. Coding agent depth and local-first

**29. Offline mode as a first-class state** — effort S/M
- Problem: unstable connections and blocked services are normal for many users; today a lost connection shows up as a
  chain of provider errors.
- How: one state (manual switch, plus detection when every remote probe fails): the router uses local providers only,
  web tools are hidden, transcription uses local whisper, the knowledge library keeps working, and anything needing the
  network goes to the deferred queue (idea 4) to run on reconnect. A readiness check on the Local models page: "this
  computer can run <model> for chat and <model> for code; install?" (uses `pm-local` hardware and recommend).
- Data: connectivity state; queue.
- Risks: small local models fail at agent work; be honest in the UI about what offline can do (chat, search, summaries,
  simple edits).

**30. Repo map and symbol index to save tokens** — effort M
- Problem: free tiers have small tpm; agents burn it reading whole files to find one function.
- How: a tree-sitter based symbol index (tree-sitter and its grammars are MIT) in `pm-tools`, stored per project in the
  app data folder, refreshed on checkpoint. Gives the model a ranked map (files, top symbols, references) and a
  `find_symbol` tool. Token saver reports can show the saving. Code view gets outline and go-to-symbol for free.
- Data: symbol tables per project.
- Risks: grammar coverage and binary size; ship a handful of languages first and check each grammar's licence.

**Extra ideas kept short (not counted in the thirty)**
- *Lessons from rejections*: when a hunk is rejected or a checkpoint restored, store a one-line lesson in project memory
  (visible and editable on the Memory page) and include it in later prompts. S.
- *Re-run this step with another model from checkpoint N* and compare the two diffs (`polymind.checkpoints.*` +
  `polymind.compare.*`). M.
- *Recipes*: turn a successful session into a re-runnable skill (steps, commands, checks, the model that managed it). M.
- *Turkish quality lane*: a Turkish task class in the eval harness (summary, reply, transcription word error rate on a
  short sample the user records), used by the router for meetings and channels. S on top of idea 11.
- *Team pack through git*: a `.polymind/` folder in the repo with rules, routing presets, council roles, MCP server list
  (no secrets) and automations that arrive disabled; teammates get the same setup by cloning. No server, no shared keys. S/M.

---

## 2. Ten quality-of-life improvements a new teammate notices in the first ten minutes

1. **Paste any key, Polymind works out the provider.** Recognise prefixes (`gsk_`, `sk-or-`, `nvapi-`, `AIza` ...), run
   the live test, show "works, 14 free models" or the provider's own error in plain words. The wizard today is step by
   step per provider.
2. **A route chip on every answer**: which model answered, which lane, and "skipped: Groq (resets in 42 s), OVH (no
   vision)". One click: re-run with another model. This makes the router's work visible, which is the product's main claim.
3. **Rate limits shown as a calm state, not an error**: "Groq is resting for 42 s, continued on NVIDIA" inline, with a
   countdown when nothing else is available. `summarize_attempts` already has the facts; the presentation is the gap.
4. **`@model` mentions that work in the composer.** site-facts records that `@groq` found nobody. It is in the README.
5. **Import what the machine already has**: keys in environment variables (`apiKeyEnv` is in the catalog), MCP servers
   from Claude Code / Cursor / Cline configs, rules files (`CLAUDE.md`, `AGENTS.md`, `.cursorrules`), installed Ollama
   models and signed-in CLIs. One screen: "found these, import?" with every item unticked by default for keys.
6. **A shorter sidebar.** About 55 routes are registered; a newcomer sees upstream leftovers next to core features. Group
   into Chat, Code, Council, Meetings, Automations, Library, Models, Settings; everything else behind "More" until used.
7. **A sample project and a demo conversation** on an empty install (the `--demo` fake provider exists for development),
   so the first screen is not an empty state. Every empty state gets exactly one action.
8. **"Test all keys" and a live health strip** on the Dashboard: green / resting / needs attention per provider, with the
   last error in plain language and a link to that provider's console.
9. **Complete Turkish.** site-facts lists English-only provider descriptions and labels. For this audience a
   half-translated screen reads as unfinished. Add a CI check that fails on a missing TR key.
10. **Signed builds.** The first ten minutes on macOS today include Gatekeeper, possibly `xattr`, and repeated keychain
    and permission prompts after updates. Nothing inside the app makes up for that.

Also cheap and visible: a keyboard shortcut sheet; a command palette that lists every Polymind page and action; a
"copy diagnostic report" button with keys masked.

---

## 3. Five bold bets for the next six months

1. **"Long tasks finish on free tiers."** Ideas 1 to 5 as one program: ledger, lanes, handoff, night shift, tool
   reliability. Success test: a 40-step agent task on a real repo completes with free keys only, across at least three
   providers, with no manual retry. Nobody else can make this claim, and it is exactly the motto ("the more free APIs,
   the better") turned into a measurable property.
2. **A router that learns from your own work.** The personal eval harness (11) feeding routing, council rosters (16) and
   the Turkish lane. The public side stays manual and file-based: users may contribute score files to the catalog by PR.
   The bet: per-user measured quality beats any global leaderboard for weak models.
3. **Weak models, strong checks.** Council diff reviewer (12), evidence for done (13), tests as tie-breaker (15),
   summary quote check (26). Position Polymind as the tool where output from free models is *checked by default*,
   instead of competing on raw model quality where paid tools win.
4. **The phone as a real second seat.** Push (19), approvals with context (18), away mode (20), digest (22), capture
   (21), then the native iOS app. The bet: an agent you can supervise from anywhere is worth more than a faster agent
   you must sit next to; and the encrypted relay with keys staying on the computer is a trust story hosted products
   cannot copy.
5. **From spoken decision to shipped change, on one computer.** Meetings into the library (25), action items into work
   (23), pre-meeting brief (24), evidence standup (27), team pack through git. The bet: small teams will use one local
   tool that remembers what was said and links it to the code, with no meeting bot joining their calls and no data in
   someone else's cloud.

Each bet has a kill criterion: if after the first slice users do not turn it on (bets 3 and 5) or the success test
cannot be met (bet 1), stop and move the people.

---

## 4. What to cut or simplify

- **Navigation and upstream leftovers.** `app-routes.ts` registers pages such as lobsterdex, custodian, cloud workers,
  portals, labs, apps, roles, systems, device / devices, templates, workboard, terminal, debug, logs beside the Polymind
  pages. Some are useful, several are inherited. Decide per page: core, behind "More", or removed. I did not test each
  page; this needs a click-through (ROADMAP item 1) before deleting anything.
- **Catalog honesty over catalog size.** Fifty providers listed, three tested live with keys, some "free" ones need a
  payment method (SambaNova, Cerebras per site-facts). Show verified providers first, label the rest "community, not
  tested by us", and do not call a provider free when it needs a card.
- **Keyless providers off by default.** ROADMAP's own live findings: Pollinations returned 400 after the first call, OVH
  allows a few requests then multi-day 429, LLM7 was exhausted, and several may log prompts. They produce a bad first
  answer and a privacy question. Make them an explicit opt-in on the setup wizard with the note shown.
- **Council "execute plan" deploy stage.** Automatic deploy from a chain of CLI agents has the worst risk-to-use ratio in
  the app (security finding 7: the gate is a confirmation, not a sandbox). Keep discuss, code, review, test; drop deploy
  or leave it as a printed command the user runs.
- **One council, not two.** The engine `council` tool and the `pm-council` port overlap. Keep one member/roster/role
  model and make the AgentCouncil pipeline a preset of it.
- **CLI bridges.** Seven CLI entries in the catalog; Codex was never run against a real install, Gemini CLI failed on the
  test account. Support three well (claude, codex, gemini), mark the others experimental.
- **Media studio scope.** Image and transcription serve the core (vision input, meetings). Video, music and speech
  generation depend on paid keys for most providers and pull attention; move them behind Labs until someone asks.
- **Document generation.** docx / xlsx / pptx / pdf / ics / eml writers are a large surface (`pm-artifacts` pdf.rs and
  pptx.rs are among the biggest files). Keep what the meeting export and chat actions need; freeze the rest.
- **Two memory surfaces.** `polymind.memory.*` methods exist in both `feat_memory.rs` and `polymind_studio.rs`
  (add / forget / list / update vs entries / overview / import). Merge into one module and one page.
- **Docs drift.** ARCHITECTURE.md still says React 19 + Tailwind and "macOS + Windows"; AGENT_RULES.md describes a
  Windows 11 setup; README says SolidJS and three platforms. New contributors read ARCHITECTURE first.
- **Relay sign-in options.** Keep GitHub and email code; do not add more identity paths (passkeys can wait) until push
  and iOS exist.
- **Not building, on purpose:** a LAN or team gateway that lets teammates use one person's provider keys (that is key
  sharing by another name), any hosted model proxy, usage dashboards expressed in money, community score upload from the app.

---

## 5. Suggested roadmap order, with reasons

**Step 0 (now, 2 to 3 weeks): trust and first run.**
Code signing; QoL 1, 2, 3, 4, 8; sidebar cut; keyless opt-in; verified tier label in the catalog (the label first, the CI
probe later); docs drift. Reason: every later feature is wasted if the first launch shows a Gatekeeper wall, a dead
keyless model and 55 menu entries. These are small and mostly presentation.

**Step 1 (weeks 2 to 8): the free-tier engine.**
Idea 2 (lanes, because 1, 4, 8 and usage attribution all need the request context), then 1 (ledger), 5 (tool
reliability), 3 (handoff), 4 (night shift queue). Reason: this is the core difference from Cline + OpenRouter and the
base for everything that spends quota on checking. Order inside the step follows dependencies: context field, then
ledger, then the features that read the ledger.

**Step 2 (weeks 6 to 12): privacy and checks.**
Idea 8 (privacy lanes; closes the open part of security finding 15 and is a precondition for any team use), 12 (council
diff reviewer), 26 (summary quote check, small and visible), 14 (second opinion), then 13 (evidence for done, replacing
the M11 debate design). Reason: checks cost quota, so they come after the scheduler; privacy lanes come before any
feature that fans context out to more providers.

**Step 3 (weeks 10 to 16): the phone.**
Idea 19 (push), 18 (approvals with context, which reuses the reviewer verdict from step 2), 22 (digest), 20 (away
mode). Reason: push unlocks all of it; approvals with context are only good once the reviewer exists; away mode depends
on handoff (step 1) to be worth leaving the desk for.

**Step 4 (weeks 14 to 20): the work loop.**
Idea 25 (meetings in the library), 23 (action items to work), 24 (pre-meeting brief, needs push), 27 (standup), team pack
through git. Reason: mostly composition of modules that exist; it needs the night-shift queue and the phone to feel
finished, so it sits after them.

**Step 5 (weeks 18 to 26): learning and scale.**
Idea 11 (eval harness, starting with code-edit and Turkish summary classes), 16 (roster by track record), 10 (catalog
probe in CI and signed catalog updates), 29 (offline mode), 30 (repo map). Reason: the eval harness needs the queue and
the lanes; it also needs a few months of real stats to compare against.

**Later / only if the earlier steps land:** 17 (parallel worktrees), 21 (phone capture and phone microphone), 28
(channel triage), 7 (fan-out for big inputs), 9 (outbound redaction; could move up if a team asks for it), 6 (hedging),
15 (tests as tie-breaker), native iOS.

**Cross-cutting rule for every step:** each one ends with the success test run by hand on a real repo with real free
keys (ROADMAP's own rule: "used end-to-end, not just compiled"), and with the Windows build opened at least once.

---

## 6. The twelve I would build first

1. Request lanes (2): small contract change that everything else needs; fixes usage attribution.
2. Quota ledger with headroom routing (1): turns 429s from surprises into planning.
3. Route chip and calm rate-limit states (QoL 2, 3): makes the router's value visible on day one.
4. Paste-any-key setup plus import of existing keys / MCP / rules (QoL 1, 5): fastest path to a first good answer.
5. Mid-run handoff capsule (3): long agent tasks stop dying on quota.
6. Tool-call reliability stats and repair (5): the main reason free models fail at agent work.
7. Privacy lanes (8): needed before teams point it at client code; closes an open security finding.
8. Council diff reviewer in the approval card (12): the council stops being a separate page and starts preventing bad writes.
9. Web Push and approvals with context (19 + 18): the phone becomes useful when the app is closed.
10. Action items into drafts, reminders and tasks (23): the first link between meetings and work.
11. Night-shift queue (4): moves background work off interactive quota; base for evals and briefs.
12. Personal eval harness, first slice (11): replaces tag guesses with measured quality on the user's own tasks.
