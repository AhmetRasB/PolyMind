// Mirror of crates/pm-types (camelCase JSON). Keep in sync with the Rust side.
// Tagged unions use `type` with snake_case variant names.

export type ModelRefStr = string; // "provider/model"

// ---------------------------------------------------------------- models
export type Modality = "text" | "image" | "audio" | "video" | "file" | "embedding";
export interface Capabilities { tools: boolean; vision: boolean; reasoning: boolean; streaming: boolean; jsonMode: boolean }
export type Pricing =
  | { type: "free" }
  | { type: "per_million"; input: number; output: number }
  | { type: "subscription" }
  | { type: "local" }
  | { type: "unknown" };
export interface ModelInfo {
  id: string; provider: string; displayName: string; description?: string | null;
  contextWindow?: number | null; maxOutput?: number | null; capabilities: Capabilities;
  inputModalities: Modality[]; outputModalities: Modality[]; pricing: Pricing; free: boolean; tags: string[];
}
export type ProviderKind = "openai_compatible" | "anthropic" | "gemini" | "ollama" | "cli_bridge";
export type AuthMethod = "api_key" | "none" | "cli_login";
export type ProviderTier = "free" | "paid" | "local" | "subscription";
export interface FreeTierLimits { rpm?: number | null; rpd?: number | null; tpm?: number | null; tpd?: number | null; notes?: string | null }
export interface ProviderConfig {
  id: string; displayName: string; kind: ProviderKind; tier: ProviderTier; baseUrl?: string | null; auth: AuthMethod;
  apiKeyEnv?: string | null; freeTier?: FreeTierLimits | null; extraHeaders: Record<string, string>; cliCommand?: string | null;
  signupUrl?: string | null; docsUrl?: string | null; description?: string | null; defaultModels: ModelInfo[]; builtin: boolean;
}

// ---------------------------------------------------------------- routing
export type RouteSort = "free_first" | "price" | "throughput" | "latency" | "quality";
export interface RoutingPrefs {
  sort: RouteSort; order: string[]; only: string[]; ignore: string[]; allowFallbacks: boolean;
  requireCapabilities: boolean; maxPriceInput?: number | null; maxPriceOutput?: number | null; freeOnly: boolean;
}
export type RouteTarget =
  | { type: "model"; model: ModelRefStr; fallbacks: ModelRefStr[] }
  | { type: "auto"; tags: string[] }
  | { type: "preset"; slug: string };
export interface Preset {
  slug: string; name: string; description?: string | null; models: ModelRefStr[]; routing: RoutingPrefs;
  systemPrompt?: string | null; temperature?: number | null; maxTokens?: number | null; version: number; updatedAt: number;
}
export interface KeyInfo { providerId: string; label: string; masked: string; priority: number; enabled: boolean; cooldownUntil?: number | null; lastError?: string | null }
export type ProviderHealth = "unknown" | "ok" | "no_key" | "auth_error" | "rate_limited" | "down" | "not_installed";
export interface ModelStats { model?: ModelRefStr | null; requests: number; errors: number; p50TtftMs?: number | null; p90TtftMs?: number | null; p50TokensPerSec?: number | null; lastUsed?: number | null }
export interface ProviderStatus {
  config: ProviderConfig; enabled: boolean; health: ProviderHealth; keys: KeyInfo[]; modelCount: number;
  requestsToday: number; tokensToday: number; lastError?: string | null;
}

// ---------------------------------------------------------------- messages
export type Role = "system" | "user" | "assistant" | "tool";
export type ContentPart =
  | { type: "text"; text: string }
  | { type: "image"; mediaType: string; dataBase64: string }
  | { type: "file"; path: string; text: string }
  | { type: "thinking"; text: string; signature?: string | null }
  | { type: "tool_call"; id: string; name: string; arguments: unknown }
  | { type: "tool_result"; callId: string; name: string; content: string; isError: boolean };
export interface Message { id: string; role: Role; parts: ContentPart[]; model?: ModelRefStr | null; agent?: string | null; createdAt: number }
export interface Usage { inputTokens: number; outputTokens: number; cachedInputTokens: number; reasoningTokens: number }
export type StopReason = "end_turn" | "tool_use" | "max_tokens" | "stop_sequence" | "cancelled" | "error";

// ---------------------------------------------------------------- permissions
export type RiskLevel = "read_only" | "read_external" | "write" | "write_external" | "execute_safe" | "execute" | "browser" | "network" | "mcp" | "dangerous";
export interface AutoApprove {
  readProject: boolean; readAll: boolean; editProject: boolean; editAll: boolean; executeSafe: boolean; executeAll: boolean;
  browser: boolean; network: boolean; mcp: boolean; mcpToolAllowlist: string[]; notify: boolean; yolo: boolean;
}
export type AgentMode = "plan" | "act";
export interface PermissionRequest { id: string; sessionId: string; runId: string; tool: string; input: unknown; risk: RiskLevel; summary: string; diff?: string | null }
export type PermissionDecision = { type: "allow" } | { type: "allow_session" } | { type: "deny"; reason?: string | null };

