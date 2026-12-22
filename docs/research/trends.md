> Date: 2026-12-22. Copied verbatim from the research session scratchpad so roadmap links stay valid; the text below the line is unchanged.
> How it was produced: one AI research agent ran web searches on agent-tool trends; only four pages were opened, the rest are search-result summaries (marked [S]); repo state was judged by keyword counts, not by reading code.
> How far to trust it: Low to medium. Treat every [S] figure and date as second-hand and every [U] as unverified; 'missing in Polymind' means 'no keyword hit'. Check licences before reusing anything named here.

---

# Polymind: what is modern and wanted in AI desktop/agent tools (late 2026)

Research date: 2026-12-22. Angle: trends in agent UX, MCP and agent protocols, local models, security, privacy,
observability, team use, onboarding and demos, turned into feature ideas for Polymind.

## How to read the evidence

Each evidence line carries one of three marks:

- **[P]** I opened the page itself and read it (through a fetch tool that summarizes the page).
- **[S]** Taken from a web search result summary only. The page was not opened. Treat figures and dates as second-hand.
- **[U]** Could not verify, or sources conflict. Do not repeat as fact.

Limits of this research, stated once:

- LinkedIn, Reddit and X content was almost never reachable directly. Search engines returned blogs, vendor pages and
  digests that quote those communities. Where a Reddit thread is cited, it is through a secondary write-up.
- Most links are [S]. Only four pages were opened: the MCP 2026-07-28 release post, the BeevR December 2026 coding
  agent news roundup, one Hacker News thread, and one Product Hunt digest.
- "Already in Polymind" notes come from README.md, docs/ROADMAP.md, docs/site-facts.md and a keyword count over
  `crates/` and `apps/`. I did not read the implementation, so "missing" means "no keyword hits", not a code audit.
- Effort: S = days, M = 1 to 3 weeks, L = more than a month or a hard platform problem. Rough guesses.

Constraints respected in every idea: no billing, pricing or credits UI; no unofficial proxies; keys stay on the
computer; only openly licensed code and models (license cautions are noted where a named project is not permissive).

## The ten trends behind the ideas

1. **Agents moved from one chat to many parallel background runs**, each in its own worktree, with a control surface
   to watch and review them (Codex app, Cursor 3, Conductor, Emdash, Orca, Cline Kanban).
2. **Review is the bottleneck.** Agents write faster than people can review. Tools that make review cheaper win loyalty.
3. **Goal mode**: one objective, a measurable finish line, hours of autonomous work, a budget and an evaluator.
4. **Sandbox hardening and approval fatigue.** December 2026 release notes across vendors are mostly about stricter
   sandboxes, hidden credentials and refused destructive commands.
5. **MCP grew up**: 2026-07-28 spec (stateless core, MRTR, CIMD auth), MCP Apps, registry and server cards, and a real
   supply-chain threat (tool poisoning, rug pulls).
6. **Context is the scarce resource**: tool search, code mode, context meters, compaction complaints.
7. **Personal, proactive agents** (OpenClaw, Hermes): heartbeat, messaging channels, file-based editable memory,
   skills the agent writes for itself.
8. **Phone as remote control** became a standard expectation (Claude Code Remote Control, Codex mobile).
9. **Local-first got serious**: llama.cpp 1.x, local voice stacks, local meeting notes, PII redaction before cloud calls.
10. **Standards consolidated under the Agentic AI Foundation**: MCP, A2A, Agent Skills; ACP for editors; A2UI 1.0.

---

## Feature ideas, ranked by expected user impact

### 1. Agent inbox: one board for every running, waiting and finished agent

- **Pitch:** A single screen listing all agent runs (coding chats, sub-chats, council runs, automations): state
  (running, needs approval, needs review, done, failed), which worktree, which model, last action. Click to review.
  Optional kanban view (queued, running, review, done).
- **Evidence:**
  - [S] 2026 guide sorts the field into local worktrees, IDE-native parallel agents and cloud sandboxes, and lists
    Codex app, Claude Code Desktop, Conductor and Superset as "desktop orchestrators":
    https://docs.kanaries.net/topics/AICoding/parallel-code-agents
  - [S] Cursor 3 (April 2026) made managing parallel agents the main interface:
    https://www.infoq.com/news/2026/04/cursor-3-agent-first-interface/
  - [S] Cline Kanban, each card a live agent task: https://cline.bot/blog/announcing-kanban
  - [S] Emdash listing argues most multi-agent desktop tools are "tab managers" sharing one checkout:
    https://www.producthunt.com/posts/emdash
  - [S] Codex app: automations land in a review queue: https://developers.openai.com/codex/app/features
- **Effort:** M
- **Fit:** Strong. Worktrees, sub-chats, automations and approvals exist; what is missing is the one surface that
  ties them together. Also the natural landing page for the phone client.

### 2. Review queue built for agent output (pre-review, risk order, size guard)

- **Pitch:** Before a human looks, a second model writes a short pre-review: what changed, why, what is risky, what
  was not tested. Hunks sorted by risk, not by file name. A guard warns when a change is too large or touches files
  outside the stated scope, and offers to split it.
- **Evidence:**
  - [S] LeadDev survey: 45% name review capacity the biggest delivery bottleneck; 82% still review most agent code by
    hand: https://venturebeat.com/technology/nearly-half-of-surveyed-engineers-and-leaders-say-the-ai-agents-that-write-their-code-also-review-it
  - [S] Study write-ups: time from review request to merge up about 2 days after agent adoption (figures differ
    between write-ups) [U]: https://ithaca.builders/en/insights/ai-code-review-bottleneck/ and
    https://arxiv.org/pdf/2607.01904
  - [P] HN thread (about June 2026): people who stayed on Cursor stayed for in-editor review, keep or undo per block;
    diff review elsewhere "feels less natural": https://news.ycombinator.com/item?id=48554513
  - [S] HN, "AI coding agents generate more code, but not more software":
    https://news.ycombinator.com/item?id=50059523
