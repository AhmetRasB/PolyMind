import type { TranslationMap } from "../lib/types.ts";
import { en } from "./en.ts";

const enRouteSubtitles = {
  subtitles: {
    device: "App settings and capabilities on this Mac.",
    devicePermissions: "Manage macOS access, location, and computer presence.",
    agentsHome: "Who is on your team and what they are doing",
    agents: "Workspaces, tools, identities.",
    activity: "Recent sessions across people using this gateway.",
    meetings: "Meeting notes and transcripts across this gateway.",
    apps: "Tool servers, agents, channels, the local API and model runtimes connected to Polymind.",
    portals: "Save a chat or council report as a standalone HTML or Markdown file.",
    approvals: "Recent exec, plugin, and system-agent approvals.",
    roles: "Permission presets for agents and projects: what they may do without asking and which tools they get.",
    access: "How this Polymind can be reached: the window token, allowed origins and the local API server.",
    workboard: "Agent work queue and session handoff.",
    worktrees: "Extra git folders for agents, each on its own branch.",
    projects: "Repositories and workspaces people can start sessions in.",
    channels: "Telegram, Discord, Slack and webhook channels that let people talk to your agents.",
    connection: "Manage how this browser connects to the Gateway.",
    sessions: "Active sessions and defaults.",
    systems: "This computer and the Polymind server.",
    usage: "Tokens, requests and latency across your models.",
    cron: "Schedule recurring tasks for your agent.",
    skills: "Manage your agent skills",
    plugins: "Add capabilities with plugins.",
    skillWorkshop: "Drafts, recent changes, and skills your agent learned.",
    devices: "The screens connected to Polymind right now, and this computer. Disconnect any you do not recognise.",
    templates: "Reusable prompts with a model, mode and project.",
    cloudWorkers: "Agent runs working in the background on this computer: see and stop them.",
    chat: "Gateway chat for quick interventions.",
    dashboards: "Recent sessions, models and today's activity.",
    custodian: "System setup and care.",
    config: "Legacy settings route; opens Appearance.",
    profile: "Manage your name, avatar, and connected accounts.",
    communications: "Messages, text-to-speech, and meeting capture settings.",
    appearance: "Theme and UI settings.",
    lobsterdex: "Every lobster palette that has visited this browser.",
    automation: "Scheduled automations, webhooks and background runs.",
    mcp: "Connect and manage MCP servers that provide tools to OpenClaw.",
    memory: "What Polymind remembers about you and your projects: add, edit, switch off or delete.",
    search: "Search memories, library documents and chats, and see how agents search the web.",
    talk: "Voice conversations",
    infrastructure: "The programs and files Polymind relies on, and whether each one works.",
    labs: "Experimental switches that change how Polymind behaves.",
    updates: "What changed on this Gateway, and what’s next.",
    about: "Web app and connected Gateway build identity.",
    aiAgents: "Global agent defaults: skills, tools, and session.",
    council: "Several models deliberate on a task, then build it with review, tests and deploy.", // POLYMIND: council
    modelSetup: "Connect a verified AI model",
    modelProviders: "Connect providers and choose the models your agents use.",
    accounts: "Providers, API keys, models, aliases and routing.", // POLYMIND: accounts
    localModels: "Models that run on this computer: recommendations for your hardware, Ollama and LM Studio.", // POLYMIND: local
    skillPacks: "Install skill packs and plugins from the catalog, a folder or a git URL, and choose what the agent can use.", // POLYMIND: skills
    memoryImport: "Bring memories from another assistant or a notes file.",
    notifications: "Choose when you get notifications.",
    security: "Command permissions, tool profiles, and access.",
    advanced: "Manage all settings, including the raw config.",
    debug: "Snapshots, events, RPC.",
    logs: "Live gateway logs.",
    plugin: "Plugin-provided panel.",
    secrets: "API keys in your keychain, by name and status.",
  },
} satisfies TranslationMap;

export const registerRouteSubtitlesEnglish = Object.assign(
  () => {
    Object.assign(en.subtitles, enRouteSubtitles.subtitles);
  },
  { catalog: enRouteSubtitles },
);
