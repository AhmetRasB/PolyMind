// THE desktop command contract. Every function maps 1:1 to a Tauri command
// in apps/desktop/src-tauri/src/commands/*.rs with the SAME snake_case name.
// Arguments are passed as ONE object named `args` (Rust: `args: XxxArgs`) or
// as named camelCase params (Rust: snake_case params) exactly as written here.
//
// When not running inside Tauri (plain `pnpm dev` in a browser) calls are
// served by ./mock.ts so the UI can be developed and screenshot-tested alone.

import type * as T from "./types";

const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

async function call<R>(cmd: string, args?: Record<string, unknown>): Promise<R> {
  if (inTauri) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<R>(cmd, args);
  }
  const { mockInvoke } = await import("./mock");
  return mockInvoke<R>(cmd, args ?? {});
}

/** Subscribe to the single live event stream. Returns an unsubscribe fn. */
export async function onAgentEvent(cb: (e: T.AgentEvent) => void): Promise<() => void> {
  if (inTauri) {
    const { listen } = await import("@tauri-apps/api/event");
    return listen<T.AgentEvent>("agent-event", (ev) => cb(ev.payload));
  }
  const { mockListen } = await import("./mock");
  return mockListen(cb);
}

export const isTauri = inTauri;

export const api = {
  // ---- app / settings
  getSettings: () => call<T.AppSettings>("get_settings"),
  updateSettings: (settings: T.AppSettings) => call<T.AppSettings>("update_settings", { settings }),
  appInfo: () => call<{ version: string; dataDir: string; platform: string }>("app_info"),

  // ---- projects (folders)
  listProjects: () => call<T.Project[]>("list_projects"),
  addProject: (path: string) => call<T.Project>("add_project", { path }),
  removeProject: (id: string) => call<void>("remove_project", { id }),
  listFiles: (root: string, query?: string) => call<T.FileEntry[]>("list_files", { root, query: query ?? null }),

  // ---- sessions (chats, sub-chats, compare, teams)
  listSessions: (projectId?: string | null, includeArchived = false) =>
    call<T.SessionMeta[]>("list_sessions", { projectId: projectId ?? null, includeArchived }),
  createSession: (args: T.CreateSessionArgs) => call<T.SessionMeta>("create_session", { args }),
  updateSession: (session: T.SessionMeta) => call<T.SessionMeta>("update_session", { session }),
  deleteSession: (id: string) => call<void>("delete_session", { id }),
  forkSession: (sessionId: string, messageId: string) => call<T.SessionMeta>("fork_session", { sessionId, messageId }),
  getMessages: (sessionId: string) => call<T.Message[]>("get_messages", { sessionId }),
  searchMessages: (query: string) => call<[T.SessionMeta, T.Message][]>("search_messages", { query }),

  // ---- running
  /** Starts a run; returns runId. Progress arrives via onAgentEvent. */
  sendMessage: (args: T.SendMessageArgs) => call<string>("send_message", { args }),
  /** Edit a previous user message and re-run from there (restores files if checkpoints on). */
  editAndResend: (sessionId: string, messageId: string, text: string) => call<string>("edit_and_resend", { sessionId, messageId, text }),
  regenerate: (sessionId: string, target?: T.RouteTarget | null) => call<string>("regenerate", { sessionId, target: target ?? null }),
  cancelRun: (runId: string) => call<void>("cancel_run", { runId }),
  respondPermission: (requestId: string, decision: T.PermissionDecision) => call<void>("respond_permission", { requestId, decision }),
  setMode: (sessionId: string, mode: T.AgentMode) => call<void>("set_mode", { sessionId, mode }),
  runTeam: (args: T.RunTeamArgs) => call<string>("run_team", { args }),
  listSlashCommands: (projectId?: string | null) => call<T.SlashCommand[]>("list_slash_commands", { projectId: projectId ?? null }),

  // ---- checkpoints
  listCheckpoints: (sessionId: string) => call<T.Checkpoint[]>("list_checkpoints", { sessionId }),
  diffCheckpoint: (checkpointId: string) => call<T.CheckpointDiff>("diff_checkpoint", { checkpointId }),
  restoreCheckpoint: (checkpointId: string, mode: T.RestoreMode) => call<void>("restore_checkpoint", { checkpointId, mode }),

  // ---- models / providers / routing
  listModels: () => call<T.ModelInfo[]>("list_models"),
  refreshModels: () => call<T.ModelInfo[]>("refresh_models"),
  modelStats: () => call<T.ModelStats[]>("model_stats"),
  listProviders: () => call<T.ProviderStatus[]>("list_providers"),
  setProviderEnabled: (providerId: string, enabled: boolean) => call<void>("set_provider_enabled", { providerId, enabled }),
  addProviderKey: (providerId: string, label: string, key: string) => call<T.KeyInfo>("add_provider_key", { providerId, label, key }),
  removeProviderKey: (providerId: string, label: string) => call<void>("remove_provider_key", { providerId, label }),
  setKeyPriority: (providerId: string, label: string, priority: number) => call<void>("set_key_priority", { providerId, label, priority }),
  testProvider: (providerId: string) => call<T.ProviderStatus>("test_provider", { providerId }),
  saveCustomProvider: (config: T.ProviderConfig) => call<void>("save_custom_provider", { config }),
  deleteCustomProvider: (providerId: string) => call<void>("delete_custom_provider", { providerId }),
  listPresets: () => call<T.Preset[]>("list_presets"),
  savePreset: (preset: T.Preset) => call<T.Preset>("save_preset", { preset }),
  deletePreset: (slug: string) => call<void>("delete_preset", { slug }),
  detectLocalRuntimes: () => call<T.LocalRuntime[]>("detect_local_runtimes"),
  pullLocalModel: (runtimeId: string, model: string) => call<void>("pull_local_model", { runtimeId, model }),
  detectCliBridges: () => call<{ id: string; command: string; installed: boolean; loggedIn: boolean | null; version?: string | null }[]>("detect_cli_bridges"),

  // ---- usage analytics
  usageSummary: (query: T.UsageQuery) => call<T.UsageSummary>("usage_summary", { query }),
  recentUsage: (limit = 100) => call<T.UsageRecord[]>("recent_usage", { limit }),

  // ---- agents
  listAgents: () => call<T.AgentProfile[]>("list_agents"),
  saveAgent: (agent: T.AgentProfile) => call<T.AgentProfile>("save_agent", { agent }),
  deleteAgent: (id: string) => call<void>("delete_agent", { id }),
  listSkills: (projectId?: string | null) => call<T.Skill[]>("list_skills", { projectId: projectId ?? null }),

  // ---- MCP
  listMcpServers: () => call<T.McpServerStatus[]>("list_mcp_servers"),
  saveMcpServer: (config: T.McpServerConfig) => call<T.McpServerStatus>("save_mcp_server", { config }),
  deleteMcpServer: (name: string) => call<void>("delete_mcp_server", { name }),
  setMcpServerEnabled: (name: string, enabled: boolean) => call<void>("set_mcp_server_enabled", { name, enabled }),
  restartMcpServer: (name: string) => call<T.McpServerStatus>("restart_mcp_server", { name }),
  mcpCatalog: () => call<T.McpCatalogEntry[]>("mcp_catalog"),
  installMcpFromCatalog: (catalogId: string, params: Record<string, string>) => call<T.McpServerStatus>("install_mcp_from_catalog", { catalogId, params }),
  importMcpJson: (json: string) => call<T.McpServerStatus[]>("import_mcp_json", { json }),

  // ---- media studio
  listMediaModels: () => call<T.MediaModelInfo[]>("list_media_models"),
  generateMedia: (request: T.MediaRequest) => call<T.MediaJob[]>("generate_media", { request }),
  listMediaJobs: (limit = 200) => call<T.MediaJob[]>("list_media_jobs", { limit }),
  cancelMediaJob: (jobId: string) => call<void>("cancel_media_job", { jobId }),

  // ---- gateway / channels / automations
  gatewayStatus: () => call<T.GatewayStatus>("gateway_status"),
  saveGatewayConfig: (config: T.GatewayConfig) => call<T.GatewayStatus>("save_gateway_config", { config }),
  getGatewayConfig: () => call<T.GatewayConfig>("get_gateway_config"),
  listChannels: () => call<T.ChannelStatus[]>("list_channels"),
  saveChannel: (config: T.ChannelConfig, secret?: string | null) => call<T.ChannelStatus>("save_channel", { config, secret: secret ?? null }),
  deleteChannel: (id: string) => call<void>("delete_channel", { id }),
  approvePairing: (channelId: string, code: string) => call<void>("approve_pairing", { channelId, code }),
  listAutomations: () => call<T.Automation[]>("list_automations"),
  saveAutomation: (automation: T.Automation) => call<T.Automation>("save_automation", { automation }),
  deleteAutomation: (id: string) => call<void>("delete_automation", { id }),
  runAutomationNow: (id: string) => call<string>("run_automation_now", { id }),
};

export type Api = typeof api;