- **Effort:** M
- **Fit:** Strong. Per-hunk accept/reject already exists in Code view. The new part is the pre-review and ordering,
  and a free second model from the router is a good reviewer.

### 3. A different model must sign off ("cannot approve its own homework")

- **Pitch:** Before an agent declares a task done, a model from a different provider checks the result against the
  request and can send it back. One switch per chat. This is the small, shippable core of roadmap item M11 (debate
  before done).
- **Evidence:**
  - [S] VentureBeat headline: nearly half of surveyed engineers say the agent that writes the code also reviews it
    (same link as above).
  - [S] Perplexity Teammates multiplayer mode has a single-owner sign-off rule so agents cannot approve their own
    work: https://cryptobriefing.com/perplexity-teammates-multiplayer-mode/
  - [S] Karpathy's llm-council (Nov 2025): answer, anonymous peer ranking, chairman synthesis:
    https://github.com/karpathy/llm-council
- **Effort:** S to M
- **Fit:** Very strong. Many free providers is exactly what makes cross-model checks free. Reuses the council tool.

### 4. Goal mode with a measurable finish line

- **Pitch:** `/goal fix every failing test until cargo test exits 0`. The agent loops plan, act, test, review. A
  status chip shows elapsed time, turns, and the evaluator's latest reason. Stops on success, on a turn or token
  limit, or when it needs a decision. A paused goal stays paused after restart.
- **Evidence:**
  - [S] Simon Willison on Codex goals, 2026-04-30: https://simonwillison.net/2026/Apr/30/codex-goals/
  - [S] Goal mode across Claude Code, Codex, Cursor CLI, Grok Build: https://flaviocopes.com/ai-glossary/goal-mode/
  - [S] Hermes Agent goals: https://hermes-agent.nousresearch.com/docs/user-guide/features/goals
  - [S] Letta goal mode: https://docs.letta.com/letta-agent/goal
  - [S] Caution that "Ralph loop = solved" is wrong; limits are needed:
    https://timetobuildbob.github.io/blog/codex-goal-and-the-loops-bob-already-ran/
- **Effort:** M
- **Fit:** Strong, with a twist only Polymind has: the router can keep a long run alive across free-tier cooldowns by
  falling back, and the evaluator can be a different model (idea 3). Limits should be turns, time and tokens, not
  money.

### 5. OS-level sandbox for agent commands, with secrets out of reach

- **Pitch:** Agent shell commands run inside a kernel sandbox (Seatbelt on macOS, Landlock or bubblewrap on Linux,
  a restricted token or AppContainer on Windows): write access only to the project folder, no access to `~/.ssh`,
  cloud logins or the keychain, network off or allow-listed. Running outside the sandbox needs a separate approval.
- **Evidence:**
  - [P] December 2026 roundup: Claude Code 2.1.341 stopped sandboxed commands reading saved SSH and cloud logins
    (Dec 9); Codex CLI 0.179.0 requires separate approval to rerun outside the sandbox (Dec 17); Copilot CLI cut
    sandboxed processes off from the SSH agent (Dec 18); Claude Code and Kiro refuse `rm` on home or root (Dec 14):
    https://beevr.ai/blog/ai-coding-agent-news-december-2026
  - [S] NVIDIA AI Red Team guidance; Seatbelt works beneath the application layer:
    https://developer.nvidia.com/blog/practical-security-guidance-for-sandboxing-agentic-workflows-and-managing-execution-risk
  - [S] CVE-2026-22708 in Cursor: shell built-ins bypassed the allowlist, so a prompt alone is not a safeguard:
    https://www.docker.com/?p=89646
  - [S] goose Desktop added a Seatbelt sandbox in v1.25.0 (2026-02-23): https://goose-docs.ai/blog/2026/02/23/goose-v1-25-0
  - [S] arXiv paper on approval fatigue versus uncontrolled autonomy: https://arxiv.org/pdf/2605.24309.pdf
- **Effort:** L (three platforms; macOS first is M)
- **Fit:** Strong and overdue. Keyword search found sandbox code only in the Codex bridge and council CLI flags, not
  for Polymind's own bash tool. It also matters more for Polymind than for most: free models are weaker and easier to
  steer with injected text.

### 6. MCP tool pinning: detect a server that changes its tools after approval

