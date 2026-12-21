# pm-council

Rust port of [AgentCouncil](https://github.com/zekigalip/AgentCouncil) (MIT, commit `8da261d`) as a Polymind
feature: a 5-stage multi-agent deliberation (`Council::discuss`) and an autonomous
Code -> Review -> Test -> UI build -> Deploy pipeline (`PlanExecutor::execute_plan`). English + Turkish.
See `docs/notices/agentcouncil.md` for attribution.

Depends only on `pm-types`. The desktop app supplies the pieces that need the rest of Polymind.

## Public API (crate root re-exports)

```rust
// members
pub trait ModelMemberRunner { async fn run(&self, target:&RouteTarget, prompt:&str, project_dir:&Path, write_mode:bool, cancel:CancellationToken) -> Result<String,String>; }
pub trait ShellRunner       { async fn run(&self, command:&str, cwd:&Path, timeout:Duration, cancel:&CancellationToken) -> Result<ProcOutput,ProcError>; } // default SystemShell
pub trait ExecutionGate     { async fn confirm(&self, action:&str, detail:&str) -> bool; }  // AllowAllGate / DenyAllGate provided
pub struct CouncilEnv { runner, aliases, agent_models, bin_overrides, timeout /*300s*/, test_timeout /*180s*/, deploy_timeout /*300s*/, shell }
pub struct Roster { env }  // resolve(id) / get_or(id, default_id)
pub enum Member { Cli(CliAgent), Model(ModelMember) }

// discussion
Council::new(Arc<CouncilEnv>)
  .discuss(project_name, project_path, user_prompt, &RoleConfig, &[CouncilTurn], Lang, &CouncilEvents, &CancellationToken) -> Vec<AgentResponse>

// execution
PlanExecutor::new(Arc<CouncilEnv>, Arc<dyn ExecutionGate>, RoleConfig)
  .execute_plan(project_name, project_path, plan_content, user_prompt, Option<&RoleConfig>, Lang, &CouncilEvents, &CancellationToken) -> ExecutionOutcome
plan_from_responses(&[AgentResponse]) -> String          // main.py "Execute Plan" plan text
CoderPool, get_git_diff_summary, detect_test_command, detect_ui_build_command, detect_deploy_command

// registry / setup UI
agent_metas(), agent_meta(id), agent_role(id, lang), discover_bin(id, &overrides)
detect_agents(&overrides).await -> Vec<AgentAvailability>   // installed? version?
RoleConfig { analyst, coder, reviewer, security, tester, active_steps }, role_info(key, lang), role_step_label(key, lang), roles_table(&cfg, lang)
CouncilSummary::from_responses(&responses, lang)

// history / projects
save_session_history(history_dir, project_name, project_path, &turns, lang).await -> SavedHistory { markdownPath, jsonPath }
list_history(history_dir, Option<&str>).await -> Vec<HistoryEntry>
scan_projects(source_dir).await -> Vec<ProjectInfo>; find_project(&projects, choice); filter_projects(&projects, text); default_source_dir()

// i18n
enum Lang { En, Tr }  t(lang, en, tr)  Lang::parse / from_env / toggled
```

### Member ids

`RoleConfig` fields hold member ids:

* CLI agent: `claude`, `codex`, `cursor`, `agy`, `grok`, `qwen`, `muse`, `hermes`
* Polymind model: `model:<provider>/<model>` (e.g. `model:groq/llama-3.3-70b`)
* Polymind alias: `alias:<handle>` (resolved through `CouncilEnv.aliases`)

Unknown / unresolvable ids fall back to the stage default (claude, codex, cursor, grok, agy), like the Python
`agents.get(id, default)`.

CLI agents run through `tokio::process` in the project directory: stdin null, `CREATE_NO_WINDOW`, 300 s timeout,
cancellable. Windows `.cmd` npm shims are resolved to `node script.js` so multi-line prompts survive.
Model pinning: `CouncilEnv.agent_models[id]` or env `AGENT_COUNCIL_MODEL_<ID>`.

### Safety

`execute_plan` calls `ExecutionGate::confirm` before **every** shell command: `"run_tests"`, `"ui_build"`,
`"deploy"` (`detail` = command + working directory). A denied test/build is skipped, a denied deploy never runs
(`ExecutionOutcome.deploy_skipped = true`). Agents themselves run in write mode during execution (CLI flags such as
`--dangerously-skip-permissions`, Polymind models with `write_mode = true`), so gate/permission policy for model
members belongs in the `ModelMemberRunner` implementation.

## Events

Every event is `AgentEvent::Status { topic: "council", payload }`. Payload = `CouncilEnvelope`:
`{ "runId": string, "kind": <below>, ...fields }` (camelCase). `AgentResponse` =
`{ agentId, name, role, success, content, executionTimeSecs, error, isLimited }`.

| kind | fields |
|---|---|
| `started` | `mode` ("discuss"/"execute"), `projectName`, `projectPath`, `message` |
| `stageStarted` | `stage` 1..5, `total` 5, `role`, `roleTitle`, `agentId`, `agentName`, `icon`, `message` |
| `stageFinished` | `stage`, `role`, `response` |
| `phaseStarted` | `phase` 1 code / 2 review / 3 tests / 4 UI build / 5 deploy, `name`, `attempt`, `maxAttempts`, `agentId`, `agentName`, `message` |
| `agentOutput` | `phase`, `response` (coder / test writer / fixer output) |
| `modifiedFiles` | `status` (`git status --short`) |
| `reviewResult` | `approved`, `feedback`, `reviewerId`, `reviewerName`, `attempt`, `maxAttempts` |
| `testResult` | `passed`, `skipped`, `command`, `exitCode`, `outputTail`, `attempt`, `maxAttempts` |
| `coderSwapped` | `from`, `to`, `reason` |
| `buildResult` | `passed`, `skipped`, `command`, `exitCode`, `outputTail`, `attempt`, `maxAttempts` |
| `deployResult` | `success`, `skipped`, `command`, `exitCode`, `outputTail` |
| `message` | `level` (info/success/warn/error), `text` (narrative line of the original CLI) |
| `summary` | `summary`: `CouncilSummary` `{ title, rows[{agentId,name,role,status,statusLabel,success,isLimited,seconds}], totalSeconds, succeeded, failed, limited }` |
| `finished` | `mode`, `success`, `message` |

Typical discussion: `started`, (`stageStarted`, `stageFinished`) x5, `summary`, `finished`.
Typical execution: `started`, `message`, (`phaseStarted`, `agentOutput`, `modifiedFiles`, `phaseStarted`, `agentOutput`,
`reviewResult`)+, `testResult`..., `buildResult`..., `deployResult`, `finished`.

## History

`save_session_history` writes `<dir>/<YYYY-MM-DD_HH-MM-SS>_<project>.md` (same report as `history_manager.py`) and a
`.json` twin (`{project, projectPath, savedAt, lang, turns}`).