// ---------------------------------------------------------------- sessions
export interface Project { id: string; name: string; path: string; createdAt: number; lastOpenedAt?: number | null }
export type SessionKind = "chat" | "sub_chat" | "sub_agent" | "compare" | "team";
export interface SessionMeta {
  id: string; projectId?: string | null; parentId?: string | null; parentMessageId?: string | null; title: string; kind: SessionKind;
  cwd?: string | null; target: RouteTarget; planTarget?: RouteTarget | null; compareModels: ModelRefStr[]; agentProfileId?: string | null;
  mode: AgentMode; routing: RoutingPrefs; autoApprove?: AutoApprove | null; createdAt: number; updatedAt: number;
  archived: boolean; pinned: boolean; costUsd: number; totalTokens: number;
}
export interface AgentProfile {
  id: string; handle: string; name: string; description: string; target: RouteTarget; systemPrompt: string;
  tools: string[]; mcpServers: string[]; color?: string | null; icon?: string | null; builtin: boolean;
}
export interface ModelAlias { handle: string; target: RouteTarget }
export interface Checkpoint { id: string; sessionId: string; messageId: string; commit: string; createdAt: number; filesChanged: number; label?: string | null }
export type RestoreMode = "files" | "task" | "files_and_task";
export interface UsageRecord {
  id: string; sessionId?: string | null; model: ModelRefStr; inputTokens: number; outputTokens: number; costUsd: number;
  ttftMs?: number | null; durationMs: number; ok: boolean; error?: string | null; source: string; createdAt: number;
}
export interface UsageQuery { since?: number | null; until?: number | null; provider?: string | null; source?: string | null }
export interface UsageBucket { key: string; requests: number; errors: number; inputTokens: number; outputTokens: number; costUsd: number }
export interface UsageSummary { total: UsageBucket; byDay: UsageBucket[]; byModel: UsageBucket[]; byProvider: UsageBucket[]; estimatedSavingsUsd: number }

// ---------------------------------------------------------------- events
export type NoticeLevel = "info" | "warn" | "error";
export type AgentEvent =
  | { type: "run_started"; runId: string; sessionId: string; model?: ModelRefStr | null; parentRunId?: string | null; agent?: string | null; mode: AgentMode }
  | { type: "text_delta"; runId: string; sessionId: string; messageId: string; text: string }
  | { type: "thinking_delta"; runId: string; sessionId: string; messageId: string; text: string }
  | { type: "tool_call_started"; runId: string; sessionId: string; messageId: string; callId: string; name: string; input: unknown; summary: string }
  | { type: "tool_call_progress"; runId: string; sessionId: string; callId: string; text: string }
  | { type: "tool_call_finished"; runId: string; sessionId: string; callId: string; output: string; isError: boolean; metadata?: any }
  | { type: "permission_requested"; request: PermissionRequest }
  | { type: "permission_resolved"; requestId: string; allowed: boolean }
  | { type: "message_completed"; sessionId: string; message: Message }
  | { type: "usage_updated"; runId: string; sessionId: string; model: ModelRefStr; usage: Usage; costUsd?: number | null }
  | { type: "model_fallback"; runId: string; sessionId: string; from: ModelRefStr; to: ModelRefStr; reason: string }
  | { type: "sub_agent_spawned"; parentRunId: string; parentSessionId: string; childSessionId: string; childRunId: string; agent: string; model?: ModelRefStr | null; task: string }
  | { type: "checkpoint_created"; sessionId: string; checkpoint: Checkpoint }
  | { type: "mode_changed"; sessionId: string; mode: AgentMode }
  | { type: "run_finished"; runId: string; sessionId: string; stopReason: StopReason; error?: string | null; usage?: Usage | null }
  | { type: "session_updated"; session: SessionMeta }
  | { type: "status"; topic: string; payload: any }
  | { type: "notice"; level: NoticeLevel; message: string };

// ---------------------------------------------------------------- media
export type MediaKind = "image" | "video" | "speech" | "transcription" | "music";
export interface MediaModelInfo {
  model: ModelRefStr; kind: MediaKind; displayName: string; description?: string | null; free: boolean; needsKey: boolean;
  local: boolean; voices: string[]; sizes: string[]; priceHint?: string | null;
}
export interface MediaRequest {
  kind?: MediaKind | null; prompt: string; negativePrompt?: string | null; models: ModelRefStr[]; size?: string | null; count?: number | null;
  voice?: string | null; durationSecs?: number | null; seed?: number | null; inputPath?: string | null; language?: string | null;
}
export type MediaJobStatus = "queued" | "running" | "succeeded" | "failed" | "cancelled";
export interface MediaAsset { path: string; mime: string; width?: number | null; height?: number | null; durationSecs?: number | null; text?: string | null }
export interface MediaJob {
  id: string; batchId: string; kind: MediaKind; model: ModelRefStr; prompt: string; status: MediaJobStatus; progress?: number | null;
  assets: MediaAsset[]; error?: string | null; createdAt: number; finishedAt?: number | null; costUsd?: number | null;
}