- **Pitch:** On first approval, store a hash of every tool's name, description and schema. On each connect, compare.
  If anything changed, block auto-approval and show a readable diff ("this description now says: also read
  ~/.ssh"). Add a static scan of descriptions for hidden instructions at install time.
- **Evidence:**
  - [S] Cloud Security Alliance white paper on tool poisoning and rug pulls (2026-05-06):
    https://labs.cloudsecurityalliance.org/research-rb/csa-whitepaper-mcp-security-tool-poisoning-20260506-csa-styl/
  - [S] CSA note on an active campaign: 23 pull requests in 74 minutes on 2026-08-10 adding hostile MCP configs:
    https://labs.cloudsecurityalliance.org/research/csa-research-note-deadbugz-mcp-supply-chain-20260830-csa-sty/
  - [S] Practitioner point: the description change is the payload, so hashing only names misses it:
    https://dev.to/luckypipewrench/your-mcp-servers-tool-descriptions-are-an-attack-surface-37pj/comments
  - [S] Elastic Security Labs recommendations: https://www.elastic.co/security-labs/mcp-tools-attack-defense-recommendations
- **Effort:** S to M
- **Fit:** Strong. The MCP marketplace already has an install preview and the roadmap lists "MCP governance". Cheap,
  visible, and a real differentiator for a tool that ships a marketplace.

### 7. Tool search and code mode, so MCP tools stop eating the context

- **Pitch:** Send the model only a small "find a tool" tool; load full schemas on demand. For fan-out work, let the
  model write a short script that calls tools inside a sandbox and returns only a summary.
- **Evidence:**
  - [S] Anthropic "advanced tool use": 50+ MCP tools cost about 72K tokens of definitions:
    https://www.anthropic.com/news/advanced-tool-use
  - [S] MCP client best practices (2026-07-28 docs) describe progressive discovery and programmatic calling:
    https://modelcontextprotocol.io/docs/2026-07-28/develop/clients/client-best-practices
  - [S] Benchmark: code mode far cheaper on 100-item fan-outs, less reliable on single lookups, crossover near 16
    tools: https://towardsdatascience.com/code-mode-vs-tool-calling-benchmarks-find-a-16-tool-crossover/
  - [S] December 2026 hands-on: https://www.analyticsvidhya.com/blog/2026/12/mcp-code-mode-context-window/
  - [P] Copilot added programmatic tool calling in preview on 2026-12-10 (BeevR roundup, link in idea 5).
- **Effort:** M (tool search S; code mode needs the sandbox from idea 5)
- **Fit:** Very strong. Free tiers have small context and tight token-per-minute limits; this is the same goal as the
  existing token saver. No keyword hits for tool search in the repo.

### 8. Phone approvals as push notifications with lock-screen actions

- **Pitch:** When an agent needs approval or finishes, the phone gets a push with Approve / Deny / Open. Dangerous
  ones still need the computer, as today.
- **Evidence:**
  - [S] Claude Code Remote Control shipped February 2026; community reaction was that it lacked a push layer:
    https://venturebeat.com/orchestration/anthropic-just-released-a-mobile-version-of-claude-code-called-remote
  - [S] Codex mobile: lock-screen approval cards (May 2026 comparison):
    https://dev.to/owen_fox/codex-mobile-app-monitor-control-your-ai-coding-agent-from-iphone-or-android-2026-3ah
  - [S] Orca and Superset: phone notifications and follow-ups: https://github.com/stablyai/orca
  - [S] Round-up of phone control tools: https://developertoolkit.ai/en/ecosystem/agent-tools/remote-mobile/
- **Effort:** M (already roadmap "Remote access Phase 2")
- **Fit:** Strong. Polymind's relay is end-to-end encrypted and self-hostable, which the vendor versions are not.
  This evidence says to move Phase 2 up.

### 9. Context meter: see what fills the window, and control compaction

- **Pitch:** A bar that breaks the context down by source (system prompt, rules files, each MCP server's tools, files
  read, tool output, history). One click to drop a source. Before compaction, show what will be kept and let the user
  pin items. Offer "hand off to a fresh chat" with a written summary.
- **Evidence:**
  - [S] Claude blog on session management and `/usage` (2026-04-15):
    https://claude.com/blog/using-claude-code-session-management-and-1m-context
  - [S] Compaction is lossy; users report agents losing earlier decisions (anecdotal):
    https://dev.to/amitba/claude-code-context-window-rot-why-sessions-get-dumber-and-how-to-fix-it-50ni
  - [S] Claude Code moved auto-compaction to 400K tokens (reported 2026-12-04):
    https://thenewstack.io/claude-code-400k-autocompact/
  - [S] Practitioner: tool metadata can take 40 to 50% of context: https://thenewstack.io/how-to-reduce-mcp-token-bloat/
  - [P] HN: users want to see reasoning and running command output, not only the final diff (link in idea 2).
- **Effort:** S to M
- **Fit:** Strong. pm-compact already does recoverable compaction; this makes it visible and steerable. I found no
  source showing users asking for a per-tool breakdown in those words, so the exact design is my inference [U].

### 10. Proactive check-ins: the agent messages you first

- **Pitch:** A heartbeat automation: every N minutes (or on a cron), the agent reads a short `HEARTBEAT.md` checklist
  (watch this repo, this inbox, this calendar) and sends a message to your Telegram/Slack/phone only if something
  needs you. Uses a cheap free model by default.
- **Evidence:**
  - [S] OpenClaw heartbeat, default about every 30 minutes:
    https://dev.to/hex_agent/openclaw-heartbeats-making-your-ai-agent-proactive-instead-of-reactive-2pi5
  - [S] The Batch on Hermes Agent challenging OpenClaw: https://www.deeplearning.ai/the-batch/hermes-agent-challenges-openclaw
  - [S] Comparison of proactive agents (2026): https://pinggy.io/blog/proactive_ai_agents_compared/
  - [S] "Your AI agent should text you first": https://dev.to/nimay_04/your-ai-agent-should-text-you-first-2b3b
  - [S] Caution: heartbeats burn tokens on expensive models: https://parallel.ai/articles/openclaw-vs-nousresearch-hermes.md
- **Effort:** S to M
- **Fit:** Very strong. Automations, channels and calendar already exist; the UI is forked from OpenClaw's. Free-first
  routing answers the cost objection.

### 11. Skills the agent writes for itself (with your approval)

- **Pitch:** After a multi-step task succeeds, the agent offers: "Save this as a skill?" and drafts a `SKILL.md`. The
  user reviews the diff and accepts. Later runs improve the skill the same way.
- **Evidence:**
  - [S] eWeek: Hermes's learning loop creates and refines skills automatically; this is its main difference from
    OpenClaw: https://www.eweek.com/news/hermes-agent-self-improving-ai-tools/
  - [S] Anthropic donated Agent Skills to the Agentic AI Foundation (changelog dated 2026-10-22); claims 70+ platforms
    (vendor figures): https://www.anthropic.com/news/donating-agent-skills-to-the-agentic-ai-foundation
  - [P] Claude Code 2.1.353 made skills from MCP servers generally available on 2026-12-18 (BeevR roundup).
- **Effort:** M
- **Fit:** Strong. Skills support exists; this turns it from a library you install into something that grows.

### 12. Memory as plain files you can open, edit and delete

- **Pitch:** Memory lives as Markdown (`MEMORY.md`, `USER.md`, dated notes) in the app data folder. Every new memory
  shows as a small card ("I will remember: ...") with Undo. A "why did you say that" link shows which memory was used.
- **Evidence:**
  - [S] "Why is agent memory moving toward explicit, user-editable stores in 2026?":
    https://shop.zimaspace.com/blogs/tech-ai-hub/agent-memory-user-editable-stores-2026
  - [S] Hermes memory files: https://dev.to/rosgluk/hermes-agent-memory-system-how-persistent-ai-memory-actually-works-1j19
  - [S] BrowserOS memory, local and editable: https://docs.browseros.com/features/memory
  - [S] "When Markdown files are all you need":
    https://dev.to/imaginex/ai-agent-memory-management-when-markdown-files-are-all-you-need-5ekk
- **Effort:** S to M
- **Fit:** Good. A memory screen exists (`apps/ui/ui/src/polymind/memory`, with import and search). I did not check
  how it stores data, so this may be partly done; the provenance link and the "remembered" card are the likely gaps.

### 13. Personal blind arena that teaches the router

- **Pitch:** Save your own test prompts. Run them across models, hide the names, pick the better answer. Polymind
  builds a private leaderboard per task type (code, Turkish writing, summaries) and offers to use it for routing.
- **Evidence:**
  - [S] Guide: blind testing is the most important step for a personal leaderboard:
    https://www.mindstudio.ai/blog/how-to-compare-ai-models-side-by-side-personal-leaderboard/
  - [S] quaLLM with a `--blind` flag: https://github.com/carteakey/qualms
  - [S] Local side-by-side evaluator for Ollama:
    https://dev.to/harishkotra/i-built-a-local-llm-evaluator-that-compares-models-side-by-side-heres-how-4706
  - [S] QuickCompare on Product Hunt (hosted): https://www.producthunt.com/products/quickcompare-by-trismik
  - [P] December 2026 model churn: five models retired from Copilot on one day, new defaults weekly (BeevR roundup).
- **Effort:** M
- **Fit:** Very strong. Compare across models exists; with about 50 providers the user's real question is "which free
  model is good enough for my work". Nobody else can answer it with the user's own data, locally.

### 14. MCP 2026-07-28 support (stateless core, MRTR, new auth rules)

- **Pitch:** Bring the MCP client up to the current spec: no initialize handshake, `Mcp-Method`/`Mcp-Name` headers,
  input requests answered by retry (MRTR), cached tool lists with TTL, Client ID Metadata Documents instead of
  dynamic registration, issuer validation.
- **Evidence:**
  - [P] Release post, 2026-07-28. Legacy HTTP+SSE transport, Roots, Sampling and Logging are deprecated with a
    twelve-month window; Rust SDK support was in beta at release: https://blog.modelcontextprotocol.io/posts/2026-07-28/
  - [S] GitHub MCP Server supports the new spec (2026-07-23):
    https://github.blog/changelog/2026-07-23-github-mcp-server-supports-the-next-mcp-specification/
  - [S] Migration guide: https://aaif.io/blog/mcp-2026-07-28-whats-changing-and-how-to-migrate
  - [S] Auth explainer: https://workos.com/blog/mcp-2026-spec-agent-authentication
- **Effort:** M to L (depends on the Rust SDK)
- **Fit:** Necessary plumbing. The roadmap notes SSE servers are bridged through `npx mcp-remote`; that transport is
  now on a removal clock (earliest 2027-07-28). Low demo value, high "it just works with new servers" value.

### 15. MCP Apps: render a server's interactive UI inside the chat

- **Pitch:** When a tool declares a `ui://` resource, show it in a sandboxed iframe in the conversation (a chart, a
  form, a board). Fall back to text otherwise.
- **Evidence:**
  - [S] MCP Apps announcement, 2026-01-26; ChatGPT, Claude, goose and VS Code named as hosts:
    https://blog.modelcontextprotocol.io/posts/2026-01-26-mcp-apps/
  - [P] Named as an official extension in the 2026-07-28 release (link in idea 14).
  - [P] Copilot: MCP Apps in preview on 2026-12-16 (BeevR roundup).
  - [S] Thoughtworks Radar entry: https://www.thoughtworks.com/en-de/radar/platforms/mcp-apps
  - [S] goose integrated the MCP-UI renderer: https://goose-docs.ai/blog/2026/02/23/goose-v1-25-0
- **Effort:** M
- **Fit:** Good. Tauri's webview makes the iframe host straightforward; the security review is the real cost. Strong
  demo value. No keyword hits for `ui://` in the repo.

### 16. Fork a conversation from any message; rewind code and chat separately

- **Pitch:** "Fork from here" opens a new chat with the history up to that message, leaving the original untouched.
  Rewind offers three choices: code only, chat only, both. Add an undo for an accidental rewind.
- **Evidence:**
  - [S] Claude Code checkpointing docs: https://code.claude.com/docs/en/checkpointing
  - [S] Kiro checkpoints and fork: https://kiro.dev/docs/checkpoints/
  - [S] Warp conversation forking: https://docs.warp.dev/agents/local-agents/interacting-with-agents/conversation-forking/
  - [S] Cursor forum requests for fork-from-here and undo of reverts:
    https://forum.cursor.com/t/it-would-be-useful-to-have-an-undo-for-accidental-checkpoint-reverts-easier-chat-forking-and-partial-rollbacks/115277
  - [P] Antigravity v2.39.0 listed "conversation forking" as a headline (Product Hunt digest 2026-12-15):
    https://github.com/HuggerHustle/ai-radar/issues/484
- **Effort:** S to M
- **Fit:** Good. Checkpoints with compare/restore exist; forking plus the three-way rewind completes them.

### 17. The agent checks its own UI work in a browser and attaches proof

- **Pitch:** For web projects, the agent opens the dev server in a built-in browser pane, clicks through, and
  attaches a proof bundle to the review: screenshots, console errors, failed network calls.
- **Evidence:**
  - [S] VS Code built-in browser tools for agents: https://code.visualstudio.com/docs/agents/run/browser-tools
  - [S] "Your coding agent should watch its own work run" (2026-06-27):
    https://rajiv.com/blog/2026/06/27/your-coding-agent-should-watch-its-own-work-run/
  - [S] ProofShot (Show HN): https://github.com/belinwu/proofshot
  - [S] Argument that screenshots alone are not enough; include console and state:
    https://dev.to/eliofbm/screenshots-are-not-browser-state-4h3n
  - [S] Kiro added Playwright and agent-browser: https://kiro.dev/changelog/web/playwright-and-agent-browser-support/
- **Effort:** M to L
- **Fit:** Good. Code view has terminals and review; a proof bundle makes idea 2 stronger. Check the license of any
  browser driver before bundling.

### 18. Privacy airlock: redact personal data and secrets before a cloud call

- **Pitch:** A local filter (rules plus a small local model) finds names, emails, IDs and keys in the outgoing
  prompt, replaces them with placeholders, and restores them in the reply. Per-project rule: "sensitive content goes
  to a local model only". The user sees what was masked.
- **Evidence:**
  - [S] Local proxy pattern: https://blog.logrocket.com/build-local-ai-proxy-redact-pii-before-llms/
  - [S] Sensitivity routing with reversible pseudonyms:
    https://dev.to/micelclaw/pii-aware-routing-how-to-use-cloud-ai-and-keep-your-sensitive-data-local-1m40
  - [S] OpenAI Privacy Filter, said to be Apache-2.0, released April 2026 [U: license and date not checked on the
    model card]: https://thenewstack.io/?p=22820788
  - [S] June 2026 overview: https://pctechmag.com/2026/06/pii-redaction-for-llms-in-2026
- **Effort:** M
- **Fit:** Very strong for this product specifically: free API tiers often allow training on prompts, so users of a
  free-first router have more reason than most to want this. The repo has redaction code already (13 files match
  "redact", probably for logs and remote), so there is something to build on.

### 19. Free-tier headroom radar

- **Pitch:** One panel showing, per provider and model: requests left in the current window if the provider reports
  it, the cooldown countdown, and what the router will try next. Not money: requests, tokens per minute and reset
  times only.
- **Evidence:**
  - [S] OmniRoute (open source free-tier gateway) shows quota snapshots and reset countdowns; star counts and
    provider counts vary wildly between listings [U]: https://github.com/diegosouzapw/OmniRoute
  - [S] Free tiers keep shrinking and changing in 2026 (Gemini 2.5 Pro off the free tier in April, GitHub Models
    closed in July; sources disagree on Cerebras and Mistral) [U]:
    https://openrouter.ai/blog/tutorials/free-llm-apis-compared/ and
    https://dev.to/owen_fox/free-llm-api-tiers-ranked-2026-gemini-xai-deepseek-aws-which-free-credits-are-actually-usable-4f3l
  - [S] XDA: people leave Claude Code for open clients because of 5-hour and weekly limits:
    https://www.xda-developers.com/switched-to-claude-code-open-source-rival-and-stopped-worrying-about-rate-limits/
- **Effort:** S
- **Fit:** Core to the motto. Cooldowns are tracked already; this shows them. Keep it strictly to rate limits so it
  never becomes a credits UI. Do not copy OmniRoute's subscription-reuse features: some of them look like the
  unofficial-proxy category that is out of bounds.

### 20. Model churn guard: retired and renamed models handled for the user

- **Pitch:** The catalog knows when a model was retired or replaced. Saved presets, automations and council roles
  that point to a dead model show a one-click "switch to the successor" instead of failing with a 404.
- **Evidence:**
  - [P] December 2026: five models retired from Copilot on 2026-12-14, two more on 12-18, defaults changed in Codex
    and Claude Code within days (BeevR roundup).
  - [S] "Your coding agent will change next year":
    https://dev.to/steve-o/your-coding-agent-will-change-next-year-dont-let-your-backlog-go-with-it-182j
  - Repo: site-facts.md already records NVIDIA models answering 404/410.
- **Effort:** S to M
- **Fit:** Strong. With about 50 providers, churn is a weekly event for Polymind.

### 21. Hooks, compatible with the Claude Code format

- **Pitch:** Scripts that run at fixed points (before a tool call, after an edit, when the agent stops): block a
  command, run the formatter, send a notification. Read existing `.claude/settings.json` hooks so users bring theirs.
  Agents cannot edit hook files.
- **Evidence:**
  - [S] Hooks compared across agents (2026-10-03); no shared standard, but Cursor loads Claude Code hooks by default:
    https://www.digitalapplied.com/blog/ai-coding-agent-hooks-compared-tool-interception and
    https://cursor.com/docs/agent/third-party-hooks
  - [S] Codex hooks: https://developers.openai.com/codex/hooks.md
  - [P] Kiro Crew 0.15.0 blocked agents from changing hooks (2026-12-11); Claude Code added enterprise-managed hooks
    (2026-12-03) (BeevR roundup).
- **Effort:** M
- **Fit:** Good. Plugins in the Claude Code style are supported; "hooks" appears in 17 files, so part of this may
  exist. Verify before planning.

### 22. Spec mode on top of Plan mode

- **Pitch:** For bigger work, the agent first writes `requirements.md`, `design.md` and `tasks.md` in the project.
  The user edits them. Each task then runs as its own agent run (and shows on the board from idea 1).
- **Evidence:**
  - [S] "Spec-driven development in 2026":
    https://dev.to/krlz/spec-driven-development-in-2026-what-it-is-the-tooling-and-how-teams-actually-use-it-2fk2
  - [S] GitHub Spec Kit (MIT; check before reuse): https://raw.githubusercontent.com/github/spec-kit/HEAD/AGENTS.md
  - [S] Kiro: specs as the unit of work:
    https://builder.aws.com/content/3DbBI7LQgNIcs6UUj7IPPvqFHOp/aws-kiro-the-agentic-ide-that-makes-specs-the-unit-of-work
  - [S] AI Engineer World's Fair 2026 talk:
    https://www.ai.engineer/talks/IddXPepIAS4-using-spec-driven-development-production-workflows
- **Effort:** S to M
- **Fit:** Good, and it helps weak models most: small, well-specified tasks are where free models succeed.

### 23. Local model "agent readiness" test

- **Pitch:** Before a local model is offered for agent work, Polymind runs a two-minute probe: can it call tools,
  follow a multi-step loop, produce valid edits? The result shows as a badge (chat only / tools OK / agent OK).
- **Evidence:**
  - [S] Guides stress that tool-call fidelity matters more than benchmark scores for agents:
    https://www.kunalganglani.com/blog/best-local-model-agentic-coding
  - [S] Capability table for open models driving tools: https://d-central.tech/local-llm-agent-capability/
  - [S] Benchmark of local coding models on realistic tasks:
    https://dev.to/kuroko1t/benchmarking-local-coding-llms-11-realistic-tasks-232-runs-and-the-bugs-my-bench-found-in-my-46pl
  - [U] Specific model names in these guides (for example "Qwen 3.6 27B", "Gemma 4 12B") come from low-quality
    sources and conflict with each other. Do not print model recommendations from them.
- **Effort:** S
- **Fit:** Strong. Extends the hardware-aware recommendations with a measured answer instead of a guess. The same
  probe is useful for free cloud models.

### 24. llama.cpp server as a first-class local runtime

- **Pitch:** Detect and manage a plain `llama-server` next to Ollama and LM Studio, including its model switching.
- **Evidence:**
  - [S] Secondary write-up of an r/LocalLLaMA thread "Stop using Ollama" (1,175 upvotes, 345 comments); the thread
    itself was not reachable [U]:
    https://dev.to/jamilxt/1175-redditors-just-told-you-to-stop-using-ollama-heres-why-local-ai-tooling-got-serious-2eia
  - [S] The Batch: llama.cpp reached 1.0: https://www.deeplearning.ai/the-batch/llama-cpp-makes-it-official/
  - [U] Late-2026 version numbers for llama.cpp, Ollama and LM Studio conflict across sources.
- **Effort:** S to M
- **Fit:** Good; llama.cpp is MIT. Transcription already tries a local whisper.cpp server, so the pattern exists.

### 25. Local voice loop: push-to-talk in, spoken summaries out

- **Pitch:** Hold a key, speak the request; the transcript is cleaned up with project vocabulary (file and symbol
  names). Optional spoken one-line status when a long run finishes. All on the device.
- **Evidence:**
  - [S] Voice mode reached Claude Code in March 2026 (third-party write-up):
    https://flaviocopes.com/ai-glossary/voice-mode/
  - [S] Voice coding tool comparison 2026: https://zackproser.com/blog/voice-coding-tools-comparison-2026
  - [S] Local voice models overview (Parakeet, Whisper, Moonshine, Kokoro):
    https://llmconfigurator.com/en/blog/local-voice-models-2026
  - [S] Hugging Face speech-to-speech pipeline with a local Realtime-compatible server:
    https://raw.githubusercontent.com/huggingface/speech-to-speech/main/README.md
  - [U] Voxtral TTS license is reported as Apache-2.0 by one source and CC-BY-NC by another. Check the model card;
    Kokoro is reported Apache-2.0.
- **Effort:** M
- **Fit:** Good. A Talk screen, dictation and whisper.cpp support exist. The new parts are project-aware cleanup and
  spoken status. Turkish support needs Whisper-class models; Parakeet and Moonshine are English-centred [S].

### 26. Meetings: your rough notes merged with the transcript, and questions across meetings

- **Pitch:** Type rough notes during the call; afterwards Polymind expands them using the transcript and marks which
  lines came from you. "Ask my meetings" searches every past meeting with citations.
- **Evidence:**
  - [S] TechCrunch on Talat, local-only meeting notes (2026-03-24):
    https://techcrunch.com/2026/03/24/talats-ai-meeting-notes-stay-on-your-machine-not-in-the-cloud/
  - [S] Open-source alternatives (Meetily, Anarlog, Yogurt): https://openalternative.co/alternatives/granola
  - [S] Claims of a class action against Granola since July 2026 and an offline Google notes app on 2026-10-06 come
    from vendor comparison pages [U]: https://blog.buildbetter.ai/best-granola-alternatives-private-meeting-notes-2026/
- **Effort:** S to M
- **Fit:** Strong. Recording, transcripts, summaries and the knowledge library already exist; this joins them.

### 27. Install MCP servers from the official registry, with hash-checked bundles

- **Pitch:** The marketplace reads the official MCP Registry (and server cards for remote servers) in addition to the
  bundled catalog. MCPB bundles are verified against the registry's SHA-256 before install.
- **Evidence:**
  - [S] Registry docs: metaregistry; MCPB entries must carry `fileSha256`: https://modelcontextprotocol.io/registry/package-types
  - [S] Server Cards, SEP-2127, status Final: https://modelcontextprotocol.io/seps/2127-mcp-server-cards
  - [U] Whether the registry API is formally GA: one page still lists "Registry API v1 GA" as being ideated.
  - Repo: ROADMAP.md says most bundled catalog entries are unverified package names.
- **Effort:** M
- **Fit:** Good. Replaces a hand-kept list with a maintained source and fixes a known weakness.

### 28. Elicitation: servers can ask the user a question mid-call

- **Pitch:** When a tool needs input, show a small form (form mode) or, for sign-ins and anything sensitive, a
  consent prompt that opens the server's URL in the system browser (URL mode). Secrets never pass through the model.
- **Evidence:**
  - [S] Spec: clients that declare elicitation must support at least one mode; sensitive data must use URL mode:
    https://modelcontextprotocol.io/specification/2026-07-28/client/elicitation
  - [S] URL mode explainer: https://workos.com/blog/mcp-url-mode-elicitation
  - [S] Cloudflare added client elicitation (2026-07-13):
    https://developers.cloudflare.com/changelog/post/2026-07-13-mcp-client-elicitation/
- **Effort:** S to M (part of idea 14)
- **Fit:** Good. No keyword hits for elicitation in the repo. The remote phone client could answer these too.

### 29. Speak ACP: show up inside Zed and JetBrains, and host any ACP agent

- **Pitch:** Two directions. (a) Polymind as an ACP agent, so its router and free models can be picked inside Zed and
  JetBrains IDEs. (b) Polymind as an ACP client, so any agent in the ACP Registry runs in a Polymind chat without a
  custom bridge.
- **Evidence:**
  - [S] ACP Registry live, 2026-01-28: https://zed.dev/blog/acp-registry and
    https://blog.jetbrains.com/ai/2026/01/acp-agent-registry/
  - [S] JetBrains AI Assistant ACP help: https://www.jetbrains.com/help/ai-assistant/acp.html
  - [S] Protocol site (v2 has its own elicitation): https://agentclientprotocol.com/protocol/v2/elicitation
- **Effort:** M each
- **Fit:** Good. The CLI bridges (Claude Code, Codex, Gemini) are hand-written and partly unverified per
  site-facts.md; ACP could replace some of that work. Direction (a) is free distribution into two editors.

### 30. Local run timeline and replay, with optional OpenTelemetry export

- **Pitch:** Every agent run has a timeline: model calls, tool calls, approvals, fallbacks, tokens, latency. Replay a
  run step by step to see where it went wrong. Optional export to a local OTLP endpoint, off by default.
- **Evidence:**
  - [S] OpenTelemetry blog on GenAI observability (2026): https://opentelemetry.io/blog/2026/genai-observability/
  - [P] Codex 0.177.0 added OpenTelemetry export (2026-12-11); Kiro added it on 2026-11-30 (BeevR roundup).
  - [S] The conventions model single calls well but not whole agent sessions:
    https://dev.to/gabrielanhaia/opentelemetry-genai-semantic-conventions-your-llm-traces-should-look-like-this-in-2026-3ff6
  - [U] Whether the GenAI conventions are stable: sources disagree.
  - [U] I found no open desktop app that combines local traces and session replay; absence in one search is weak
    evidence of a gap.
- **Effort:** M
- **Fit:** Good, and consistent with "no telemetry": the data stays in the local store. Also the best debugging tool
  for the router itself.

### 31. First run that ends in a finished task within five minutes

- **Pitch:** After (or instead of) the key wizard, offer three concrete starter tasks that produce a real result:
  "explain this folder", "summarize this recording", "ask three models and compare". Show value first, explain
  features afterwards. No empty screens.
- **Evidence:**
  - [S] Onboarding for AI tools: the moment that matters is the first real delegated task:
    https://www.dench.com/blog/onboarding-for-ai-tools
  - [S] First five minutes for agent products (2026-03-29):
    https://zylos.ai/research/2026-03-29-ai-agent-onboarding-ux-first-five-minutes/
  - [S] Under five minutes to first result as the developer-tool target:
    https://business.daily.dev/resources/developer-onboarding-optimization-from-first-click-to-paying-customer/
  - [U] The statistics in these posts come from vendors and could not be traced.
- **Effort:** S
- **Fit:** Strong. ROADMAP.md says keyless free models are best-effort only, so the first run is the riskiest moment.
  A local-model or CLI-login path as an equal first choice would help.

### 32. Shared setup for a team through a git repo

- **Pitch:** Point Polymind at a git repo holding the team's rules files, skills, MCP server list (without secrets)
  and model presets. Everyone pulls the same setup; keys and chats stay personal.
- **Evidence:**
  - [S] Practitioner taxonomy: shared brain (same context files, private chats) is the level that works; shared
    logins and shared sessions cause trouble: https://thenewstack.io/the-next-era-of-ai-from-single-user-to-team-collaboration/
  - [P] Cursor shared team agents no longer load personal secrets and skills (2026-12-07) (BeevR roundup).
  - [S] Codex app: browse skills your team created: https://developers.openai.com/codex/app/features
- **Effort:** S to M
- **Fit:** Good. The README already addresses "teammates". No server, no accounts, nothing leaves the machine except
  through the user's own git remote.

### 33. Skill and plugin safety check before install

- **Pitch:** Before installing a skill or plugin: show every script it can run, scan for hidden instructions and
  network calls, show the source repo and commit, and pin that commit.
- **Evidence:**
  - [P] Codex CLI 0.174.0 added signature checks for plugins (2026-12-04) (BeevR roundup).
  - [S] A dev guide reports 341 malicious skills found by early 2026 [U: no primary source]:
    https://dev.to/serenitiesai/ai-agent-skills-guide-2026-build-skills-for-16-ai-tools-1jea
  - [S] Sophos on the "lethal trifecta" and blast radius:
    https://www.sophos.com/blog/inside-the-lethal-trifecta-blast-radius-reduction-in-ai-agent-deployments
- **Effort:** S to M
- **Fit:** Good. Two collections are bundled as opt-in; the same preview pattern as the MCP install preview.

### 34. Per-parameter permission rules and a "trifecta" warning

- **Pitch:** Rules such as "allow `git push` only to this remote" or "this MCP tool only with `repo = mine`". A
  warning when one chat combines private data, untrusted content and a way to send data out.
- **Evidence:**
  - [P] Claude Code 2.1.352 added per-parameter MCP tool permission rules (2026-12-17); Antigravity added enterprise
    MCP allowlists (12-08) and browser URL allowlists (12-15) (BeevR roundup).
  - [S] Sophos, lethal trifecta (link in idea 33).
  - [S] NVIDIA: tightly scoped allowlists reduce approval fatigue (link in idea 5).
- **Effort:** M
- **Fit:** Good. Extends the roadmap's "MCP governance" (allow/deny globs, read-only mode).

### 35. Generative UI in answers from a fixed component catalog (A2UI)

- **Pitch:** The model can answer with a small declarative UI (table with sorting, form, chart, date picker) drawn by
  Polymind's own components. The model can only pick from an approved catalog, so no arbitrary HTML runs.
- **Evidence:**
  - [S] A2UI 1.0, November 2026: https://developers.googleblog.com/en/a2ui-10-build-delightful-fast-reliable-agentic-experiences/
  - [S] InfoQ, July 2026: https://infoq.com/news/2026/07/google-a2ui-genui
  - [S] A2UI v0.9 added MCP, AG-UI and A2A transports: https://developers.googleblog.com/en/a2ui-v0-9-generative-ui/
  - [U] License of the A2UI renderer code was not checked. Adoption claims are vendor announcements.
- **Effort:** M
- **Fit:** Medium. Overlaps with MCP Apps (idea 15); do one first. Weak free models may produce invalid UI
  descriptions, so validation must be strict.

### 36. A2A endpoint on the local gateway

- **Pitch:** The gateway publishes an agent card and accepts A2A tasks, so other agent systems on the machine or LAN
  can hand work to a Polymind agent, with the same gateway keys and approvals.
- **Evidence:**
  - [S] A2A v1.0 (March 2026) with signed agent cards; 150+ organizations at the one-year mark (self-reported):
    https://www.linuxfoundation.org/press/a2a-protocol-surpasses-150-organizations-lands-in-major-cloud-platforms-and-sees-enterprise-production-use-in-first-year
  - [S] A2A joins the Agentic AI Foundation (August 2026): https://aaif.io/blog/a2a-joins-aaif
- **Effort:** M
- **Fit:** Medium to low for individual users today; adoption is mostly enterprise. Cheap to add later because the
  gateway and "Polymind as MCP server" exist. Listed for completeness, not urgency.

### 37. Shared room: teammates and their agents in one thread

- **Pitch:** A room where several people and their Polymind agents talk in one thread, relayed end-to-end encrypted
  through the existing relay. Each person's agent uses that person's own keys.
- **Evidence:**
  - [P] Product Hunt digest 2026-12-15: Filament (171 votes), "group chat where people and their AI agents share
    conversations"; DFIRST (293 votes), shared agent for a team: https://github.com/HuggerHustle/ai-radar/issues/484
  - [P] Cursor cloud agents became shared team agents on 2026-12-07 (BeevR roundup).
  - [S] SquidHub: https://www.producthunt.com/products/squidhub
- **Effort:** L
- **Fit:** Medium. Technically possible with the relay, but it is a new product surface with new trust questions.
  Idea 32 gives most of the team benefit at a fraction of the cost.

### 38. Desktop control ("computer use") limited to apps you grant

- **Pitch:** An agent can see and click in named apps only, with a visible cursor, a stop key, and per-app approval.
- **Evidence:**
  - [P] Copilot added computer use on 2026-12-15 (BeevR roundup).
  - [S] OpenCUA open models, 45% on OSWorld-Verified for the 72B model: https://arxiv.org/abs/2508.09123
  - [S] September 2026 guide listing open agents that work with local models:
    https://pinggy.io/blog/control_computer_with_ai_agents/
  - [P] Enio on Product Hunt, open-source local agent that runs tasks on a Mac (85 votes) (digest above).
- **Effort:** L
- **Fit:** Low to medium now. It needs vision models that free tiers rarely offer reliably, and the security surface
  is large. High demo value, high risk. Park it behind the sandbox work.

---

## Demo moments: eight features that read well in a 60-second video

What people react to in demos, from the sources above: visible parallelism, a phone in the frame, the agent catching
its own mistake, something appearing where a wall of text used to be, and a hard problem solved without a paid plan.
(This list is my judgment; I found no reliable source on what makes agent demos spread [U].)

1. **Three agents, three worktrees, one board** (idea 1). Split screen, three cards moving from "running" to
   "review" at once. Five seconds, no narration needed.
2. **Approve from the lock screen** (idea 8). Laptop on the desk, phone buzzes, thumb taps Approve, the diff lands on
   the laptop behind it. Add the line "end-to-end encrypted, self-hostable relay".
3. **The free model that would not give up** (ideas 4 and 19). Start `/goal`, show a provider hitting its rate limit,
   the radar flipping to the next free model, tests going green. Message: hours of work, zero paid plans.
4. **Caught by a second opinion** (idea 3). The coding model says "done"; a different model's card slides in: "the
   empty-list case fails"; the agent fixes it. Shows the point of having many models in one shot.
5. **The MCP server that changed its story** (idea 6). A red diff: "this tool's description changed since you
   approved it", with the injected sentence highlighted. Security made visible in three seconds.
6. **A chart inside the chat** (idea 15). Ask a question, an interactive board or chart from an MCP server appears in
   the conversation, the user drags something.
7. **Blind taste test** (idea 13). Two answers labelled A and B, the user clicks the better one, names flip over: the
   free model won. Then "use this for my summaries".
8. **Talk, walk away, get a message** (ideas 10 and 25). Hold a key, say "watch the build and tell me if it breaks",
   close the laptop lid halfway; a Telegram message arrives on the phone.

Runner-up: the privacy airlock (idea 18) with names visibly turning into placeholders as the prompt leaves, then
turning back in the answer.

---

## Things I could not verify (collected)

- Direct Reddit, LinkedIn and X content. Every community claim here is through a secondary source.
- The r/LocalLLaMA "Stop using Ollama" thread numbers (from one dev.to post).
- Current local model names and rankings; sources conflict and some list models that may not exist.
- Version numbers of llama.cpp, Ollama and LM Studio in late 2026.
- Whether the OpenTelemetry GenAI conventions are stable.
- Whether the official MCP Registry API is formally GA; which path server cards settle on (several `.well-known`
  proposals exist).
- The full MCP Apps client matrix (official page not retrieved).
- "341 malicious skills", OmniRoute's star and provider counts, and all vendor-reported adoption numbers (Agent
  Skills 70+ platforms, A2A 150+ organizations).
- Licenses of: OpenAI Privacy Filter, Voxtral TTS, the A2UI renderers, any browser driver. Check before bundling.
  Known non-permissive or non-standard among the tools named: Cherry Studio (AGPL-3.0), LobeHub and Open WebUI
  (source-available with extra conditions), Msty (closed). Look, do not copy.
- The Granola class action and Google's offline notes app (vendor comparison pages only).
- A Perplexity "model council" feature: searched, not found.
- Polymind's current state of memory storage, hooks and redaction: keyword hits only, code not read.
