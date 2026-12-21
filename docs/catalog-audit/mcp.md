# MCP catalog audit (catalog/mcp.json)

Audit date: 2026-12-21. Sources: npm registry (`npm view`), PyPI JSON API, GitHub REST API + READMEs, vendor docs.
Live column: `LIVE-OK` = installed through `McpManager::install_from_catalog`, started on Windows 11, tools listed (and one tool called where noted) with `crates/pm-mcp/examples/mcp_smoke.rs`. `VERIFIED-META` = package/repo/license/args/env checked against registry + README, not started (needs credentials, a service, or a binary).

Entries: 52 (47 kept, 5 added, 1 removed: `sqlite`).

## Removed

- `sqlite` (mcp-server-sqlite): reference server is archived (servers-archived) and crashes at startup with current `mcp` (`'Server' object has no attribute 'list_resources'`). Use `duckdb` (can attach SQLite files) instead.

## Entries

| id | status | launch | license | source | notes |
|---|---|---|---|---|---|
| filesystem | LIVE-OK | `npx -y @modelcontextprotocol/server-filesystem {ROOT_DIR}` | MIT | https://github.com/modelcontextprotocol/servers/tree/main/src/filesystem | npm 2.5.0; started, 18 tools, list_directory called |
| desktop-commander | VERIFIED-META | `npx -y @wonderwhy-er/desktop-commander@latest` | MIT | https://github.com/wonderwhy-er/DesktopCommanderMCP | npm 0.3.7 MIT, repo active; not started (terminal control, not run in test) |
| markitdown | FIXED + LIVE-OK | `uvx --python 3.12 markitdown-mcp` | MIT | https://github.com/microsoft/markitdown | PyPI markitdown-mcp 0.0.1a9 (pre-release). Pinned `--python 3.12`: with CPython 3.15 uv could not install onnxruntime wheels |
| pandoc | VERIFIED-META | `uvx mcp-pandoc` | MIT | https://github.com/vivekVells/mcp-pandoc | PyPI mcp-pandoc 0.11.1 MIT; needs pandoc binary (note added to description); not run |
| git | LIVE-OK | `uvx mcp-server-git --repository {REPO_PATH}` | MIT | https://github.com/modelcontextprotocol/servers/tree/main/src/git | PyPI mcp-server-git 2026.12.18; 15 tools; homepage now points to src/git |
| github | VERIFIED-META | streamable http `https://api.githubcopilot.com/mcp/` | MIT | https://github.com/github/github-mcp-server | Official remote https://api.githubcopilot.com/mcp/ + PAT Bearer; repo MIT, 35k stars; needs credentials so not run |
| gitlab | VERIFIED-META | `npx -y @zereight/mcp-gitlab` | MIT | https://github.com/zereight/gitlab-mcp | npm @zereight/mcp-gitlab 3.4.2 MIT, env names confirmed in README; needs token |
| docker | VERIFIED-META | `uvx mcp-server-docker` | GPL-3.0 | https://github.com/ckreiling/mcp-server-docker | PyPI mcp-server-docker 0.3.0, GPL-3.0 (python >=3.12); needs Docker |
| kubernetes | VERIFIED-META | `npx -y mcp-server-kubernetes` | MIT | https://github.com/Flux159/mcp-server-kubernetes | npm mcp-server-kubernetes 4.2.5 MIT; needs cluster |
| serena | FIXED + LIVE-OK | `uvx --python 3.13 --from serena-agent serena start-mcp-server --project {PROJECT_DIR}` | GPL-3.0-or-later (SolidLSP: MIT) | https://github.com/oraios/serena | Old command used git+https install. Now `uvx --python 3.13 --from serena-agent serena start-mcp-server --project DIR` (PyPI serena-agent 2.1.0; README: uv + 3.13). License corrected to GPL-3.0-or-later (SolidLSP MIT). 3 tools listed |
| context7 | LIVE-OK | `npx -y @upstash/context7-mcp` | MIT | https://github.com/upstash/context7 | npm @upstash/context7-mcp 4.9.15 MIT; 2 tools; dropped vague 'replaces' |
| deepwiki | LIVE-OK | streamable http `https://mcp.deepwiki.com/mcp` | - | https://deepwiki.com | remote https://mcp.deepwiki.com/mcp, 3 tools, no key |
| figma | VERIFIED-META | `npx -y figma-developer-mcp --stdio` | MIT | https://github.com/GLips/Figma-Context-MCP | npm figma-developer-mcp 0.13.3 MIT; `--stdio` + FIGMA_API_KEY confirmed in README; needs key |
| blender | FIXED | `uvx mcp-for-blender` | GPL-3.0-or-later | https://github.com/ahujasid/mcp-for-blender | PyPI blender-mcp is renamed to mcp-for-blender (README: old name still works, new installs use new). Repo moved to ahujasid/mcp-for-blender; license GPL-3.0-or-later (was MIT). Needs Blender addon; not run |
| everything | LIVE-OK | `npx -y @modelcontextprotocol/server-everything` | MIT | https://github.com/modelcontextprotocol/servers/tree/main/src/everything | npm 2.5.0; 16 tools |
| supabase | FIXED | streamable http `https://mcp.supabase.com/mcp` | Apache-2.0 | https://github.com/supabase-community/supabase-mcp | Stdio npm package still exists but Supabase's documented path is the hosted MCP (OAuth, or PAT as Bearer header for CI). Switched to streamable HTTP `https://mcp.supabase.com/mcp?project_ref=..&read_only=true` with Bearer PAT; new required param SUPABASE_PROJECT_REF. Not run (credentials) |
| playwright | LIVE-OK | `npx -y @playwright/mcp@latest` | Apache-2.0 | https://github.com/microsoft/playwright-mcp | npm @playwright/mcp 0.0.88 Apache-2.0; 25 tools |
| chrome-devtools | FIXED + LIVE-OK | `npx -y chrome-devtools-mcp@latest` | BSD-3-Clause | https://github.com/ChromeDevTools/chrome-devtools-mcp | License corrected Apache-2.0 -> BSD-3-Clause (npm + GitHub); 38 tools |
| browsermcp | VERIFIED-META | `npx -y @browsermcp/mcp@latest` | Apache-2.0 | https://github.com/BrowserMCP/mcp | npm @browsermcp/mcp 2.5.0 Apache-2.0; needs Chrome extension |
| browser-use | FIXED + LIVE-OK | `uvx browser-use --mcp` | MIT | https://github.com/browser-use/browser-use | Command was `--from browser-use[cli] browser-use --mcp`; README (v1.0.12): `browser-use --mcp` (one browser_exec tool). Now `uvx browser-use --mcp`; 4 tools listed |
| freefall | VERIFIED-META | `freefall mcp` | MIT | https://github.com/walidboulanouar/freefall | Repo exists (MIT, 37k stars); `freefall mcp` stdio documented; tools freefall_observe/run_task/act/... Platforms: macOS, Windows+Linux preview. Binary not installed here, not run |
| deskdive | FIXED | `deskdive mcp` | Apache-2.0 | https://github.com/lymvista/DeskDive | Repo exists; `deskdive mcp` documented (6 tools). License is Apache-2.0 (was 'MIT OR Apache-2.0'). Binary not installed, not run |
| open-skydive | VERIFIED-META | `node {OPEN_SKYDIVE_DIR}/desktop/mcp.mjs` | Apache-2.0 | https://github.com/Valen-Team/open-skydive | Repo Apache-2.0; `node desktop/mcp.mjs` from a checkout documented (Node 22.12+). Not run |
| duckduckgo | VERIFIED-META | `uvx duckduckgo-mcp-server` | MIT | https://github.com/nickclyde/duckduckgo-mcp-server | PyPI duckduckgo-mcp-server 0.7.0 MIT; community package, not run |
| searxng | VERIFIED-META | `npx -y mcp-searxng` | MIT | https://github.com/ihor-sokoliuk/mcp-searxng | npm mcp-searxng 2.14.0 MIT; SEARXNG_URL; needs an instance |
| brave-search | FIXED | `npx -y @brave/brave-search-mcp-server` | MIT | https://github.com/brave/brave-search-mcp-server | npm @brave/brave-search-mcp-server 2.2.0 MIT, BRAVE_API_KEY. Brave API plans: free $5 monthly credits, key required; description reworded (no more 'generous free tier') |
| exa | FIXED | streamable http `https://mcp.exa.ai/mcp` | MIT | https://github.com/exa-labs/exa-mcp-server | Hosted https://mcp.exa.ai/mcp works without a key (OAuth/key optional). Key now optional and sent as `x-api-key` header instead of URL query. requiresKey=null |
| tavily | VERIFIED-META | streamable http `https://mcp.tavily.com/mcp/` | MIT | https://github.com/tavily-ai/tavily-mcp | Remote https://mcp.tavily.com/mcp/?tavilyApiKey= confirmed in README; npm tavily-mcp 0.2.22; license MIT set |
| fetch | LIVE-OK | `uvx mcp-server-fetch` | MIT | https://github.com/modelcontextprotocol/servers/tree/main/src/fetch | PyPI mcp-server-fetch 2026.12.18; fetched example.com |
| crawl4ai | VERIFIED-META | `npx -y mcp-remote http://127.0.0.1:11235/mcp/sse --transport sse-only` | Apache-2.0 | https://github.com/unclecode/crawl4ai | Self-hosted endpoint http://localhost:11235/mcp/sse confirmed in docs (Docker), bridged with mcp-remote 0.19.0 sse-only. Not run |
| firecrawl | VERIFIED-META | `npx -y firecrawl-mcp` | MIT | https://github.com/firecrawl/firecrawl-mcp-server | npm firecrawl-mcp 3.46.0 MIT; FIRECRAWL_API_URL for self-hosting |
| memory | LIVE-OK | `npx -y @modelcontextprotocol/server-memory` | MIT | https://github.com/modelcontextprotocol/servers/tree/main/src/memory | npm 2.2.4; 9 tools; create_entities called with MEMORY_FILE_PATH |
| basic-memory | VERIFIED-META | `uvx basic-memory mcp` | AGPL-3.0 | https://github.com/basicmachines-co/basic-memory | PyPI basic-memory 1.1.0, AGPL-3.0-or-later; python >=3.12; not run |
| sequential-thinking | LIVE-OK | `npx -y @modelcontextprotocol/server-sequential-thinking` | MIT | https://github.com/modelcontextprotocol/servers/tree/main/src/sequentialthinking | npm 2.2.2; sequentialthinking called |
| postgres | VERIFIED-META | `uvx postgres-mcp --access-mode=restricted` | MIT | https://github.com/crystaldba/postgres-mcp | PyPI postgres-mcp 0.3.0 MIT (crystaldba); python >=3.12; needs DB |
| duckdb | FIXED + LIVE-OK | `uvx --python 3.12 mcp-server-motherduck --db-path :memory: --read-write --allow-switch-databases` | MIT | https://github.com/motherduckdb/mcp-server-motherduck | Args follow MotherDuck's quickstart (`--read-write --allow-switch-databases`); pinned `--python 3.12` because duckdb had no wheel for CPython 3.15 and built from source (timeout). 5 tools |
| redis | VERIFIED-META | `uvx --from redis-mcp-server@latest redis-mcp-server --url {REDIS_URL}` | MIT | https://github.com/redis/mcp-redis | PyPI redis-mcp-server 0.5.1 MIT (official Redis); needs server |
| mongodb | VERIFIED-META | `npx -y mongodb-mcp-server --readOnly` | Apache-2.0 | https://github.com/mongodb-js/mongodb-mcp-server | npm mongodb-mcp-server 3.6.0 Apache-2.0; --readOnly; needs DB |
| obsidian | VERIFIED-META | `uvx mcp-obsidian` | MIT | https://github.com/MarkusPfundstein/mcp-obsidian | PyPI mcp-obsidian 0.2.3; needs Obsidian Local REST API plugin |
| notion | VERIFIED-META | `npx -y @notionhq/notion-mcp-server` | MIT | https://github.com/makenotion/notion-mcp-server | npm @notionhq/notion-mcp-server 2.7.0 MIT; NOTION_TOKEN env confirmed in README |
| slack | VERIFIED-META | `npx -y slack-mcp-server@latest --transport stdio` | MIT | https://github.com/korotovsky/slack-mcp-server | npm slack-mcp-server 1.3.0 MIT (korotovsky); SLACK_MCP_XOXP_TOKEN confirmed; description clarified |
| google-workspace | VERIFIED-META | `uvx workspace-mcp` | MIT | https://github.com/taylorwilsdon/google_workspace_mcp | PyPI workspace-mcp 2.10.2 MIT; needs Google OAuth client |
| youtube-transcript | VERIFIED-META | `npx -y @kimtaeyoon83/mcp-server-youtube-transcript` | MIT | https://github.com/kimtaeyoon83/mcp-server-youtube-transcript | npm @kimtaeyoon83/mcp-server-youtube-transcript 0.1.1 MIT |
| time | LIVE-OK | `uvx mcp-server-time` | MIT | https://github.com/modelcontextprotocol/servers/tree/main/src/time | PyPI mcp-server-time 2026.12.18; get_current_time returned Istanbul time |
| arxiv | VERIFIED-META | `uvx arxiv-mcp-server` | Apache-2.0 | https://github.com/blazickjp/arxiv-mcp-server | PyPI arxiv-mcp-server 0.8.2 Apache-2.0 |
| huggingface | VERIFIED-META | streamable http `https://huggingface.co/mcp` | - | https://huggingface.co/mcp | Hosted https://huggingface.co/mcp (Bearer token); not run |
| polymind-self | VERIFIED-META | streamable http `http://127.0.0.1:4141/mcp` | MIT | http://127.0.0.1:4141 | Gateway defaults 127.0.0.1:4141, MCP at /mcp (pm-types GatewayConfig); requires gateway enabled |
| windows-mcp | ADDED + LIVE-OK | `uvx windows-mcp serve` | MIT | https://github.com/CursorTouch/Windows-MCP | CursorTouch/Windows-MCP, MIT, PyPI windows-mcp 0.9.1; `uvx windows-mcp serve`; 21 tools |
| linear | ADDED | streamable http `https://mcp.linear.app/mcp` | - | https://linear.app/docs/mcp | Hosted https://mcp.linear.app/mcp; Linear docs: API key accepted as Bearer. Not run (credentials) |
| microsoft-learn | ADDED + LIVE-OK | streamable http `https://learn.microsoft.com/api/mcp` | - | https://learn.microsoft.com/training/support/mcp | Hosted https://learn.microsoft.com/api/mcp, no key; 3 tools. Exposed a client bug: server rejected protocol 2026-07-28 (fixed in pm-mcp conn.rs) |
| aws-documentation | ADDED + LIVE-OK | `uvx awslabs.aws-documentation-mcp-server@latest` | Apache-2.0 | https://github.com/awslabs/mcp/tree/main/src/aws-documentation-mcp-server | PyPI awslabs.aws-documentation-mcp-server 1.2.8 Apache-2.0; 5 tools |
| wikipedia | ADDED | `uvx wikipedia-mcp` | MIT | https://github.com/Rudra-ravi/wikipedia-mcp | PyPI wikipedia-mcp 2.0.1 MIT (community); not run |

## Live smoke results (Windows 11, Node 24, uv 0.14)

Default set (`cargo run -p pm-mcp --example mcp_smoke`): filesystem (list_directory), memory (create_entities), sequential-thinking, fetch (example.com), time (Europe/Istanbul): all OK.
Probe set (`-- --probe`, start + tools/list only): everything, context7, deepwiki, microsoft-learn, playwright, chrome-devtools, git, markitdown, duckdb, browser-use, aws-documentation, windows-mcp, serena: all OK after fixes.

## Environment findings

- Windows `npx` (.cmd) spawning works as is (resolve_command picks npx.cmd; CREATE_NO_WINDOW).
- uvx servers: uv defaults to the newest CPython (3.15 here). Packages without 3.15 wheels (onnxruntime for markitdown, duckdb, serena deps) fail or build from source past the 150 s connect timeout. Catalog entries for markitdown, duckdb and serena therefore pin `--python`.
- First-run uvx/npx downloads can take 10-130 s (markitdown 134 s); the 150 s CONNECT_TIMEOUT is just enough, consider a progress hint in the UI.
- Microsoft Store Python on PATH breaks `uv` interpreter discovery (test env only).
- Hosted servers may reject the SDK default protocol version; client now offers 2025-11-25.
