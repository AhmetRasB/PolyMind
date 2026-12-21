// Sessions / messages / runs state, driven by the AgentEvent stream.
import { create } from "zustand";
import { api } from "../api";
import type { AgentEvent, Checkpoint, ContentPart, Message, PermissionRequest, Project, SessionMeta } from "../types";
import { uid, messageText } from "../utils";
import { useUI } from "./ui";

export interface ToolLive { name: string; status: "running" | "ok" | "error"; summary?: string; progress: string[]; output?: string; metadata?: any }
export interface Note { id: string; sessionId: string; at: number; kind: "fallback" | "error" | "info" | "warn"; text: string; runId?: string }
export interface RunInfo { runId: string; sessionId: string; model?: string | null; agent?: string | null; parentRunId?: string | null; mode: string; startedAt: number }
export interface Todo { id: string; text: string; status: "pending" | "in_progress" | "done" }
export interface SpawnInfo { childSessionId: string; parentSessionId: string; agent: string; model?: string | null; task: string; parentRunId: string }

interface DataState {
  ready: boolean;
  projects: Project[];
  sessions: Record<string, SessionMeta>;
  messages: Record<string, Message[]>;
  loaded: Record<string, boolean>;
  tools: Record<string, ToolLive>;
  notes: Record<string, Note[]>;
  runs: Record<string, RunInfo>;
  permissions: PermissionRequest[];
  checkpoints: Record<string, Checkpoint[]>;
  todos: Record<string, Todo[]>;
  spawns: Record<string, SpawnInfo>;
  status: Record<string, any>;

  init: () => Promise<void>;
  reloadSessions: () => Promise<void>;
  reloadProjects: () => Promise<void>;
  loadMessages: (id: string, force?: boolean) => Promise<void>;
  upsertSession: (s: SessionMeta) => void;
  removeSession: (id: string) => void;
  addOptimisticUser: (sessionId: string, text: string, images?: { mediaType: string; dataBase64: string }[], files?: string[]) => void;
  truncateFrom: (sessionId: string, messageId: string, newText?: string) => void;
  dropTrailingAssistant: (sessionId: string) => void;
  clearNotes: (sessionId: string) => void;
  applyEvent: (e: AgentEvent) => void;
}

function ensureMsg(list: Message[], messageId: string, run: RunInfo | undefined): { list: Message[]; msg: Message } {
  const i = list.findIndex((m) => m.id === messageId);
  if (i >= 0) {
    const msg = { ...list[i], parts: [...list[i].parts] };
    const l = list.slice(); l[i] = msg;
    return { list: l, msg };
  }
  const msg: Message = { id: messageId, role: "assistant", parts: [], model: run?.model ?? null, agent: run?.agent ?? null, createdAt: Date.now() };
  return { list: [...list, msg], msg };
}

function appendText(msg: Message, kind: "text" | "thinking", text: string) {
  const last = msg.parts[msg.parts.length - 1];
  if (last && last.type === kind) msg.parts[msg.parts.length - 1] = { ...last, text: (last as any).text + text } as ContentPart;
  else msg.parts.push({ type: kind, text } as ContentPart);
}

function parseTodos(payload: any): { sessionId?: string; items: Todo[] } | null {
  if (!payload) return null;
  const arr = Array.isArray(payload) ? payload : payload.items ?? payload.todos;
  if (!Array.isArray(arr)) return null;
  const items: Todo[] = arr.map((x: any, i: number) => ({
    id: String(x.id ?? i),
    text: String(x.text ?? x.content ?? x.title ?? ""),
    status: x.status === "done" || x.status === "completed" || x.done === true ? "done" : x.status === "in_progress" ? "in_progress" : "pending",
  }));
  return { sessionId: Array.isArray(payload) ? undefined : payload.sessionId, items };
}

