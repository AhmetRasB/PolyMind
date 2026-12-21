import { create } from "zustand";
import { api } from "../api";
import type { AppSettings, ModelInfo, Preset, AgentProfile, SlashCommand } from "../types";
import { useLang } from "../i18n";

function applyTheme(theme: AppSettings["theme"]) {
  const dark = theme === "dark" || (theme === "system" && window.matchMedia?.("(prefers-color-scheme: dark)").matches);
  document.documentElement.classList.toggle("light", !dark);
}

interface SettingsState {
  settings: AppSettings | null;
  models: ModelInfo[];
  presets: Preset[];
  agents: AgentProfile[];
  commands: SlashCommand[];
  load: () => Promise<void>;
  loadModels: () => Promise<void>;
  update: (patch: Partial<AppSettings>) => Promise<void>;
}

export const useSettings = create<SettingsState>((set, get) => ({
  settings: null, models: [], presets: [], agents: [], commands: [],
  load: async () => {
    const s = await api.getSettings();
    if (s) { set({ settings: s }); applyTheme(s.theme); useLang.getState().setLang(s.language); }
    const [agents, presets] = await Promise.all([api.listAgents().catch(() => []), api.listPresets().catch(() => [])]);
    set({ agents: agents ?? [], presets: presets ?? [] });
    get().loadModels();
  },
  loadModels: async () => {
    const m = await api.listModels().catch(() => []);
    set({ models: m ?? [] });
  },
  update: async (patch) => {
    const cur = get().settings;
    if (!cur) return;
    const next = { ...cur, ...patch };
    set({ settings: next });
    applyTheme(next.theme);
    useLang.getState().setLang(next.language);
    const saved = await api.updateSettings(next).catch(() => null);
    if (saved) set({ settings: saved });
  },
}));

if (typeof window !== "undefined") {
  window.matchMedia?.("(prefers-color-scheme: dark)").addEventListener?.("change", () => {
    const s = useSettings.getState().settings;
    if (s?.theme === "system") applyTheme("system");
  });
}