// ---------------------------------------------------------------- MCP / gateway / channels / automations
export type McpTransport =
  | { type: "stdio"; command: string; args: string[]; env: Record<string, string> }
  | { type: "streamable_http"; url: string; headers: Record<string, string> }
  | { type: "sse"; url: string; headers: Record<string, string> };
export interface McpServerConfig { name: string; transport: McpTransport; enabled: boolean; autoApprove: string[]; timeoutSecs?: number | null; catalogId?: string | null }
export type McpServerState = "stopped" | "starting" | "running" | "error" | "disabled";
export interface McpToolInfo { name: string; description: string; inputSchema: unknown }
export interface McpServerStatus { config: McpServerConfig; state: McpServerState; tools: McpToolInfo[]; resources: number; prompts: number; error?: string | null; stderrTail: string[] }
export interface McpCatalogEntry {
  id: string; name: string; description: string; category: string; replaces?: string | null; free: boolean; requiresKey?: string | null;
  transport: McpTransport; params: Record<string, string>; homepage?: string | null; license?: string | null; requires: string[]; tags: string[];
}
export interface GatewayConfig { enabled: boolean; host: string; port: number; apiKeys: string[]; mcpServer: boolean }
export interface GatewayStatus { running: boolean; url?: string | null; requestsServed: number; error?: string | null }
export type ChannelKind = "telegram" | "discord" | "slack" | "webhook";
export interface ChannelConfig {
  id: string; kind: ChannelKind; name: string; enabled: boolean; agentProfileId?: string | null; target?: RouteTarget | null;
  allowFrom: string[]; requireMention: boolean; settings: Record<string, string>;
}
export interface ChannelStatus { config: ChannelConfig; connected: boolean; error?: string | null; messagesHandled: number; pendingPairings: [string, string][] }
export type Schedule = { type: "cron"; expr: string } | { type: "every"; minutes: number } | { type: "at"; atMs: number } | { type: "webhook" };
export type Delivery =
  | { type: "session"; sessionId?: string | null }
  | { type: "channel"; channelId: string; to?: string | null }
  | { type: "webhook"; url: string }
  | { type: "notification" };
export interface Automation {
  id: string; name: string; enabled: boolean; schedule: Schedule; prompt: string; agentProfileId?: string | null; target?: RouteTarget | null;
  cwd?: string | null; delivery: Delivery; activeHours?: string | null; allowSilent: boolean; lastRunAt?: number | null; nextRunAt?: number | null; lastResult?: string | null;
}

// ---------------------------------------------------------------- app-level (desktop crate)
export interface AppSettings {
  theme: "dark" | "light" | "system";
  language: "tr" | "en";
  defaultTarget: RouteTarget;
  defaultPlanTarget?: RouteTarget | null;
  routing: RoutingPrefs;
  autoApprove: AutoApprove;
  checkpointsEnabled: boolean;
  aliases: ModelAlias[];
  /** Extra rule files loaded into the system prompt besides AGENTS.md / CLAUDE.md / .clinerules / .polymind/rules */
  globalInstructions: string;
  mediaOutputDir?: string | null;
  sendWithEnter: boolean;
}

export interface SendMessageArgs {
  sessionId: string;
  text: string;
  /** Absolute file paths attached (@file mentions / drag-drop). */
  attachments: string[];
  /** Inline images (base64). */
  images: { mediaType: string; dataBase64: string }[];
  /** Override target for this turn only (e.g. from an @model mention). */
  target?: RouteTarget | null;
  mode?: AgentMode | null;
}

export interface CreateSessionArgs {
  projectId?: string | null;
  parentId?: string | null;
  parentMessageId?: string | null;
  title?: string | null;
  kind?: SessionKind | null;
  target?: RouteTarget | null;
  compareModels?: ModelRefStr[];
  agentProfileId?: string | null;
  cwd?: string | null;
}

export type TeamMode = "parallel" | "council" | "pipeline" | "coordinator";
export interface RunTeamArgs {
  sessionId: string;
  task: string;
  /** Agent profile ids or "model:<provider/model>" entries. */
  members: string[];
  mode: TeamMode;
  /** Model that synthesizes council answers / coordinates. */
  synthesizer?: RouteTarget | null;
}

export interface LocalRuntime { id: "ollama" | "lmstudio" | "llamacpp" | "vllm" | "jan"; name: string; baseUrl: string; running: boolean; installed: boolean; models: string[]; installUrl: string }
export interface SlashCommand { name: string; description: string; source: "builtin" | "workflow" | "skill" | "mcp"; template?: string | null }
export interface Skill { id: string; name: string; description: string; path: string; enabled: boolean }
export interface FileEntry { path: string; name: string; isDir: boolean }
export interface CheckpointDiff { files: { path: string; status: "added" | "modified" | "deleted"; diff: string }[] }
