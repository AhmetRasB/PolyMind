// POLYMIND: Council page state. Module level on purpose: a deliberation keeps running (and keeps streaming
// events) while the user looks at another page, and the page picks the state up again when it is reopened.
import { createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import {
  emptyRun,
  parseApprovalEvent,
  reduceCouncilEvent,
  type AgentAvailability,
  type CouncilLang,
  type CouncilTurn,
  type HistoryEntry,
  type MembersPayload,
  type RoleConfig,
  type RolesPayload,
  type RunView,
  type ScanPayload,
  type StageView,
} from "./model.ts";

export const METHOD = {
  agents: "polymind.council.agents",
  pin: "polymind.council.agents.pin",
  members: "polymind.council.members",
  rolesGet: "polymind.council.roles.get",
  rolesSet: "polymind.council.roles.set",
  scan: "polymind.council.projects.scan",
  discuss: "polymind.council.discuss",
  execute: "polymind.council.execute",
  abort: "polymind.council.abort",
  runs: "polymind.council.runs",
  runGet: "polymind.council.run.get",
  sessionGet: "polymind.council.session.get",
  historyList: "polymind.council.history.list",
  historyGet: "polymind.council.history.get",
} as const;
export const EVENT = "polymind.council.event";

const PREFS_KEY = "polymind.council.prefs.v1";

type Prefs = { lang?: CouncilLang; sourceDir?: string; projectPath?: string; projectName?: string; sessionId?: string };

function readPrefs(): Prefs {
  try {
    return JSON.parse(localStorage.getItem(PREFS_KEY) ?? "{}") as Prefs;
  } catch {
    return {};
  }
}
function writePrefs(patch: Prefs) {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify({ ...readPrefs(), ...patch }));
  } catch {
    // storage unavailable: the page still works, it just forgets its choices
  }
}

export type Round = { runId: string; prompt: string; run: RunView };

const initial = readPrefs();

export const [lang, setLangSignal] = createSignal<CouncilLang | null>(initial.lang ?? null);
export const [sourceDir, setSourceDir] = createSignal(initial.sourceDir ?? "");
export const [projectPath, setProjectPathSignal] = createSignal(initial.projectPath ?? "");
export const [projectName, setProjectName] = createSignal(initial.projectName ?? "");
export const [scan, setScan] = createSignal<ScanPayload | null>(null);
export const [scanning, setScanning] = createSignal(false);
export const [members, setMembers] = createSignal<MembersPayload | null>(null);
export const [agents, setAgents] = createSignal<AgentAvailability[] | null>(null);
export const [agentsLoading, setAgentsLoading] = createSignal(false);
export const [roles, setRoles] = createSignal<RolesPayload | null>(null);
export const [rolesDraft, setRolesDraft] = createSignal<RoleConfig | null>(null);
export const [prompt, setPrompt] = createSignal("");
export const [sessionId, setSessionId] = createSignal<string | null>(null);
export const [rounds, setRounds] = createSignal<Round[]>([]);
export const [exec, setExec] = createSignal<RunView | null>(null);
export const [activeRunId, setActiveRunId] = createSignal<string | null>(null);
export const [history, setHistory] = createSignal<HistoryEntry[]>([]);
export const [error, setError] = createSignal<string | null>(null);
export const [notice, setNotice] = createSignal<string | null>(null);
export const [loaded, setLoaded] = createSignal(false);

let appRef: ApplicationContext | null = null;
let subscribed = false;
let bootstrapping: Promise<void> | null = null;

export function setLang(value: CouncilLang) {
  setLangSignal(value);
  writePrefs({ lang: value });
}

export function isSupported(app: ApplicationContext): boolean {
  return isGatewayMethodAdvertised(app.gateway.snapshot, METHOD.discuss) === true;
}

async function rpc<T>(method: string, params?: unknown): Promise<T> {
  const client = appRef?.gateway.snapshot.client;
  if (!client) {
    throw new Error("not connected");
  }
  return client.request<T>(method, params);
}

function pickLang(ui: CouncilLang): CouncilLang {
  return lang() ?? ui;
}

