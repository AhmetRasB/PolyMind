// Imperative UI actions shared across features.
import { api } from "../api";
import type { AgentMode, CreateSessionArgs, RouteTarget, SessionMeta } from "../types";
import { t } from "../i18n";
import { useData } from "./data";
import { useUI } from "./ui";
import { useSettings } from "./settings";

export async function newChat(opts: Partial<CreateSessionArgs> = {}): Promise<SessionMeta | null> {
  const ui = useUI.getState();
  const data = useData.getState();
  const projectId = opts.projectId === undefined ? ui.activeProjectId : opts.projectId;
  const proj = data.projects.find((p) => p.id === projectId);
  try {
    const s = await api.createSession({ kind: "chat", ...opts, projectId: projectId ?? null, cwd: opts.cwd ?? proj?.path ?? null });
    data.upsertSession(s);
    useData.setState((st) => ({ messages: { ...st.messages, [s.id]: [] }, loaded: { ...st.loaded, [s.id]: true } }));
    ui.selectSession(s.id);
    return s;
  } catch (e) { ui.toast(String(e), "error"); return null; }
}

export async function newCompare(models: string[]) {
  return newChat({ kind: "compare", compareModels: models, title: t("compare.title") });
}

export async function openFolder(): Promise<void> {
  const ui = useUI.getState();
  let path: string | null = null;
  const { isTauri } = await import("../api");
  if (isTauri) {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ directory: true, multiple: false });
    path = typeof r === "string" ? r : null;
  } else {
    path = window.prompt(t("toast.folderPrompt"), "C:/Users/me/projects/demo");
  }
  if (!path) return;
  try {
    const p = await api.addProject(path);
    await useData.getState().reloadProjects();
    ui.setActiveProject(p.id);
    ui.toast(t("toast.folderAdded"), "ok");
    await newChat({ projectId: p.id, cwd: p.path });
  } catch (e) { ui.toast(String(e), "error"); }
}

export async function pickFolderForSession(sessionId: string) {
  const s = useData.getState().sessions[sessionId];
  if (!s) return;
  let path: string | null = null;
  const { isTauri } = await import("../api");
  if (isTauri) {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ directory: true, multiple: false });
    path = typeof r === "string" ? r : null;
  } else path = window.prompt(t("toast.folderPrompt"), s.cwd ?? "");
  if (path) await patchSession(sessionId, { cwd: path });
}

export async function patchSession(id: string, patch: Partial<SessionMeta>) {
  const cur = useData.getState().sessions[id];
  if (!cur) return;
  const next = { ...cur, ...patch };
  useData.getState().upsertSession(next);
  const saved = await api.updateSession(next).catch(() => null);
  if (saved) useData.getState().upsertSession(saved);
}

export function setTarget(id: string, target: RouteTarget) { return patchSession(id, { target }); }

export async function setMode(id: string, mode: AgentMode) {
  const cur = useData.getState().sessions[id];
  if (!cur) return;
  useData.getState().upsertSession({ ...cur, mode });
  await api.setMode(id, mode);
}

export async function deleteSession(id: string) {
  const ui = useUI.getState();
  await api.deleteSession(id);
  useData.getState().removeSession(id);
  if (ui.activeSessionId === id) {
    const rest = Object.values(useData.getState().sessions).filter((s) => !s.archived && !s.parentId).sort((a, b) => b.updatedAt - a.updatedAt);
    ui.selectSession(rest[0]?.id ?? null);
  }
  ui.toast(t("toast.sessionDeleted"));
}

export async function forkSession(sessionId: string, messageId?: string) {
  const list = useData.getState().messages[sessionId] ?? [];
  const mid = messageId ?? list[list.length - 1]?.id;
  if (!mid) return;
  const s = await api.forkSession(sessionId, mid);
  useData.getState().upsertSession(s);
  useData.getState().loadMessages(s.id, true);
  useUI.getState().selectSession(s.id);
}

export async function sendMessage(sessionId: string, text: string, opts: { attachments?: string[]; images?: { mediaType: string; dataBase64: string }[] } = {}) {
  const data = useData.getState();
  const s = data.sessions[sessionId];
  data.addOptimisticUser(sessionId, text, opts.images, opts.attachments);
  data.clearNotes(sessionId);
  try {
    await api.sendMessage({ sessionId, text, attachments: opts.attachments ?? [], images: opts.images ?? [], mode: s?.mode ?? null });
    // title auto-generation is backend business; nothing else to do
  } catch (e) { useUI.getState().toast(String(e), "error"); }
}

export function cycleMode(sessionId: string) {
  const s = useData.getState().sessions[sessionId];
  if (s) return setMode(sessionId, s.mode === "plan" ? "act" : "plan");
}

export function activeSettings() { return useSettings.getState().settings; }