export const useData = create<DataState>((set, get) => ({
  ready: false, projects: [], sessions: {}, messages: {}, loaded: {}, tools: {}, notes: {}, runs: {}, permissions: [],
  checkpoints: {}, todos: {}, spawns: {}, status: {},

  init: async () => {
    await Promise.all([get().reloadProjects(), get().reloadSessions()]);
    set({ ready: true });
  },
  reloadProjects: async () => { set({ projects: (await api.listProjects()) ?? [] }); },
  reloadSessions: async () => {
    const list = (await api.listSessions(null, true)) ?? [];
    set({ sessions: Object.fromEntries(list.map((s) => [s.id, s])) });
  },
  loadMessages: async (id, force) => {
    if (!force && get().loaded[id]) return;
    set((s) => ({ loaded: { ...s.loaded, [id]: true } }));
    const [msgs, cps] = await Promise.all([api.getMessages(id), api.listCheckpoints(id).catch(() => [])]);
    set((s) => {
      // keep any live streaming message that is not yet persisted
      const live = (s.messages[id] ?? []).filter((m) => !(msgs ?? []).some((x) => x.id === m.id) && (m.id.startsWith("tmp-") || Object.keys(s.runs).some((r) => s.runs[r].sessionId === id)));
      return { messages: { ...s.messages, [id]: [...(msgs ?? []), ...live] }, checkpoints: { ...s.checkpoints, [id]: cps ?? [] } };
    });
  },
  upsertSession: (sess) => set((s) => ({ sessions: { ...s.sessions, [sess.id]: sess } })),
  removeSession: (id) => set((s) => {
    const sessions = { ...s.sessions };
    const kill = new Set<string>([id]);
    let grew = true;
    while (grew) { grew = false; for (const x of Object.values(sessions)) if (x.parentId && kill.has(x.parentId) && !kill.has(x.id)) { kill.add(x.id); grew = true; } }
    kill.forEach((k) => delete sessions[k]);
    return { sessions };
  }),
  addOptimisticUser: (sessionId, text, images, files) => set((s) => {
    const parts: ContentPart[] = [];
    (images ?? []).forEach((im) => parts.push({ type: "image", mediaType: im.mediaType, dataBase64: im.dataBase64 }));
    (files ?? []).forEach((f) => parts.push({ type: "file", path: f, text: "" }));
    parts.push({ type: "text", text });
    const msg: Message = { id: uid("tmp"), role: "user", parts, createdAt: Date.now() };
    return { messages: { ...s.messages, [sessionId]: [...(s.messages[sessionId] ?? []), msg] } };
  }),
  truncateFrom: (sessionId, messageId, newText) => set((s) => {
    const list = s.messages[sessionId] ?? [];
    const i = list.findIndex((m) => m.id === messageId);
    if (i < 0) return {};
    const kept = list.slice(0, i + 1);
    if (newText != null) kept[i] = { ...kept[i], parts: [...kept[i].parts.filter((p) => p.type !== "text"), { type: "text", text: newText }] };
    return { messages: { ...s.messages, [sessionId]: kept } };
  }),
  dropTrailingAssistant: (sessionId) => set((s) => {
    const list = (s.messages[sessionId] ?? []).slice();
    while (list.length && list[list.length - 1].role !== "user") list.pop();
    return { messages: { ...s.messages, [sessionId]: list } };
  }),
  clearNotes: (sessionId) => set((s) => ({ notes: { ...s.notes, [sessionId]: [] } })),

  applyEvent: (e) => {
    const addNote = (n: Omit<Note, "id" | "at">) =>
      set((s) => ({ notes: { ...s.notes, [n.sessionId]: [...(s.notes[n.sessionId] ?? []), { ...n, id: uid("note"), at: Date.now() }].slice(-30) } }));
    switch (e.type) {
      case "run_started":
        set((s) => ({ runs: { ...s.runs, [e.runId]: { runId: e.runId, sessionId: e.sessionId, model: e.model, agent: e.agent, parentRunId: e.parentRunId, mode: e.mode, startedAt: Date.now() } } }));
        break;
      case "text_delta":
      case "thinking_delta":
        set((s) => {
          const { list, msg } = ensureMsg(s.messages[e.sessionId] ?? [], e.messageId, s.runs[e.runId]);
          appendText(msg, e.type === "text_delta" ? "text" : "thinking", e.text);
          return { messages: { ...s.messages, [e.sessionId]: list } };
        });
        break;
      case "tool_call_started":
        set((s) => {
          const { list, msg } = ensureMsg(s.messages[e.sessionId] ?? [], e.messageId, s.runs[e.runId]);
          if (!msg.parts.some((p) => p.type === "tool_call" && p.id === e.callId)) msg.parts.push({ type: "tool_call", id: e.callId, name: e.name, arguments: e.input });
          return {
            messages: { ...s.messages, [e.sessionId]: list },
            tools: { ...s.tools, [e.callId]: { name: e.name, status: "running", summary: e.summary, progress: [] } },
          };
        });
        break;
      case "tool_call_progress":
        set((s) => {
          const cur = s.tools[e.callId];
          if (!cur) return {};
          const progress = cur.progress.concat(e.text.split("\n")).slice(-300);
          return { tools: { ...s.tools, [e.callId]: { ...cur, progress } } };
        });
        break;
      case "tool_call_finished":
        set((s) => {
          const cur = s.tools[e.callId] ?? { name: "", progress: [], status: "running" as const };
          return { tools: { ...s.tools, [e.callId]: { ...cur, status: e.isError ? "error" : "ok", output: e.output, metadata: e.metadata } } };
        });
        break;
      case "permission_requested":
        set((s) => ({ permissions: s.permissions.some((p) => p.id === e.request.id) ? s.permissions : [...s.permissions, e.request] }));
        break;
      case "permission_resolved":
        set((s) => ({ permissions: s.permissions.filter((p) => p.id !== e.requestId) }));
        break;
      case "message_completed":
        set((s) => {
          const list = s.messages[e.sessionId] ?? [];
          const m = e.message;
          const i = list.findIndex((x) => x.id === m.id);
          let next: Message[];
          if (i >= 0) { next = list.slice(); next[i] = m; }
          else if (m.role === "user") {
            const txt = messageText(m);
            const j = list.findIndex((x) => x.id.startsWith("tmp-") && x.role === "user" && messageText(x) === txt);
            if (j >= 0) { next = list.slice(); next[j] = m; } else next = [...list, m];
          } else next = [...list, m];
          const tools = { ...s.tools };
          for (const p of m.parts) if (p.type === "tool_result" && !tools[p.callId]) tools[p.callId] = { name: p.name, status: p.isError ? "error" : "ok", progress: [], output: p.content };
          return { messages: { ...s.messages, [e.sessionId]: next }, tools };
        });
        break;
      case "usage_updated":
        set((s) => {
          const cur = s.sessions[e.sessionId];
          if (!cur) return {};
          return { sessions: { ...s.sessions, [cur.id]: { ...cur, totalTokens: cur.totalTokens + e.usage.inputTokens + e.usage.outputTokens, costUsd: cur.costUsd + (e.costUsd ?? 0) } } };
        });
        break;
      case "model_fallback":
        addNote({ sessionId: e.sessionId, kind: "fallback", text: `${e.from} → ${e.to}: ${e.reason}`, runId: e.runId });
        break;
      case "sub_agent_spawned":
        set((s) => ({ spawns: { ...s.spawns, [e.childSessionId]: { childSessionId: e.childSessionId, parentSessionId: e.parentSessionId, agent: e.agent, model: e.model, task: e.task, parentRunId: e.parentRunId } } }));
        if (!get().sessions[e.childSessionId]) get().reloadSessions();
        break;
      case "checkpoint_created":
        set((s) => ({ checkpoints: { ...s.checkpoints, [e.sessionId]: [...(s.checkpoints[e.sessionId] ?? []).filter((c) => c.id !== e.checkpoint.id), e.checkpoint] } }));
        break;
      case "mode_changed":
        set((s) => (s.sessions[e.sessionId] ? { sessions: { ...s.sessions, [e.sessionId]: { ...s.sessions[e.sessionId], mode: e.mode } } } : {}));
        break;
      case "run_finished":
        set((s) => {
          const runs = { ...s.runs }; delete runs[e.runId];
          // any permission requests of this run are void
          return { runs, permissions: s.permissions.filter((p) => p.runId !== e.runId) };
        });
        if (e.error || e.stopReason === "error") addNote({ sessionId: e.sessionId, kind: "error", text: e.error ?? "error", runId: e.runId });
        else if (e.stopReason === "cancelled") addNote({ sessionId: e.sessionId, kind: "info", text: "cancelled", runId: e.runId });
        break;
      case "session_updated":
        get().upsertSession(e.session);
        break;
      case "status": {
        if (e.topic === "todos") {
          const p = parseTodos(e.payload);
          const sid = p?.sessionId ?? useUI.getState().activeSessionId;
          if (p && sid) set((s) => ({ todos: { ...s.todos, [sid]: p.items } }));
        } else set((s) => ({ status: { ...s.status, [e.topic]: e.payload } }));
        break;
      }
      case "notice":
        useUI.getState().toast(e.message, e.level === "error" ? "error" : e.level === "warn" ? "warn" : "info");
        break;
    }
  },
}));

// ------------------------------------------------------------ selectors/helpers
export function useIsRunning(sessionId: string | null | undefined): boolean {
  return useData((s) => !!sessionId && Object.values(s.runs).some((r) => r.sessionId === sessionId));
}
export function runsOf(runs: Record<string, RunInfo>, sessionId: string) {
  return Object.values(runs).filter((r) => r.sessionId === sessionId);
}