// ------------------------------------------------------------------ events

function updateRun(runId: string, fn: (r: RunView) => RunView): boolean {
  const rs = rounds();
  const i = rs.findIndex((r) => r.runId === runId);
  if (i >= 0) {
    const next = rs.slice();
    next[i] = { ...rs[i]!, run: fn(rs[i]!.run) };
    setRounds(next);
    return true;
  }
  const e = exec();
  if (e && e.runId === runId) {
    setExec(fn(e));
    return true;
  }
  return false;
}

function onGatewayEvent(event: { event: string; payload?: unknown }) {
  if (event.event === EVENT) {
    const payload = event.payload as { runId?: string; kind?: string } | undefined;
    if (!payload?.runId) {
      return;
    }
    updateRun(payload.runId, (r) => reduceCouncilEvent(r, payload));
    if (payload.kind === "finished" && payload.runId === activeRunId()) {
      setActiveRunId(null);
      void refreshHistory();
    }
    return;
  }
  if (event.event === "exec.approval.requested") {
    const a = parseApprovalEvent(event.payload);
    if (a && a.runId) {
      updateRun(a.runId, (r) => ({ ...r, approvals: [...r.approvals.filter((x) => x.id !== a.id), { id: a.id, action: a.action, detail: a.detail }] }));
    }
    return;
  }
  if (event.event === "exec.approval.resolved") {
    const id = (event.payload as { id?: string } | undefined)?.id;
    const rid = activeRunId();
    if (id && rid) {
      updateRun(rid, (r) => ({ ...r, approvals: r.approvals.filter((x) => x.id !== id) }));
    }
  }
}

function ensureSubscribed(app: ApplicationContext) {
  if (subscribed) {
    return;
  }
  subscribed = true;
  app.gateway.subscribeEvents((e) => onGatewayEvent(e as { event: string; payload?: unknown }));
}

// ----------------------------------------------------------------- loading

function viewFromTurn(runId: string, turn: CouncilTurn, projectName_: string, projectPath_: string): Round {
  const stages: StageView[] = turn.responses.map((r, i) => ({
    stage: i + 1,
    total: turn.responses.length,
    role: r.role,
    roleTitle: r.role,
    agentId: r.agentId,
    agentName: r.name,
    message: "",
    status: r.isLimited ? "limited" : r.success ? "done" : "failed",
    response: r,
  }));
  const run = emptyRun(runId, "discuss");
  run.projectName = projectName_;
  run.projectPath = projectPath_;
  run.stages = stages;
  run.finished = { success: stages.some((s) => s.status === "done"), message: "" };
  return { runId, prompt: turn.userPrompt, run };
}

async function loadRoles(uiLang: CouncilLang) {
  const res = await rpc<RolesPayload>(METHOD.rolesGet, { projectPath: projectPath() || undefined, lang: uiLang });
  setRoles(res);
  setRolesDraft(res.roles);
}

export async function refreshHistory() {
  try {
    const res = await rpc<{ entries: HistoryEntry[] }>(METHOD.historyList, {});
    setHistory(res.entries);
  } catch {
    // history is optional
  }
}

export async function runScan(dir?: string) {
  setScanning(true);
  try {
    const target = (dir ?? sourceDir()).trim();
    const res = await rpc<ScanPayload>(METHOD.scan, target ? { sourceDir: target } : {});
    setScan(res);
    setSourceDir(res.sourceDir);
    writePrefs({ sourceDir: res.sourceDir });
    setError(null);
  } catch (e) {
    setError(formatUiError(e));
  } finally {
    setScanning(false);
  }
}

export async function loadAgents() {
  setAgentsLoading(true);
  try {
    const res = await rpc<{ agents: AgentAvailability[] }>(METHOD.agents, {});
    setAgents(res.agents);
  } catch (e) {
    setError(formatUiError(e));
  } finally {
    setAgentsLoading(false);
  }
}

export async function savePin(agentId: string, model: string) {
  try {
    await rpc(METHOD.pin, { agentId, model });
    await loadAgents();
  } catch (e) {
    setError(formatUiError(e));
  }
}

