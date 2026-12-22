> Date: 2026-12-22. Copied verbatim from the research session scratchpad so roadmap links stay valid; the text below the line is unchanged.
> How it was produced: one AI research agent used the GitHub CLI (repo metadata, most-upvoted issues, release notes, READMEs) on about 40 comparable projects; read-only. Msty and LM Studio rows come from the agent's memory.
> How far to trust it: Medium. Issue numbers and licences were read on 2026-12-22 but star counts and comment counts are rough signals; items marked (verify) were not checked in Polymind's code. Re-check a licence file before copying any code.

---

# Polymind: feature ideas from comparable open-source projects

Researched 2026-12-22 with `gh` (repo metadata, most-upvoted issues sorted by thumbs-up, recent release notes, READMEs).
Read-only; nothing starred, forked or commented.

How to read the evidence: issue numbers are from each repo's "most +1" list (open and closed). The figure after an
issue, for example "(73c)", is its comment count, used here as a rough signal of interest. I did not fetch exact
reaction counts.

"Polymind has / lacks" is based on README.md, docs/ROADMAP.md, docs/site-facts.md and keyword greps over `crates/`
and `apps/ui/ui/src/polymind`. Items marked **(verify)** are where a grep hit existed but I did not read the code.

Not verified this session: **Msty** and **LM Studio** are closed-source with no public issue tracker for the app, so
their rows come from my own knowledge of the products, not from data gathered today.

## 1. Licence table (code reuse allowed only from MIT / Apache / BSD)

