import { create } from "zustand";
import { uid } from "../utils";

export type View = "chat" | "models" | "mcp" | "media" | "analytics" | "automations" | "settings";
export type RightTab = "files" | "todos" | "agents" | "tools";
export interface Toast { id: string; level: "info" | "warn" | "error" | "ok"; text: string }

const ls = {
  get<T>(k: string, d: T): T { try { const v = localStorage.getItem("pm." + k); return v == null ? d : (JSON.parse(v) as T); } catch { return d; } },
  set(k: string, v: unknown) { try { localStorage.setItem("pm." + k, JSON.stringify(v)); } catch { /* ignore */ } },
};

interface UIState {
  view: View;
  activeSessionId: string | null;
  activeProjectId: string | null;
  sidebarOpen: boolean; sidebarWidth: number;
  rightOpen: boolean; rightWidth: number; rightTab: RightTab;
  diffCheckpointId: string | null;
  paletteOpen: boolean; teamOpen: boolean;
  platform: string;
  toasts: Toast[];
  setView: (v: View) => void;
  selectSession: (id: string | null) => void;
  setActiveProject: (id: string | null) => void;
  toggleSidebar: () => void; setSidebarWidth: (w: number) => void;
  toggleRight: (open?: boolean) => void; setRightWidth: (w: number) => void; setRightTab: (t: RightTab) => void;
  openDiff: (checkpointId: string | null) => void;
  setPalette: (o: boolean) => void; setTeamOpen: (o: boolean) => void;
  setPlatform: (p: string) => void;
  toast: (text: string, level?: Toast["level"]) => void;
  dismissToast: (id: string) => void;
}

export const useUI = create<UIState>((set, get) => ({
  view: "chat",
  activeSessionId: null,
  activeProjectId: ls.get<string | null>("project", null),
  sidebarOpen: ls.get("sidebarOpen", true), sidebarWidth: ls.get("sidebarWidth", 280),
  rightOpen: ls.get("rightOpen", false), rightWidth: ls.get("rightWidth", 380), rightTab: "files",
  diffCheckpointId: null,
  paletteOpen: false, teamOpen: false,
  platform: "windows",
  toasts: [],
  setView: (view) => set({ view }),
  selectSession: (id) => set({ activeSessionId: id, view: "chat" }),
  setActiveProject: (id) => { ls.set("project", id); set({ activeProjectId: id }); },
  toggleSidebar: () => { const v = !get().sidebarOpen; ls.set("sidebarOpen", v); set({ sidebarOpen: v }); },
  setSidebarWidth: (w) => { const v = Math.max(220, Math.min(460, w)); ls.set("sidebarWidth", v); set({ sidebarWidth: v }); },
  toggleRight: (open) => { const v = open ?? !get().rightOpen; ls.set("rightOpen", v); set({ rightOpen: v }); },
  setRightWidth: (w) => { const v = Math.max(300, Math.min(720, w)); ls.set("rightWidth", v); set({ rightWidth: v }); },
  setRightTab: (rightTab) => set({ rightTab }),
  openDiff: (diffCheckpointId) => { ls.set("rightOpen", true); set({ diffCheckpointId, rightTab: "files", rightOpen: true }); },
  setPalette: (paletteOpen) => set({ paletteOpen }),
  setTeamOpen: (teamOpen) => set({ teamOpen }),
  setPlatform: (platform) => set({ platform }),
  toast: (text, level = "info") => {
    const id = uid("toast");
    set((s) => ({ toasts: [...s.toasts, { id, level, text }].slice(-4) }));
    setTimeout(() => get().dismissToast(id), level === "error" ? 6000 : 3200);
  },
  dismissToast: (id) => set((s) => ({ toasts: s.toasts.filter((x) => x.id !== id) })),
}));