async function restoreRuns() {
  const prefs = readPrefs();
  const sid = prefs.sessionId;
  if (sid && rounds().length === 0) {
    try {
      const s = await rpc<{ sessionId: string; projectName: string; projectPath: string; turns: CouncilTurn[] }>(METHOD.sessionGet, { sessionId: sid });
      if (s.projectPath === projectPath() || !projectPath()) {
        setSessionId(s.sessionId);
        setRounds(s.turns.map((t, i) => viewFromTurn(`restored-${i}`, t, s.projectName, s.projectPath)));
      }
    } catch {
      writePrefs({ sessionId: undefined });
    }
  }
  try {
    const list = await rpc<{ runs: { runId: string; mode: "discuss" | "execute"; running: boolean; projectPath: string; sessionId: string }[] }>(METHOD.runs, {});
    const mine = list.runs.filter((r) => r.projectPath === projectPath());
    const live = mine.find((r) => r.running);
    const latestExec = mine.find((r) => r.mode === "execute");
    for (const r of [live, latestExec && latestExec !== live ? latestExec : undefined]) {
      if (!r) {
        continue;
      }
      const got = await rpc<{ events: Record<string, unknown>[] }>(METHOD.runGet, { runId: r.runId });
      let view = emptyRun(r.runId, r.mode);
      for (const ev of got.events) {
        view = reduceCouncilEvent(view, ev);
      }
      if (r.mode === "execute") {
        setExec(view);
      } else if (r.running) {
        setSessionId(r.sessionId);
        const prompt_ = "";
        const rs = rounds().filter((x) => x.runId !== r.runId);
        setRounds([...rs, { runId: r.runId, prompt: prompt_, run: view }]);
      }
      if (r.running) {
        setActiveRunId(r.runId);
      }
    }
  } catch {
    // nothing to restore
  }
}

export function bootstrap(app: ApplicationContext, uiLang: CouncilLang): Promise<void> {
  appRef = app;
  ensureSubscribed(app);
  if (bootstrapping) {
    return bootstrapping;
  }
  bootstrapping = (async () => {
    try {
      const [m] = await Promise.all([rpc<MembersPayload>(METHOD.members, {}), loadRoles(uiLang), refreshHistory()]);
      setMembers(m);
      await runScan();
      await restoreRuns();
      setError(null);
    } catch (e) {
      setError(formatUiError(e));
    } finally {
      setLoaded(true);
      bootstrapping = null;
    }
  })();
  return bootstrapping;
}

export function attach(app: ApplicationContext) {
  appRef = app;
  ensureSubscribed(app);
}

// ----------------------------------------------------------------- actions

export async function chooseProject(path: string, name: string, uiLang: CouncilLang) {
  if (path === projectPath()) {
    return;
  }
  setProjectPathSignal(path);
  setProjectName(name);
  writePrefs({ projectPath: path, projectName: name, sessionId: undefined });
  newSession();
  if (path) {
    try {
      await loadRoles(uiLang);
    } catch (e) {
      setError(formatUiError(e));
    }
  }
}

export function setManualPath(path: string, uiLang: CouncilLang) {
  const name = path.split(/[\\/]+/u).filter(Boolean).pop() ?? "";
  void chooseProject(path.trim(), name, uiLang);
}

export function newSession() {
  setSessionId(null);
  setRounds([]);
  setExec(null);
  setNotice(null);
  writePrefs({ sessionId: undefined });
}

export async function saveRoles(uiLang: CouncilLang) {
  const draft = rolesDraft();
  if (!draft) {
    return;
  }
  try {
    const res = await rpc<RolesPayload>(METHOD.rolesSet, { projectPath: projectPath() || undefined, roles: draft, lang: uiLang });
    setRoles(res);
    setRolesDraft(res.roles);
    setError(null);
  } catch (e) {
    setError(formatUiError(e));
  }
}

export function newRunId(): string {
  const c = globalThis.crypto;
  return (typeof c?.randomUUID === "function" ? c.randomUUID() : `${Date.now().toString(36)}${Math.random().toString(36).slice(2)}`).replace(/[^A-Za-z0-9_-]/gu, "");
}