| Project | Stars | Licence | Reuse code? | Note |
|---|---|---|---|---|
| [cline/cline](https://github.com/cline/cline) | 72k | Apache-2.0 | yes | JetBrains plugin is not open source |
| [RooCodeInc/Roo-Code](https://github.com/RooCodeInc/Roo-Code) | 24k | Apache-2.0 | yes | **archived**, last push 2026-05-15 |
| [Kilo-Org/kilocode](https://github.com/Kilo-Org/kilocode) | 28k | MIT | yes | |
| [OpenHands/OpenHands](https://github.com/OpenHands/OpenHands) | 96k | MIT | yes (check for an enterprise folder before copying) | |
| [aaif-goose/goose](https://github.com/aaif-goose/goose) (was block/goose) | 58k | Apache-2.0 | yes, and it is Rust | now under the Linux Foundation AAIF; `oi-kit` crates |
| [Aider-AI/aider](https://github.com/Aider-AI/aider) | 51k | Apache-2.0 | yes | last push 2026-05-22; users ask about its future (#4648, #4149) |
| [continuedev/continue](https://github.com/continuedev/continue) | 37k | Apache-2.0 | yes | |
| [zed-industries/zed](https://github.com/zed-industries/zed) | 97k | mixed: GPL-3.0 / AGPL-3.0 / some Apache-2.0 crates | **ideas only** unless a crate's own licence file says Apache | |
| [anomalyco/opencode](https://github.com/anomalyco/opencode) (was sst/opencode) | 235k | MIT | yes | |
| [openai/codex](https://github.com/openai/codex) | 140k | Apache-2.0 | yes, and it is Rust | already named in ROADMAP as the CLI base |
| [google-gemini/gemini-cli](https://github.com/google-gemini/gemini-cli) | 110k | Apache-2.0 | yes | |
| [anthropics/claude-code](https://github.com/anthropics/claude-code) | 160k | no open licence | **ideas only** | |
| [LibreChat-AI/LibreChat](https://github.com/LibreChat-AI/LibreChat) | 48k | MIT | yes | |
| [open-webui/open-webui](https://github.com/open-webui/open-webui) | 162k | custom "Open WebUI License" (branding clause) | **ideas only** | |
| [janhq/jan](https://github.com/janhq/jan) | 47k | LICENSE file is Apache-2.0 text (GitHub shows "Other") | probably yes, re-check the file you copy from | Tauri app, close to Polymind's stack |
| LM Studio | n/a | closed (only [lms CLI](https://github.com/lmstudio-ai/lms) is MIT) | **ideas only** | |
| [Mintplex-Labs/anything-llm](https://github.com/Mintplex-Labs/anything-llm) | 70k | MIT | yes | |
| Msty | n/a | closed | **ideas only** | |
| [CherryHQ/cherry-studio](https://github.com/CherryHQ/cherry-studio) | 55k | AGPL-3.0 | **ideas only** | |
| [lobehub/lobehub](https://github.com/lobehub/lobehub) (was lobe-chat) | 87k | custom "LobeHub Community License" | **ideas only** | |
| [khoj-ai/khoj](https://github.com/khoj-ai/khoj) | 39k | AGPL-3.0 | **ideas only** | cloud service being wound down (2.0.0-beta.26 notes) |
| [openinterpreter/openinterpreter](https://github.com/openinterpreter/openinterpreter) | 69k | Apache-2.0 (per GitHub today) | yes, re-check | rewritten in Rust (`rust-v0.0.x` tags) |
| [voideditor/void](https://github.com/voideditor/void) | 29k | MIT | yes | users ask "is this project dead?" (#912) |
| [TabbyML/tabby](https://github.com/TabbyML/tabby) | 34k | Apache-2.0 outside `ee/` | yes outside `ee/` | **archived**, last push 2026-06-30 |
| [openclaw/openclaw](https://github.com/openclaw/openclaw) | 397k | MIT | yes (already Polymind's UI base) | |

Extra projects found while looking at what is trending in 2026:

| Project | Stars | Licence | Why it matters |
|---|---|---|---|
| [tashfeenahmed/freellmapi](https://github.com/tashfeenahmed/freellmapi) | 68k | MIT | The closest thing to Polymind's motto: 87 free providers behind one endpoint. Created in 2026. |
| [anomalyco/models.dev](https://github.com/anomalyco/models.dev) | 8k | MIT | Open model database; goose and opencode now build their provider lists from it. |
| [pingdotgg/t3code](https://github.com/pingdotgg/t3code) | 108k | MIT | Desktop + phone control of CLI agents, the same shape as Polymind's remote access. |
| [stablyai/orca](https://github.com/stablyai/orca) | 204k | MIT | Fleet of agents on your own subscriptions; bots from Slack/Linear/GitHub; mobile app. |
| [paperclipai/paperclip](https://github.com/paperclipai/paperclip) | 124k | MIT | "Company" of agents: goals, org chart, task board. |
| [agentclientprotocol/agent-client-protocol](https://github.com/agentclientprotocol/agent-client-protocol) | 5k | Apache-2.0 | ACP: one protocol between editors/apps and agents. |
| [generalaction/emdash](https://github.com/generalaction/emdash) | 6k | Apache-2.0 | Parallel coding agents in worktrees. |
| [musistudio/claude-code-router](https://github.com/musistudio/claude-code-router) | 39k | MIT | Local router that points CLI agents at other models. |
| [Zackriya-Solutions/meetily](https://github.com/Zackriya-Solutions/meetily), [fastrepl/anarlog](https://github.com/fastrepl/anarlog) | 34k, 13k | MIT, MIT | Local meeting notes; direct comparison for Polymind Meetings. |
| [gastownhall/beads](https://github.com/gastownhall/beads) | 30k | MIT | Issue-tracker-style memory for coding agents. |
| [JuliusBrussee/caveman](https://github.com/JuliusBrussee/caveman) | 128k | Apache-2.0 | Terse replies + compaction proxy; same idea as Polymind's token saver, and proof that people want it. |
| [QwenLM/qwen-code](https://github.com/QwenLM/qwen-code) | 32k | Apache-2.0 | Gemini CLI fork with a free-tier sign-in. |
| [siteboon/claudecodeui](https://github.com/siteboon/claudecodeui), [winfunc/opcode](https://github.com/winfunc/opcode), [chatboxai/chatbox](https://github.com/chatboxai/chatbox) | | AGPL / AGPL / GPL | **ideas only** |

Out of bounds for Polymind, seen while searching (do not copy the approach): projects that reuse other apps' login
sessions to give "free unlimited" access, such as `Ebony-Vinyl/dsh-our-free-model` and `router-for-me/CLIProxyAPI`.
They are the reverse-engineered proxy pattern the constraints forbid.

## 2. Per-project notes: what users love, what they complain about

- **Cline.** Love: human-in-the-loop edits, wide provider list, now a desktop app (Tauri), CLI, SDK. v4.1.29
  (2026-12-16) added a Local Models tab with hardware fit, context-length slider, pull by Hugging Face link, and a
  trusted-folder prompt. Complaints: weak models fail on its prompts (#5915, 62c; #1418, 68c; #14453), empty or
  unparsable responses (#7262, 40c), context and large-file handling (#4389, #13263), stale model lists (#10469),
  no Chinese UI (#12518), multi-root workspaces (#653).
- **Roo Code** (archived). Loved for custom modes and the Orchestrator ("Boomerang") subtask tree. Open asks when it
  stopped: MCP OAuth 2.1 (#8119), `.agents/skills` (#11368), prompt-based hooks (#11504), agent-trace (#11185).
  Lesson: subscription-token reuse broke (#10566).
- **Kilo Code.** Love: free gateway models without sign-in (`kilo-auto/free`), autocomplete. Complaints: compaction
  ("horrible", #9494; fails on 32K local models, #11076; fails on free models, #12628), reasoning eats the whole
  output limit (#10558), forced redesign (#8108), confusing cloud session history (#11388), autocomplete tied to their
  own provider (#4498, 52c; #3058).
- **OpenHands.** Love: issue-to-PR automation, "factories" dashboards for automations, per-run budgets for prompt
  automations (v1.56). Asks: several repos at once (#7752), group conversations by workspace (#15677), task queue with
  concurrency control (#18593), knowledge base / playbooks / skills (#16315), slash commands and `/help` (#15583).
  Complaints: Docker sandbox is slow and heavy (#8555, #5325), conversation keeps a stale key after rotation (#16356).
  Their macOS build is unsigned too.
- **Goose.** Love: Rust, recipes, extensions = MCP, desktop + CLI, ACP. Recent: provider list from models.dev
  (v1.64), PostToolUse hooks get the result, verified elicitation requester (v1.62), warning when reasoning uses up
  the output budget. Asks: regex allow/ask/deny shell rules (#11399, 19c), OS sandbox (#12805, 17c), skills over MCP
  (#12068, 25c), A2A (#13388), per-model compaction threshold (#12933), consistent reasoning settings (#10821),
  Flatpak (#6602, 32c), rate-limit handling (#887).
- **Aider.** Love: repo map, git-native commits, architect/editor split, benchmarks. Asks never delivered: MCP
  (#3314, #2525), GitHub Copilot as provider (#2227, 215c), "learn from Claude Code" (#3362, 50c), confirm each change
  (#649, 39c). Project momentum is the main complaint.
- **Continue.** Love: autocomplete with any model, config as YAML. Complaints: keys in plain text (#1729, 27c), MCP
  servers cannot find `npx` because of PATH differences (#4791, 32c), apply/diff errors (#4478).
- **Zed agent panel.** Love: speed, ACP external agents, thread import (v1.33). Biggest complaint relevant to us:
  downloading Node and npm packages without asking (#12589, 105c).
- **OpenCode.** Love: MIT, any provider, desktop/web/TUI, GUI plugins, export to Markdown/JSON, inline HTML preview,
  screen-reader mode, "Persistent" mode (v2.6.7). Asks: auto-mode classifier for approvals (#37564), limit on parallel
  subagents (#27110), "Retry now" during rate-limit countdown (#15988, 23c), fork/revert from an assistant message
  (#8689), auto-discover models from OpenAI-compatible endpoints (#6231, 63c), voice input (#4695, 36c). Complaints:
  free tier trouble megathread (#59387, 504c), subscription sign-in broke (#7410, 386c), UI redesign removed the
  sidebar (#48882, 61c), billing (#45278).
- **Codex CLI.** Love: Rust, OS sandbox, app-server. Asks: LSP (#8745, 73c), `/undo` and `/rewind` (#9203, 109c;
  #11626, 62c), sound when done (#3962, 62c), exclude sensitive files (#2847, 93c), hooks (#2109, 76c), remote control
  (#9224) and remote development (#10450, 179c), Linux desktop app (#11023, 207c), PDF support (#1797). Complaints:
  destructive command incident (#59060, 440c), questions auto-resolve after 60 s (#28969, 101c), background daemon on
  by default (#48195), log writes wearing out SSDs (#28224, 157c).
- **Gemini CLI.** Love: generous free sign-in, policies in TOML, extensions. Complaints: agent loop stalls for hours
  (#22141, 219c), `GEMINI.md` ignored (#13852), policies not applied (#18186), account bans (#29759), slow to add new
  models (#19532, 127c), no per-tool timeout (#3375, 38c), IME input (#1796).
- **Claude Code.** Love: hooks, skills, plugins, subagents, plan mode. Asks: AGENTS.md (#6235, 410c; #31005),
  several accounts (#18435, 284c), several accounts per connector (#27302, 353c), ACP (#6686), XDG paths (#1455, 75c).
  Complaints: usage limits (#16157, 1504c), User-Agent privacy (#107757, 129c).
- **LibreChat.** Love: folders/projects, agents, artifacts, MCP, prompt library. Asks: call mode (#3450), realtime
  API (#4382), MCP elicitation (#11526), MCP progress (#8221), MCP Apps (#10641), ask before tool call (#5580),
  export/import of all chats (#3768), prompt categories (#3353).
- **Open WebUI.** Love: notes, canvas, channels, arena, usage statistics, skills loaded on demand, "machines"
  (folders connected to a machine with coding agents). Asks: analytics (#21675, 103c), notes (#13464, 47c), data
  sources (#5872), native mobile app (#8414), web push (#28221), audio/video sent natively to multimodal models
  (#23357), `/v1/responses` endpoint (#26700). Complaint: licence changed to a custom one.
- **Jan.** Love: offline first, Tauri, local API server with Trusted Hosts, built-in subagents (explore, research,
  review, debug) each with its own model (v0.8.7), a Shell on/off switch in the tool menu. Asks: reasoning effort
  (#6095), voice input (#6166, 15c), MCP Apps (#7556), MCP auth (#6353), custom headers (#8208), Flatpak (#5416).
  Complaint: downloads models on start without asking (#7834).
- **LM Studio** (from memory). Loved for the model browser with quantization choice and "will it fit" hints, GPU
  offload and context sliders, per-model presets, headless server, MLX on Apple silicon, structured output.
- **AnythingLLM.** Love: workspaces with their own documents, agent skills, browser extension, embeddable widget,
  meeting assistant, email approval cards (v1.20), live slide previews for decks. Asks: choose storage folder (#3087,
  34c), several connections of the same provider type (#4493), watch a folder (#3561, #5000), hybrid search (#4338),
  reranker (#4012), knowledge graph (#1008, 14c), deep research (#4204), custom ASR models for meetings (#4899).
- **Msty** (from memory). Loved for split chats (one prompt, several models side by side), branching, knowledge
  stacks, prompt library, personas. Closed source is the common complaint.
- **Cherry Studio.** Love: the Selection Assistant (#6505, 374c, the single most discussed feature), many providers,
  assistants library, backups. Asks: use it as a local API service (#5640, 29c), cross-device sync (#14898), topic
  folders (#13147), multi-agent workflows (#13301), video upload (#11906). Complaints: telemetry connection that
  persisted after opting out (#14387), "version 1 was better" (#20808).
- **LobeHub.** Love: agent marketplace, polished UI, plugins. Complaints: phone app can only chat, no agent abilities
  (#21277); sub-agent model not configurable (#17902); custom licence.
- **Khoj.** Love: second-brain over your notes, Obsidian/Emacs clients, scheduled research. Asks: i18n (#895),
  conversation search (#1381). Complaint: whole UI blocks while a model is generating (#1115).
- **Open Interpreter.** Now a Rust coding agent "for open models". Issues are all about weak-model tool calling
  (#1938, #1950, #2047: prose executed as code when a chunk splits a code fence) and guardrails before shell
  execution (#1953). Good warning list for Polymind's free-model focus.
- **Void.** Asked for: codebase indexing and custom docs (#541), MCP (#445). Failures: small models cannot apply
  edits (#857, #611).
- **Tabby** (archived). Its value was self-hosted completion with repository context; asks were code review of a git
  diff (#1740) and `@` context in chat (#4128).
- **OpenClaw.** Love: channels everywhere, skills, nodes. Asks: secret references instead of raw values in MCP env
  (#76493, 15c), masked secrets the agent cannot read (#10659, 15c), egress allow/deny domains (#39685), fully dynamic
  model discovery (#10687), themes (#28300), read-only channel mode (#54519), more chat platforms (DingTalk #26534,
  78c; Feishu #8650, 69c).

## 3. Ranked feature ideas

Effort: S = days, M = one to three weeks, L = a month or more. Ranking weighs fit with "the more free APIs the
better", how loudly users ask for it, and effort.

### Tier A: makes free APIs actually usable (the motto)

**1. Self-updating, signed model catalog**
- Pitch: new free models, quota changes and dead endpoints reach users without an app update.
- Who has it: freellmapi (signed feed twice a day, but the live feed is a paid tier); goose v1.64 "one provider list backed by the models.dev catalog" ([PR 14122](https://github.com/aaif-goose/goose/pull/14122)); opencode refreshes bundled models.dev snapshots every release; [models.dev](https://github.com/anomalyco/models.dev) is MIT.
- Evidence: stale lists are a top complaint everywhere: cline [#10469](https://github.com/cline/cline/issues/10469), gemini-cli [#19532](https://github.com/google-gemini/gemini-cli/issues/19532) (127c), openclaw [#10687](https://github.com/openclaw/openclaw/issues/10687), Roo's GLM requests (#11438, #12024). Polymind's own ROADMAP says the catalog is "mostly from memory" and NVIDIA models return 404/410.
- Effort: M. Where: `catalog/providers.json` build step that merges models.dev; a signed `catalog.json` on GitHub Releases verified with the existing update key; `pm-router`, `pm-providers/src/models.rs`. Giving the live catalog away free beats freellmapi's paywall.

**2. Quota-aware routing with learned per-key limits**
- Pitch: count requests and tokens per (provider, model, key) per minute and per day, learn the real ceilings from rate-limit headers, and route before hitting a 429 instead of after.
- Who has it: freellmapi ("RPM/RPD/TPM/TPD counters ... that learn providers' reported ceilings").
- Evidence: opencode free-tier megathread [#59387](https://github.com/anomalyco/opencode/issues/59387) (504c); goose [#887](https://github.com/aaif-goose/goose/issues/887); opencode "Retry now" [#15988](https://github.com/anomalyco/opencode/issues/15988) (23c).
- Effort: M. Where: `pm-router/src/state.rs`, `stats.rs`; a "free quota left today" bar per provider in Accounts & models (a request counter, not a money meter, so it stays inside the no-billing rule). Polymind today reacts with cooldowns; this makes it proactive. Add a "Retry now" and "Switch model now" button on the countdown.

**3. Weak-model harness: tool-call rescue and a small-model prompt profile**
- Pitch: free and local models often print tool calls as text, return empty replies or loop; catch and repair those instead of failing the turn.
- Who has it: freellmapi ("plain-text tool calls are rescued into real `tool_calls`"); Open Interpreter targets open models; Cline warns but does not fix.
- Evidence: cline [#5915](https://github.com/cline/cline/issues/5915) (62c), [#7262](https://github.com/cline/cline/issues/7262) (40c), [#1418](https://github.com/cline/cline/issues/1418) (68c), [#14453](https://github.com/cline/cline/issues/14453); roo [#10322](https://github.com/RooCodeInc/Roo-Code/issues/10322); void [#857](https://github.com/voideditor/void/issues/857), [#611](https://github.com/voideditor/void/issues/611); open interpreter [#1938](https://github.com/openinterpreter/openinterpreter/issues/1938), [#2047](https://github.com/openinterpreter/openinterpreter/issues/2047); kilo [#10558](https://github.com/Kilo-Org/kilocode/issues/10558).
- Effort: M. Where: `pm-providers/src/openai_compat.rs` (parse JSON/XML/fenced tool calls out of content, handle fences split across chunks), `pm-engine/src/agentloop.rs` (empty-reply retry on the next model, loop detector), `pm-engine/src/prompt.rs` (short tool set and whole-file edit format for models flagged "small"), per-model capability flags in the catalog.

**4. Gateway parity: Responses API, embeddings, completions, media endpoints, and one-click client setup**
- Pitch: any tool that speaks OpenAI, Anthropic or Gemini wire formats can run on the user's free pool through Polymind's local gateway.
- Who has it: freellmapi (`/v1/responses`, `/v1/completions`, `/v1/embeddings`, images, speech, `/v1beta` Gemini surface, Ollama emulation, and `setup-claude` style commands that back up and merge the client's config); claude-code-router; Jan (local API with Trusted Hosts).
- Evidence: open-webui [#26700](https://github.com/open-webui/open-webui/issues/26700), [#20639](https://github.com/open-webui/open-webui/issues/20639); cline [#13921](https://github.com/cline/cline/issues/13921); goose [#2564](https://github.com/aaif-goose/goose/issues/2564); cherry [#5640](https://github.com/CherryHQ/cherry-studio/issues/5640) (29c).
- Effort: M. Where: `pm-gateway` (today it has `/v1/chat/completions`, `/v1/messages`, `/v1/models` only). Add a "Connect an app" page that writes the config for Claude Code, Codex, Gemini CLI, Cline, Continue and Zed with a backup and an undo. Copy Jan's origin check for browser callers.

**5. Code Mode: let the model write one script that calls many tools**
- Pitch: one model request does the work of ten tool round-trips, which matters most when the free tier allows 30 requests a minute.
- Who has it: goose (Code Mode, see [#13415](https://github.com/aaif-goose/goose/issues/13415)), opencode (`tools.shell` in Code Mode, v2.6.7), kilo (code-mode scripts, [PR 17299](https://github.com/Kilo-Org/kilocode/pull/17299)), Open Interpreter ("code-mode cells").
- Evidence: three of the most active agents shipped it in 2026; it directly cuts request count.
- Effort: M to L. Where: `pm-tools` (a sandboxed script runner that exposes tools and MCP calls as functions, with the same approval gates), `pm-engine`. Reuse goose's Apache-2.0 Rust design as reference.

**6. "Fusion" as a virtual model**
- Pitch: pick `polymind/fusion` in chat or through the gateway; several free models answer in parallel and a judge model writes one answer.
- Who has it: freellmapi (Fusion); Polymind already has compare and council, but not as a selectable model.
- Evidence: it is one of freellmapi's headline features, and it turns many weak free models into one stronger one.
- Effort: S. Where: `pm-gateway/src/routing.rs`, `pm-engine/src/orchestrate.rs` (reuse the `council` / `ask_model` code).

**7. Sticky sessions and a handoff note when the router switches model mid-chat**
- Pitch: keep a conversation on one model while it is healthy; when a fallback happens, pass a compact summary so the new model does not lose the thread.
- Who has it: freellmapi ("sticky sessions & context handoff").
- Evidence: kilo compaction complaints ([#9494](https://github.com/Kilo-Org/kilocode/issues/9494), [#12628](https://github.com/Kilo-Org/kilocode/issues/12628)) show what happens when context moves between models badly.
- Effort: S to M. Where: `pm-router/src/routing.rs`, `pm-compact`.

**8. Blind arena and a personal model leaderboard that feeds routing**
- Pitch: compare answers with model names hidden, vote, and let your own votes plus measured speed and failure rate order the free models.
- Who has it: Open WebUI (arena models with ratings); freellmapi (live speed/capability/reliability scores, p50/p95/TTFT analytics).
- Evidence: open-webui analytics request [#21675](https://github.com/open-webui/open-webui/issues/21675) (103c). With 50 providers nobody knows which free model is good this week.
- Effort: S to M (compare already exists). Where: chat compare UI, `pm-router/src/stats.rs`, Dashboard.

**9. Scheduled key health checks, bulk key import/export, and a provider status board**
- Pitch: test every key in the background, show which providers are up, slow or out of quota, and move a key set between machines in an encrypted file.
- Who has it: freellmapi ("periodic key health checks, bulk key import/export").
- Evidence: Polymind's own site-facts list several providers as untested or needing a payment method; openhands [#16356](https://github.com/OpenHands/OpenHands/issues/16356) (stale key after rotation).
- Effort: S. Where: `pm-router/src/secrets.rs`, `stats.rs`, Accounts & models. Export must be passphrase-encrypted and local only, so keys still never leave the computer by Polymind's doing.

**10. Custom providers done right: model auto-discovery, declared capabilities, custom headers, several connections of one type**
- Pitch: paste a base URL, Polymind lists the models, guesses context size and tool support from the catalog, and lets you add headers.
- Who has it: opencode (closed [#6231](https://github.com/anomalyco/opencode/issues/6231), 63c), LibreChat custom endpoints.
- Evidence: jan [#8208](https://github.com/janhq/jan/issues/8208); anythingllm [#4493](https://github.com/Mintplex-Labs/anything-llm/issues/4493); openhands [#14525](https://github.com/OpenHands/OpenHands/issues/14525); goose [#885](https://github.com/aaif-goose/goose/issues/885) (22c); lobehub [#17708](https://github.com/lobehub/lobehub/issues/17708); cline [#10551](https://github.com/cline/cline/issues/10551) (context wrongly capped).
- Effort: S. Where: `pm-providers`, Accounts & models **(verify what the custom-provider form already does)**.

### Tier B: coding agent parity (Cline / Codex / Claude Code / OpenCode)

**11. ACP (Agent Client Protocol), both directions**
- Pitch: drive any ACP agent from Polymind (GitHub Copilot CLI, Antigravity, Kiro, goose, opencode) and let Zed or JetBrains use Polymind's agent, with its free-model router, as their agent.
- Who has it: [ACP](https://github.com/agentclientprotocol/agent-client-protocol) (Apache-2.0), Zed, goose, t3code ("any ACP agent"), OpenHands.
- Evidence: claude-code [#6686](https://github.com/anthropics/claude-code/issues/6686) (37c); lobehub [#22200](https://github.com/lobehub/lobehub/issues/22200); opencode [#65419](https://github.com/anomalyco/opencode/issues/65419); aider "Copilot as provider" [#2227](https://github.com/Aider-AI/aider/issues/2227) (215c), which the official Copilot CLI over ACP answers without any token reuse.
- Effort: M (client) + M (server). Where: new `pm-providers/src/acp.rs` next to `cli_bridge.rs`; `pm-cli acp` for the server side. Grep found no ACP code today.

**12. User hooks on agent events**
- Pitch: run a command (or a prompt) before a tool call, after a tool call, and when the agent stops: format on save, run tests, block a path.
- Who has it: Claude Code, Codex (closed [#2109](https://github.com/openai/codex/issues/2109), 76c), goose ([PR 13624](https://github.com/aaif-goose/goose/pull/13624)), Cline.
- Evidence: roo [#11504](https://github.com/RooCodeInc/Roo-Code/issues/11504); openclaw skill setup hook [#80213](https://github.com/openclaw/openclaw/issues/80213).
- Effort: M. Where: `pm-engine/src/agentloop.rs` **(verify: grep shows "hook" in agentloop and skills; it may cover plugin hooks only)**. Hooks from an untrusted folder must not load (see idea 15).

**13. Shell permission rules: allow / ask / deny patterns, plus an optional classifier**
- Pitch: "always allow `cargo test*`, always ask for `git push*`, never allow `rm -rf /`", saved per project; an optional free model can pre-approve read-only commands.
- Who has it: Claude Code, gemini-cli (TOML policies), Codex.
- Evidence: goose [#11399](https://github.com/aaif-goose/goose/issues/11399) (19c); opencode [#37564](https://github.com/anomalyco/opencode/issues/37564) (13c); roo [#5502](https://github.com/RooCodeInc/Roo-Code/issues/5502); gemini-cli [#18186](https://github.com/google-gemini/gemini-cli/issues/18186) (rules that silently did not apply: test this path well); codex [#59060](https://github.com/openai/codex/issues/59060) (440c).
- Effort: M. Where: `pm-tools/src/risk.rs`, `scope.rs`; a rules editor beside the approval card with "always allow this pattern".

**14. OS sandbox for shell and tool subprocesses, with an egress allow-list**
- Pitch: commands run inside macOS Seatbelt / Linux Landlock+seccomp / Windows restricted token; writes outside the project and network to unknown hosts are blocked by the OS, not by a prompt.
- Who has it: Codex (Rust, Apache-2.0, directly reusable), Claude Code, Gemini CLI.
- Evidence: goose [#12805](https://github.com/aaif-goose/goose/issues/12805) (17c); openclaw [#39685](https://github.com/openclaw/openclaw/issues/39685); openhands [#17833](https://github.com/OpenHands/OpenHands/issues/17833) and Docker pain ([#8555](https://github.com/OpenHands/OpenHands/issues/8555), [#5325](https://github.com/OpenHands/OpenHands/issues/5325)).
- Effort: L. Where: `pm-tools/src/bash.rs`, `scoped_exec`; MCP stdio servers too. A native sandbox with no Docker is a real edge over OpenHands.

**15. Workspace trust prompt**
- Pitch: the first time a folder is opened, ask before loading its rules, skills, hooks, plugins and MCP config.
- Who has it: Cline v4.1.29 ("asks before starting in a folder you haven't trusted"), Claude Code, Gemini CLI.
- Evidence: shipped by Cline as a security fix this month; Polymind auto-loads AGENTS.md, skills and plugins.
- Effort: S. Where: `pm-engine/src/context.rs`, `skills.rs`, `pm-store`. Grep found no trust code.

**16. Rewind and fork from any message, restoring chat and files together**
- Pitch: click any user or assistant message to "rewind here" (files and conversation) or "fork from here" into a new chat.
- Who has it: Claude Code (`/rewind`), Cline checkpoints, opencode (revert from user messages).
- Evidence: codex [#9203](https://github.com/openai/codex/issues/9203) (109c), [#11626](https://github.com/openai/codex/issues/11626) (62c); opencode [#8689](https://github.com/anomalyco/opencode/issues/8689) (17c).
- Effort: S to M. Where: `pm-tools/src/checkpoint.rs` (checkpoints exist), `pm-engine`, chat UI. Grep found no fork-from-message code.

**17. LSP diagnostics for the agent and the Code view**
- Pitch: after each edit the agent sees compiler and linter errors from the language server; the editor shows squiggles and go-to-definition.
- Who has it: opencode, Cline ("monitors linter and compiler errors"), Zed, Claude Code.
- Evidence: codex [#8745](https://github.com/openai/codex/issues/8745) (73c); opencode [#38528](https://github.com/anomalyco/opencode/issues/38528) (14c); gemini-cli [#2465](https://github.com/google-gemini/gemini-cli/issues/2465).
- Effort: L. Where: new `pm-lsp` crate, a `diagnostics` tool in `pm-tools`, CodeMirror lint in `apps/ui/.../ide`. Ask before downloading any language server (zed [#12589](https://github.com/zed-industries/zed/issues/12589), 105c).

**18. Repo map (tree-sitter symbol graph)**
- Pitch: a ranked outline of the codebase that fits in a few thousand tokens, so small-context free models can find their way without reading whole files.
- Who has it: Aider (repo map, Apache-2.0), Graphify (Apache-2.0), Understand-Anything (MIT).
- Evidence: void [#541](https://github.com/voideditor/void/issues/541); anythingllm knowledge graphs [#1008](https://github.com/Mintplex-Labs/anything-llm/issues/1008) (14c); two graph projects are among 2026's most-starred new repos.
- Effort: M. Where: `pm-tools` (new `repo_map` tool) or `pm-knowledge`; pairs with the token saver. Grep found no tree-sitter use.

**19. Git flow in the Code view: commit message, push, pull request, CI feedback loop**
- Pitch: review the diff, get a drafted commit message and PR text, push with one button (after confirmation), and send failing checks or review comments back to the agent.
- Who has it: t3code ("commit, push, and open a pull request with one button"), Orca (draft commits and PRs, send failing checks back), Cline, Kilo.
- Evidence: roo [#4225](https://github.com/RooCodeInc/Roo-Code/issues/4225); continue [#1424](https://github.com/continuedev/continue/issues/1424) (23c); tabby [#1740](https://github.com/TabbyML/tabby/issues/1740).
- Effort: M. Where: `apps/ui/.../ide`, `worktrees`, `pm-tools`, the existing GitHub sign-in (would need a wider scope, asked only when used).

**20. Line comments on agent diffs, sent back as focused feedback**
- Pitch: click a changed line, write a note, and the agent gets all notes as one review.
- Who has it: Orca ("leave notes on exact changed lines"), Zed, Codex (IDE diff ask [#2998](https://github.com/openai/codex/issues/2998), 73c).
- Evidence: Polymind already has per-hunk accept/reject; this is the missing half of review.
- Effort: S. Where: `apps/ui/.../ide` diff review.

**21. Sensitive-file exclusion and masked secrets**
- Pitch: a `.polymindignore` the agent cannot read past, and secrets passed to commands and MCP servers by reference so the model never sees the value.
- Who has it: Cline (`.clineignore`), Claude Code (deny rules); nobody has masked secrets well yet.
- Evidence: codex [#2847](https://github.com/openai/codex/issues/2847) (93c); openclaw [#10659](https://github.com/openclaw/openclaw/issues/10659) (15c), [#76493](https://github.com/openclaw/openclaw/issues/76493) (15c); continue [#1729](https://github.com/continuedev/continue/issues/1729) (27c).
- Effort: M. Where: `pm-tools/src/fs.rs`, `search.rs`, `env.rs`; `pm-mcp/src/vault.rs` and the Secrets page already hold values in the keychain, so add `secret://name` references and redaction of those values in tool output.

**22. Custom modes and built-in subagent roles, each with its own model**
- Pitch: Architect / Code / Debug / Ask / Review modes with tool groups, and subagents (explore, research, review, debug) pinned to cheap fast free models while the main agent uses the best one.
- Who has it: Roo and Kilo (custom modes, Orchestrator), Jan v0.8.7 (four subagents, each with a model), Claude Code, opencode.
- Evidence: lobehub [#17902](https://github.com/lobehub/lobehub/issues/17902); opencode parallel limit [#27110](https://github.com/anomalyco/opencode/issues/27110) (15c); roo [#7496](https://github.com/RooCodeInc/Roo-Code/issues/7496).
- Effort: S to M. Where: `pm-engine` (Plan/Act and `spawn_agent` exist; add user-defined modes, per-role model, and a "max parallel subagents" setting that respects free-tier rate limits).

**23. Compaction that works on small windows**
- Pitch: per-model compaction threshold, a summary that keeps command and file-read results, and a strategy that still works at 32K context.
- Who has it: Cline v4.1.29 (summaries keep `run_commands` / `read_files` output), goose.
- Evidence: kilo [#9494](https://github.com/Kilo-Org/kilocode/issues/9494) (14c), [#11076](https://github.com/Kilo-Org/kilocode/issues/11076), [#12628](https://github.com/Kilo-Org/kilocode/issues/12628); goose [#12933](https://github.com/aaif-goose/goose/issues/12933); cline [#4389](https://github.com/cline/cline/issues/4389) (25c), [#13263](https://github.com/cline/cline/issues/13263) (28c).
- Effort: M. Where: `pm-compact`, `pm-engine/src/compact.rs`. Polymind is ahead here already; make it a tested, advertised strength (a test matrix at 8K / 32K / 128K).

**24. Reasoning controls that behave the same across providers**
- Pitch: one effort control (off / low / medium / high), collapsed thinking blocks, and a warning when thinking used up the output budget.
- Who has it: goose ([PR 11551](https://github.com/aaif-goose/goose/pull/11551)), opencode (per-API effort lists), Open WebUI (think-block rendering).
- Evidence: goose [#10821](https://github.com/aaif-goose/goose/issues/10821) (12c); jan [#6095](https://github.com/janhq/jan/issues/6095), [#8041](https://github.com/janhq/jan/issues/8041); open-webui [#9488](https://github.com/open-webui/open-webui/issues/9488) (60c); kilo [#10558](https://github.com/Kilo-Org/kilocode/issues/10558) (19c); cline [#8130](https://github.com/cline/cline/issues/8130).
- Effort: S to M. Where: `pm-providers` (per-provider mapping), catalog flags, chat UI **(verify current coverage; grep shows reasoning handling in 42 files)**.

**25. Queue and steer while the agent works, plus a `/btw` side question**
- Pitch: type the next message while a run is going (queued), interrupt with a correction (steer), or ask a side question that does not disturb the task.
- Who has it: goose (steer), Codex, Claude Code, opencode (closed [#16992](https://github.com/anomalyco/opencode/issues/16992), 24c).
- Evidence: khoj [#1115](https://github.com/khoj-ai/khoj/issues/1115) (UI blocked while generating).
- Effort: S to M. Where: `pm-ui-server/src/send.rs` **(verify: "queued" appears there already)**, `pm-engine/src/slash.rs` for `/btw`.

**26. Browser tool for the agent**
- Pitch: open the dev server page, click, read the console and take a screenshot, so the agent can check its own web work.
- Who has it: Cline ("browse the web"), OpenHands, opencode (inline HTML preview), Claude Code.
- Evidence: a long-standing headline Cline feature; Polymind has `open_url`, `screenshot`, `web_fetch` but no page control.
- Effort: M. Where: `pm-tools` (CDP against the user's installed Chrome/Edge, no bundled browser download), or ship the Playwright MCP entry pre-configured in `catalog/mcp.json` as the S version.

**27. Inline autocomplete in the Code view with free fill-in-the-middle models**
- Pitch: ghost-text completion from a free or local model the user picks.
- Who has it: Continue, Tabby, Kilo, Zed.
- Evidence: kilo [#4498](https://github.com/Kilo-Org/kilocode/issues/4498) (52c), [#3058](https://github.com/Kilo-Org/kilocode/issues/3058) (26c), [#16128](https://github.com/Kilo-Org/kilocode/issues/16128): users want to choose the provider, which Kilo restricts.
- Effort: M. Where: `apps/ui/.../ide` (CodeMirror), a FIM path in `pm-providers`, `/v1/completions` on the gateway (idea 4) so other editors can use it too.

**28. Multi-root workspaces**
- Pitch: one coding chat that can read and edit several folders or repositories.
- Who has it: Cline (multi-root trust in v4.1.29), Claude Code (additional directories).
- Evidence: cline [#653](https://github.com/cline/cline/issues/653) (30c); roo [#8041](https://github.com/RooCodeInc/Roo-Code/issues/8041); kilo [#822](https://github.com/Kilo-Org/kilocode/issues/822), [#7253](https://github.com/Kilo-Org/kilocode/issues/7253); openhands [#7752](https://github.com/OpenHands/OpenHands/issues/7752) (19c).
- Effort: M. Where: `pm-tools/src/scope.rs`, checkpoints, Code view file tree.

**29. "Work until verified" mode**
- Pitch: give a goal and a check (tests pass, page loads); the agent keeps going across turns and model fallbacks until the check passes or a turn limit is hit, then notifies you.
- Who has it: opencode ("Persistent" variant, v2.6.7), Open Interpreter (goal notifications), OpenClaw.
- Evidence: open interpreter [#1926](https://github.com/openinterpreter/openinterpreter/issues/1926) (agents report done without checking). Fits Polymind's planned M11 debate-before-done.
- Effort: M. Where: `pm-engine/src/orchestrate.rs`, automations.

**30. AGENTS.md family and `.agents/skills` discovery**
- Pitch: read AGENTS.md, CLAUDE.md, GEMINI.md and skills from `.agents/skills`, `.claude/skills` and friends, so a repo set up for any agent works in Polymind.
- Evidence: claude-code [#6235](https://github.com/anthropics/claude-code/issues/6235) (410c), [#31005](https://github.com/anthropics/claude-code/issues/31005) (47c); roo [#11368](https://github.com/RooCodeInc/Roo-Code/issues/11368); kilo [#12222](https://github.com/Kilo-Org/kilocode/issues/12222).
- Effort: S. Where: `pm-engine/src/context.rs`, `skills.rs` **(verify which names are read today; AGENTS.md is)**.

### Tier C: MCP and protocols

**31. MCP OAuth 2.1 (discovery + PKCE) for remote servers**
- Who has it: LibreChat (closed [#5676](https://github.com/LibreChat-AI/LibreChat/issues/5676), 20c), goose, Claude Code, Jan (MCP sign-in).
- Evidence: roo [#8119](https://github.com/RooCodeInc/Roo-Code/issues/8119) (16c); jan [#6353](https://github.com/janhq/jan/issues/6353); goose [#2423](https://github.com/aaif-goose/goose/issues/2423) (headers).
- Effort: M. Where: `pm-mcp` (no OAuth code found; SSE is bridged through `npx mcp-remote` today). Tokens go to the keychain vault. Also removes the Node dependency for remote servers.

**32. MCP elicitation, progress and MCP Apps (interactive UI from a server)**
- Who has it: goose (verified elicitation requester, v1.62; MCP App tool results), LibreChat (MCP Apps closed [#10641](https://github.com/LibreChat-AI/LibreChat/issues/10641), 16c).
- Evidence: librechat [#11526](https://github.com/LibreChat-AI/LibreChat/issues/11526), [#8221](https://github.com/LibreChat-AI/LibreChat/issues/8221); jan [#7556](https://github.com/janhq/jan/issues/7556).
- Effort: M (elicitation, progress), L (Apps, sandboxed iframe). Where: `pm-mcp`, chat tool cards.

**33. MCP server logs, health and a runtime check**
- Pitch: per-server stderr log, last error, restart button, and a clear message when `npx` / `uvx` is missing from the app's PATH.
- Evidence: cline [#1959](https://github.com/cline/cline/issues/1959); continue [#4791](https://github.com/continuedev/continue/issues/4791) (32c, GUI apps do not inherit the shell PATH: Polymind as a Tauri app has the same trap).
- Effort: S. Where: `pm-mcp/src/conn.rs`, Studio > MCP.

**34. Skills over MCP and A2A**
- Pitch: load skills that an MCP server offers (SEP-2640) and speak A2A so other agents can delegate to Polymind and back.
- Evidence: goose [#12068](https://github.com/aaif-goose/goose/issues/12068) (25c), [#13388](https://github.com/aaif-goose/goose/issues/13388).
- Effort: M each. Where: `pm-mcp`, `pm-engine/src/skills.rs`, `pm-gateway`. Lower priority until the specs settle.

### Tier D: workbench (LibreChat / Open WebUI / Cherry / AnythingLLM / Msty)

**35. Global hotkey: quick-ask window and selection assistant**
- Pitch: select text in any app, press a shortcut, and get translate / explain / summarize / rewrite from a free model in a small floating window.
- Who has it: Cherry Studio (Selection Assistant), Jan (quick ask), Msty.
- Evidence: cherry [#6505](https://github.com/CherryHQ/cherry-studio/issues/6505), 374 comments, the most discussed thread in that repo.
- Effort: M. Where: `apps/desktop/src-tauri` (Tauri global-shortcut plugin, a second small window), reusing the chat backend. No global shortcut code exists today. Cherry is AGPL: ideas only.

**36. Artifact preview pane: HTML, SVG, Mermaid, React, with versions**
- Pitch: generated pages and diagrams render beside the chat, with a version switcher.
- Who has it: LibreChat (artifacts), Open WebUI (canvas), opencode (inline HTML preview), AnythingLLM (live slide previews).
- Evidence: already in Polymind's ROADMAP ("artifact studio ... html preview / svg / mermaid with versioning") and not built; grep found no Mermaid or HTML preview in the UI.
- Effort: M. Where: chat UI, `pm-artifacts`. Render in a sandboxed iframe with no network.

**37. Deep research mode**
- Pitch: plan, search many sources with free search APIs, read, and write a cited report; long-running, resumable, spread across free models to stay under limits.
- Who has it: Khoj, Open WebUI, Cherry (closed [#6387](https://github.com/CherryHQ/cherry-studio/issues/6387)), LobeHub.
- Evidence: anythingllm [#4204](https://github.com/Mintplex-Labs/anything-llm/issues/4204).
- Effort: M. Where: `pm-engine/src/orchestrate.rs`, `pm-tools/src/web.rs`, output through `pm-artifacts`.

**38. Knowledge library: watched folders, hybrid search, reranker, more sources**
- Pitch: point at a folder and it stays indexed; combine keyword and vector search with a local reranker; add GitHub repo, website crawl, YouTube transcript and Obsidian vault sources.
- Who has it: AnythingLLM (connectors), Khoj (Obsidian), Open WebUI.
- Evidence: anythingllm [#3561](https://github.com/Mintplex-Labs/anything-llm/issues/3561), [#5000](https://github.com/Mintplex-Labs/anything-llm/issues/5000), [#4338](https://github.com/Mintplex-Labs/anything-llm/issues/4338) (10c), [#4012](https://github.com/Mintplex-Labs/anything-llm/issues/4012); open-webui [#5872](https://github.com/open-webui/open-webui/issues/5872) (16c); void [#541](https://github.com/voideditor/void/issues/541).
- Effort: M. Where: `pm-knowledge` **(verify: embeddings and "hybrid" appear in `store.rs`; folder watching was not found)**.

**39. Chat organisation: projects/folders, pin, archive, tags, full-text search**
- Who has it: LibreChat (closed [#4848](https://github.com/LibreChat-AI/LibreChat/issues/4848), 58c), opencode (pinned + projects sidebar, v2.6.6), OpenHands (tags).
- Evidence: goose [#10277](https://github.com/aaif-goose/goose/issues/10277); openhands [#15677](https://github.com/OpenHands/OpenHands/issues/15677); cherry [#13147](https://github.com/CherryHQ/cherry-studio/issues/13147); khoj [#1381](https://github.com/khoj-ai/khoj/issues/1381); codex [#25319](https://github.com/openai/codex/issues/25319) (72c, scope chats to the project).
- Effort: S. Where: sessions sidebar, `pm-store` **(verify: a search page and sessions page exist in the forked UI)**.

**40. Import from other apps, export, and full backup/restore**
- Pitch: import ChatGPT / Claude / Open WebUI / LibreChat exports; export a chat as Markdown, JSON or a single HTML file; one encrypted backup file of everything except keys.
- Who has it: opencode (export Markdown/JSON, v2.6.7), Zed (thread import, v1.33), Cherry (backups), Polymind has a memory import page.
- Evidence: librechat [#3768](https://github.com/LibreChat-AI/LibreChat/issues/3768); cherry [#10844](https://github.com/CherryHQ/cherry-studio/issues/10844), [#14898](https://github.com/CherryHQ/cherry-studio/issues/14898) (sync).
- Effort: S to M. Where: `pm-store`, chat UI. For cross-device sync, reuse the remote-access pairing (end-to-end encrypted, no cloud copy) instead of an account system.

**41. Prompt library with variables and slash invocation**
- Who has it: LibreChat, Open WebUI, Msty; goose recipes go further (parameters, deep links).
- Evidence: librechat [#3353](https://github.com/LibreChat-AI/LibreChat/issues/3353), [#9287](https://github.com/LibreChat-AI/LibreChat/issues/9287) (19c); openhands playbooks [#16315](https://github.com/OpenHands/OpenHands/issues/16315).
- Effort: S. Where: `apps/ui/.../templates` (exists; add `{{variables}}`, categories, `/name` in the composer, and export as a shareable file that can also be scheduled as an automation, which is what a goose recipe is).

**42. Notes**
- Pitch: a notes area the models can read and write, linked to chats and meetings.
- Who has it: Open WebUI (Notes), anarlog (notepad for meetings), Khoj.
- Evidence: open-webui [#13464](https://github.com/open-webui/open-webui/issues/13464) (47c).
- Effort: M. Where: new page; store in `pm-store`, index in `pm-knowledge`. Natural home for meeting summaries and action items.

**43. Voice: hands-free call mode and dictation into any composer**
- Who has it: LibreChat, Open WebUI, LobeHub; Polymind has Talk and whisper.cpp for meetings.
- Evidence: librechat [#3450](https://github.com/LibreChat-AI/LibreChat/issues/3450) (16c), [#4382](https://github.com/LibreChat-AI/LibreChat/issues/4382); open-webui [#23357](https://github.com/open-webui/open-webui/issues/23357) (18c, send audio natively to multimodal models); jan [#6166](https://github.com/janhq/jan/issues/6166) (15c); opencode [#4695](https://github.com/anomalyco/opencode/issues/4695) (36c); codex [#3000](https://github.com/openai/codex/issues/3000) (39c); gemini-cli [#1982](https://github.com/google-gemini/gemini-cli/issues/1982).
- Effort: M. Where: `apps/ui/.../talk`, `pm-media` **(verify what Talk covers; the gap is likely native audio input to multimodal models and a mic button in the coding composer)**.

**44. Meetings: speaker labels, downloadable local ASR models, templates, search across meetings**
- Who has it: meetily and anarlog (both MIT, both local-first), AnythingLLM meeting assistant.
- Evidence: anythingllm [#4899](https://github.com/Mintplex-Labs/anything-llm/issues/4899); meetily at 34k stars shows demand for bot-free local notes.
- Effort: M. Where: `pm-audio-capture`, Meetings, `pm-local` for the approval-gated model download (same flow as Ollama models).

### Tier E: polish, platform, reach

**45. "Agent needs you" signals: sound, OS notification, phone push**
- Evidence: codex [#3962](https://github.com/openai/codex/issues/3962) (62c); open-webui [#28221](https://github.com/open-webui/open-webui/issues/28221); Orca and t3code both lead with "approve from your phone".
- Effort: S (sound + desktop notification), M (push, already Phase 2 of remote access). Where: `apps/desktop/src-tauri`, `pm-remote`. Never auto-answer a question after a timeout (codex [#28969](https://github.com/openai/codex/issues/28969), 101c).

**46. Local models tab: context-length slider, pull by Hugging Face link, unload on switch, clear out-of-memory message**
- Who has it: Cline v4.1.29 (exactly this list), LM Studio, Jan.
- Evidence: roo [#2462](https://github.com/RooCodeInc/Roo-Code/issues/2462) (17c); kilo [#11076](https://github.com/Kilo-Org/kilocode/issues/11076); jan [#7834](https://github.com/janhq/jan/issues/7834) (do not download anything unasked).
- Effort: S to M. Where: `pm-local`, Local models page. Later (L): in-process GGUF runtime like goose's oi-kit so Ollama is optional.

**47. Task board for parallel agents**
- Pitch: a kanban of tasks, each with its own worktree, agent and model; drag to start, review and merge.
- Who has it: Cline (Kanban CLI, [#9990](https://github.com/cline/cline/issues/9990)), emdash, Paperclip, Orca (orchestrate workers), beads (task memory).
- Evidence: 2026's fastest-growing agent projects (orca 204k, paperclip 124k, t3code 108k) are all about running many agents at once.
- Effort: M. Where: `apps/ui/.../worktrees`, `pm-engine` task registry; cap concurrency per provider (ROADMAP's "request queue").

**48. Issue-to-PR bots from GitHub, Slack and Linear**
- Pitch: mention the bot on an issue, it works in a worktree on your computer with your models and opens a PR.
- Who has it: Orca Bots, OpenHands, Kilo.
- Evidence: openhands [#18593](https://github.com/OpenHands/OpenHands/issues/18593), Gitea/Forgejo support (closed #9354, 14c).
- Effort: M. Where: `pm-gateway/src/channels` (Slack and webhooks exist), `worktrees`.

**49. Remote targets: run the agent on another machine over SSH**
- Who has it: Orca ("work on any SSH host"), t3code ("run agents on any machine"), Open WebUI ("machines"), Zed remote.
- Evidence: codex [#10450](https://github.com/openai/codex/issues/10450) (179c); anythingllm [#5025](https://github.com/Mintplex-Labs/anything-llm/issues/5025); continue [#10542](https://github.com/continuedev/continue/issues/10542).
- Effort: L. Where: `pm-remote` (desktop-to-desktop pairing over the same relay), `pm-cli` as the headless end.

**50. Packaging and data location**
- Pitch: Flatpak and AppImage, winget and Homebrew cask, a choice of data folder, XDG paths on Linux.
- Evidence: goose [#6602](https://github.com/aaif-goose/goose/issues/6602) (32c); jan [#5416](https://github.com/janhq/jan/issues/5416) (24c); codex [#13993](https://github.com/openai/codex/issues/13993) (87c), [#11023](https://github.com/openai/codex/issues/11023) (207c); anythingllm [#3087](https://github.com/Mintplex-Labs/anything-llm/issues/3087) (34c); claude-code [#1455](https://github.com/anthropics/claude-code/issues/1455) (75c).
- Effort: S to M. Where: `.github/workflows/release.yml`, `apps/desktop`.

**51. More UI languages and an easy translation path**
- Evidence: cline [#12518](https://github.com/cline/cline/issues/12518) (20c); khoj [#895](https://github.com/khoj-ai/khoj/issues/895); freellmapi ships 61 languages. Free-tier users are disproportionately outside the US.
- Effort: S per language once strings are complete (site-facts says TR/EN is still partial). Where: `strings.ts` files.

**52. Accessibility: screen-reader mode and keyboard-only use**
- Who has it: opencode v2.6.7 (screen-reader mode), Open WebUI v0.14.3 (announcements, Accessibility Mode).
- Effort: S to M. Where: UI shell.

**53. More channels and a read-only channel mode**
- Evidence: openclaw DingTalk [#26534](https://github.com/openclaw/openclaw/issues/26534) (78c), Feishu [#8650](https://github.com/openclaw/openclaw/issues/8650) (69c), Telegram Business [#20786](https://github.com/openclaw/openclaw/issues/20786), read-only [#54519](https://github.com/openclaw/openclaw/issues/54519).
- Effort: S each. Where: `pm-gateway/src/channels`. Official bot APIs only (Matrix, email via IMAP/SMTP, Teams, Feishu, DingTalk); skip anything that needs an unofficial client.

**54. Opt-in local tracing (OpenTelemetry / agent-trace) to an endpoint the user names**
- Evidence: openhands (closed #9670); roo [#11185](https://github.com/RooCodeInc/Roo-Code/issues/11185); anythingllm [#1505](https://github.com/Mintplex-Labs/anything-llm/issues/1505).
- Effort: S. Where: `pm-engine` events. Off by default and never to a Polymind server, so "no telemetry" stays true.

**55. Themes**
- Evidence: openclaw [#28300](https://github.com/openclaw/openclaw/issues/28300); librechat (closed #5389, 10c); AnythingLLM shipped color palettes in v1.19.
- Effort: S. Where: UI shell.

**56. Opt-in response cache on the gateway**
- Pitch: identical requests (common in tests and agent retries) are answered from a local cache and cost no free quota.
- Who has it: freellmapi, LiteLLM.
- Effort: S. Where: `pm-gateway`, `pm-store`.

## 4. Things competitors get wrong that Polymind can do better

1. **Borrowed logins break.** OpenCode's subscription sign-in broke (#7410, 386c), Roo users were told their credential "is only authorized for use with Claude Code" (#10566), Kilo lost Gemini CLI access (#5460, 36c). Polymind's rule (drive the official CLI the user is signed in to, never lift its token) is the stable choice. ACP (idea 11) extends it to more agents the same way.
2. **Free tiers are treated as an afterthought.** OpenCode's free-tier megathread has 504 comments; Cline tells users their model is too weak (#5915); Kilo's compaction fails on free models (#12628). No coding agent is designed around small, rate-limited, flaky models. Ideas 2, 3, 5, 7 and 23 make that Polymind's core competence.
3. **Fresh catalogs behind a paywall or a release.** freellmapi charges for the live catalog; Cline, Roo and Gemini CLI collect "please add model X" issues. A free, signed, self-updating catalog (idea 1) is a direct win.
4. **Telemetry and silent network activity.** Cherry Studio kept a connection after opt-out (#14387); Zed downloaded Node without asking (#12589, 105c); Jan auto-downloaded models (#7834); Claude Code's User-Agent raised a privacy issue (#107757, 129c); OpenHands ships posthog. Polymind has no telemetry: keep it, and make every download (language servers, models, MCP packages) an explicit, previewed approval.
5. **Background daemons and disk abuse.** Codex's auto-starting self-updating daemon (#48195) and its log writes (#28224, 157c). Polymind should stay one visible app with capped, rotating logs.
6. **Destructive autonomy.** The Codex incident (#59060, 440c) and "auto-resolve questions after 60 seconds" (#28969, 101c). Polymind already has risk scoring and second confirmation for phone approvals; add pattern rules and an OS sandbox (ideas 13, 14) and never time out into "yes".
7. **Keys handled carelessly.** Continue stored keys in plain text (#1729); OpenClaw users ask for secret references (#76493, #10659). Polymind already uses the OS keychain; masked secrets (idea 21) would put it ahead of everyone.
8. **Heavy sandboxes.** OpenHands needs Docker and users complain about startup time and Podman (#8555, #5325). A native OS sandbox needs no container runtime.
9. **Redesigns that remove things.** OpenCode's sidebar (#48882, 61c), Kilo's "why was this large upgrade introduced?" (#8108), Cherry's "version 1 was better" (#20808), Codex removing `/undo` (#9203, 109c). Keep old layouts as options and do not remove undo paths.
10. **Accounts and cloud bolted on.** Kilo's cloud session confusion (#11388), OpenCode payment issues (#45278), Claude usage-limit threads (#16157, 1504c), Khoj shutting its cloud. Polymind has no accounts, no metering and nothing to bill; say so loudly.
11. **Phone clients that are only chat.** LobeHub's app has no agent abilities (#21277); Open WebUI and Cherry still lack native apps (#8414, #1060). T3 Code and Orca prove demand for approve-from-phone. Polymind's end-to-end encrypted relay with per-phone scopes is a stronger design than either; finishing push notifications closes the gap.
12. **Abandonment and licence drift.** Roo Code and Tabby are archived, Aider has stalled, Void is questioned, Open WebUI and LobeHub moved to custom licences. Polymind being MIT with a self-hostable relay is a selling point; a short "what happens if the maintainer stops" note (everything is local, relay is self-hostable) would answer the worry directly.
13. **MCP rough edges.** No logs (cline #1959), PATH problems in GUI apps (continue #4791, 32c), missing OAuth (roo #8119, jan #6353). Polymind already previews installs; adding logs, a runtime check and native OAuth makes its MCP studio the easiest one.
14. **Unsigned builds.** OpenHands' desktop app carries the same `xattr` workaround as Polymind. Whoever signs first looks more trustworthy; this is already item 2 on Polymind's roadmap and worth keeping there.
15. **Input basics.** Shift+Enter sending instead of a new line (roo #10386), Japanese IME broken (gemini-cli #1796, 21c), scroll position yanked while streaming (claude-code #826, 355c; fixed in Cline v4.1.29). Cheap to test for, and Turkish/IME users notice at once.