export async function discuss(uiLang: CouncilLang) {
  const text = prompt().trim();
  const path = projectPath().trim();
  if (!text || !path || activeRunId()) {
    return;
  }
  const runId = newRunId();
  const l = pickLang(uiLang);
  // rounds restored from a saved report have no server-side session yet: send them along as the previous rounds
  const seed: CouncilTurn[] | undefined =
    sessionId() === null && rounds().length > 0
      ? rounds().map((r) => ({ userPrompt: r.prompt, responses: r.run.stages.flatMap((s) => (s.response ? [s.response] : [])) }))
      : undefined;
  const run = emptyRun(runId, "discuss");
  run.projectPath = path;
  run.projectName = projectName();
  setRounds([...rounds(), { runId, prompt: text, run }]);
  setActiveRunId(runId);
  setExec(null);
  setPrompt("");
  setError(null);
  try {
    const res = await rpc<{ sessionId: string }>(METHOD.discuss, {
      runId,
      projectPath: path,
      projectName: projectName() || undefined,
      prompt: text,
      lang: l,
      sessionId: sessionId() ?? undefined,
      turns: seed,
      roles: rolesDraft() ?? undefined,
    });
    setSessionId(res.sessionId);
    writePrefs({ sessionId: res.sessionId });
  } catch (e) {
    setActiveRunId(null);
    setRounds(rounds().filter((r) => r.runId !== runId));
    setPrompt(text);
    setError(formatUiError(e));
  }
}

export async function executePlan(uiLang: CouncilLang) {
  const path = projectPath().trim();
  const last = rounds()[rounds().length - 1];
  if (!path || activeRunId() || !last?.run.plan) {
    return;
  }
  const runId = newRunId();
  const run = emptyRun(runId, "execute");
  run.projectPath = path;
  run.projectName = projectName();
  setExec(run);
  setActiveRunId(runId);
  setError(null);
  try {
    await rpc(METHOD.execute, {
      runId,
      projectPath: path,
      projectName: projectName() || undefined,
      sessionId: sessionId() ?? undefined,
      plan: last.run.plan,
      prompt: last.prompt,
      lang: pickLang(uiLang),
      roles: rolesDraft() ?? undefined,
    });
  } catch (e) {
    setActiveRunId(null);
    setExec(null);
    setError(formatUiError(e));
  }
}

export async function abortRun() {
  const id = activeRunId();
  if (!id) {
    return;
  }
  try {
    await rpc(METHOD.abort, { runId: id });
  } catch (e) {
    setError(formatUiError(e));
  }
}

export async function openHistory(fileName: string): Promise<{ markdown: string; turns: CouncilTurn[]; projectPath: string; project: string } | null> {
  try {
    const res = await rpc<{ markdown: string; data?: { turns?: CouncilTurn[]; projectPath?: string; project?: string } | null }>(METHOD.historyGet, { fileName });
    return { markdown: res.markdown, turns: res.data?.turns ?? [], projectPath: res.data?.projectPath ?? "", project: res.data?.project ?? "" };
  } catch (e) {
    setError(formatUiError(e));
    return null;
  }
}

/** Continue a saved session: its rounds become the previous rounds of a new server-side session. */
export async function resumeHistory(fileName: string, uiLang: CouncilLang) {
  const h = await openHistory(fileName);
  if (!h || h.turns.length === 0 || !h.projectPath) {
    return;
  }
  await chooseProject(h.projectPath, h.project, uiLang);
  newSession();
  setRounds(h.turns.map((t, i) => viewFromTurn(`restored-${i}`, t, h.project, h.projectPath)));
  const last = h.turns[h.turns.length - 1]!;
  const plan = last.responses.filter((r) => r.success && r.content).map((r) => `### ${r.name} (${r.role}):\n${r.content}`).join("\n\n");
  setRounds(rounds().map((r, i, a) => (i === a.length - 1 ? { ...r, run: { ...r.run, plan } } : r)));
  setNotice(h.project);
}
