// POLYMIND: Council page state. Module level on purpose: a deliberation keeps running (and keeps streaming
// events) while the user looks at another page, and the page picks the state up again when it is reopened.
import { createSignal, flush } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { formatUiError } from "../../lib/format-error.ts";
import { councilErrorText } from "./errors.ts";
import { tc } from "./strings.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import {
  dedupeByFolder,
  canonicalFolder,
  folderKey,
  historyTitleFromTurns,
  hideInternalFolders,
  replaceUnusableMembers,
  roleKeyFromTitle,
  sameFolder,
  versionIsError,
} from "./logic.ts";
import {
  closeRun,
  emptyRun,
  parseApprovalEvent,
  pendingApprovalsOfRun,
  withRestoredPlan,
  reduceCouncilEvent,
  stageStatusOf,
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
  historyResume: "polymind.council.history.resume",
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
/** Roles that were swapped for a usable member when the draft was loaded (shown as a note under the roles). */
export const [roleSwaps, setRoleSwaps] = createSignal<{ role: string; from: string; to: string }[]>([]);
/** Titles of saved sessions that older servers did not send (read from the saved report, newest first). */
export const [historyTitles, setHistoryTitles] = createSignal<Record<string, string>>({});
/** Bumped whenever the page should scroll to the rounds (new question, loaded session). */
export const [scrollTick, setScrollTick] = createSignal(0);
export const [loaded, setLoaded] = createSignal(false);

let appRef: ApplicationContext | null = null;
let subscribed = false;
let bootstrapping: Promise<void> | null = null;
/** Connection the state was last fully loaded on (a new one means a reconnect: events may have been missed). */
let bootstrappedClient: unknown = null;
/** Connection the running load started on. */
let bootstrappingClient: unknown = null;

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
    throw new Error(tc("notConnected"));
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
    const payload = event.payload as { runId?: string; kind?: string; projectPath?: string | null } | undefined;
    if (!payload?.runId) {
      // Another window pinned a model or saved roles. Unsaved role edits in this window stay.
      if (payload?.kind === "agentsChanged") {
        void loadAgentsQuiet();
      } else if (payload?.kind === "rolesChanged" && rolesLang && (!payload.projectPath || sameFolder(payload.projectPath, projectPath()))) {
        void loadRoles(rolesLang, undefined, true).catch(() => undefined);
      }
      return;
    }
    updateRun(payload.runId, (r) => reduceCouncilEvent(r, payload));
    if (payload.kind === "finished") {
      if (payload.runId === activeRunId()) {
        setActiveRunId(null);
        void refreshHistory();
      }
      clearRunBanners();
      // a discussion adopted after a reload has no question on screen: read it back from the saved session
      if (rounds().some((r) => r.runId === payload.runId && !r.prompt)) {
        void refillPrompts();
      }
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
    if (id) {
      // resolved anywhere (approvals inbox, another window): drop the card from whichever run shows it
      dropApprovalCard(id);
    }
  }
}

/** "Already active" / "still running" banners belong to a run: once no run is going they only confuse. */
function clearRunBanners() {
  if (startProblem()?.kind === "busy") {
    setStartProblem(null);
  }
  if (adoptedNotice) {
    adoptedNotice = false;
    setNotice(null);
  }
}

/** Fill in the questions of rounds shown without one (adopted while running) from the saved session. */
async function refillPrompts() {
  const sid = sessionId();
  if (!sid) {
    return;
  }
  try {
    const s = await rpc<{ sessionId: string; turns: CouncilTurn[] }>(METHOD.sessionGet, { sessionId: sid });
    if (s.sessionId !== sessionId()) {
      return;
    }
    const rs = rounds();
    if (rs.length === 0 || rs.length !== s.turns.length) {
      return;
    }
    setRounds(rs.map((r, i) => (r.prompt ? r : { ...r, prompt: s.turns[i]?.userPrompt ?? "" })));
  } catch {
    // the question stays empty; the answers are still shown
  }
}

function dropApprovalCard(id: string) {
  for (const r of rounds()) {
    if (r.run.approvals.some((x) => x.id === id)) {
      updateRun(r.runId, (run) => ({ ...run, approvals: run.approvals.filter((x) => x.id !== id) }));
    }
  }
  const e = exec();
  if (e && e.approvals.some((x) => x.id === id)) {
    updateRun(e.runId, (run) => ({ ...run, approvals: run.approvals.filter((x) => x.id !== id) }));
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
    role: roleKeyFromTitle(r.role) ?? r.role,
    roleTitle: r.role,
    agentId: r.agentId,
    agentName: r.name,
    message: "",
    status: stageStatusOf(r),
    response: r,
  }));
  const run = emptyRun(runId, "discuss");
  run.projectName = projectName_;
  run.projectPath = projectPath_;
  run.stages = stages;
  run.finished = { success: stages.some((s) => s.status === "done"), message: "" };
  run.summary = undefined;
  return { runId, prompt: turn.userPrompt, run };
}

export function brokenAgentIds(): Set<string> {
  return new Set(
    (agents() ?? [])
      .filter((a) => a.installed && (a.broken === true || a.usable === false || versionIsError(a.version)))
      .map((a) => a.id),
  );
}

let rolesGeneration = 0;
/** Language of the last roles request, for a reload that no screen asked for. */
let rolesLang: CouncilLang | null = null;

async function loadRoles(uiLang: CouncilLang, path?: string, keepEditedDraft = false) {
  const generation = (rolesGeneration += 1);
  rolesLang = uiLang;
  // `path` is passed by chooseProject: a signal just written still reads the old value until the batch flushes
  const asked = path ?? projectPath();
  const before = roles();
  const draftBefore = rolesDraft();
  const res = await rpc<RolesPayload>(METHOD.rolesGet, { projectPath: asked || undefined, lang: uiLang });
  if (generation !== rolesGeneration || (path === undefined && asked !== projectPath())) {
    return; // a newer project choice is already loading: never show the roles of the previous one
  }
  setRoles(res);
  // a reconnect reloads the roles: unsaved edits of the same project stay
  if (keepEditedDraft && before && draftBefore && rolesDraft() === draftBefore && JSON.stringify(before.roles) !== JSON.stringify(draftBefore)) {
    return;
  }
  applyRoleDraft(res.roles);
}

/** Show the roles as the draft, with members that cannot run (not installed, broken, no key) swapped for usable ones. */
export function applyRoleDraft(roles: RoleConfig) {
  const fixed = replaceUnusableMembers(roles, members(), brokenAgentIds());
  setRolesDraft(fixed.draft);
  setRoleSwaps(fixed.replaced);
}

export async function refreshHistory() {
  try {
    const res = await rpc<{ entries: HistoryEntry[] }>(METHOD.historyList, {});
    setHistory(res.entries);
  } catch {
    // history is optional
  }
}

let scanGeneration = 0;

export async function runScan(dir?: string) {
  const generation = (scanGeneration += 1);
  setScanning(true);
  try {
    const target = (dir ?? sourceDir()).trim();
    const res = await rpc<ScanPayload>(METHOD.scan, target ? { sourceDir: target } : {});
    if (generation !== scanGeneration) {
      return; // a newer scan (Enter pressed again, another folder) is running: its answer wins, not this older one
    }
    // the same folder can come back twice (/var and /private/var on macOS): list it once
    const seen = new Set<string>();
    const projects = hideInternalFolders(dedupeByFolder(res.projects, seen));
    setScan({ ...res, projects, registered: dedupeByFolder(res.registered, seen) });
    setSourceDir(res.sourceDir);
    writePrefs({ sourceDir: res.sourceDir });
    setError(null);
  } catch (e) {
    if (generation === scanGeneration) {
      setError(councilErrorText(e));
    }
  } finally {
    if (generation === scanGeneration) {
      setScanning(false);
    }
  }
}

export async function loadAgents() {
  setAgentsLoading(true);
  try {
    const res = await rpc<{ agents: AgentAvailability[] }>(METHOD.agents, {});
    setAgents(res.agents);
  } catch (e) {
    setError(councilErrorText(e));
  } finally {
    setAgentsLoading(false);
  }
}

async function loadAgentsQuiet() {
  try {
    const res = await rpc<{ agents: AgentAvailability[] }>(METHOD.agents, {});
    setAgents(res.agents);
  } catch {
    // the agents list is a refinement (it finds broken installs); the page works without it
  }
}

export async function savePin(agentId: string, model: string) {
  try {
    await rpc(METHOD.pin, { agentId, model });
    await loadAgents();
  } catch (e) {
    setError(councilErrorText(e));
  }
}

type RunSummary = { runId: string; mode: "discuss" | "execute"; running: boolean; projectPath: string; sessionId: string };

async function loadRunView(r: RunSummary): Promise<RunView> {
  const got = await rpc<{ events: Record<string, unknown>[] }>(METHOD.runGet, { runId: r.runId });
  let view = emptyRun(r.runId, r.mode);
  for (const ev of got.events) {
    view = reduceCouncilEvent(view, ev);
  }
  return view;
}

function showRun(r: RunSummary, view: RunView) {
  if (r.mode === "execute") {
    setExec(view);
  } else if (r.running) {
    setSessionId(r.sessionId);
    // the run's events do not carry the question: keep the one this page already shows (reconnect, remount)
    const rs = rounds();
    const i = rs.findIndex((x) => x.runId === r.runId);
    if (i >= 0) {
      const next = rs.slice();
      next[i] = { ...rs[i]!, run: view };
      setRounds(next);
    } else {
      setRounds([...rs, { runId: r.runId, prompt: "", run: view }]);
    }
  }
  if (r.running) {
    setActiveRunId(r.runId);
    void restorePendingApprovals(r.runId);
  }
}

/**
 * Bring back the approval cards a running run asked for before this page was loaded (reload, another window): the
 * run's events do not carry them, and without a card the run waits until its approval times out.
 */
async function restorePendingApprovals(runId: string) {
  let pending: ReturnType<typeof pendingApprovalsOfRun>;
  try {
    pending = pendingApprovalsOfRun(await rpc<unknown>("exec.approval.list", {}), runId);
  } catch {
    return; // new cards still arrive as live events
  }
  if (pending.length > 0) {
    updateRun(runId, (run) => ({ ...run, approvals: [...run.approvals, ...pending.filter((p) => !run.approvals.some((x) => x.id === p.id))] }));
  }
}

/**
 * A run of this project is still going on the server (page reloaded, or started elsewhere): show it so it can be
 * stopped. `path` is passed by callers that just chose the project (a signal just written still reads the old value).
 */
async function adoptRunningRun(path?: string): Promise<RunSummary["mode"] | null> {
  const folder = path ?? projectPath();
  try {
    const list = await rpc<{ runs: RunSummary[] }>(METHOD.runs, { projectPath: folder || undefined });
    const live = list.runs.find((r) => r.running && sameFolder(r.projectPath, folder));
    if (!live || (path !== undefined && folderKey(path) !== folderKey(projectPath()))) {
      return null;
    }
    showRun(live, await loadRunView(live));
    return live.mode;
  } catch {
    return null;
  }
}

/** The "still running" notice was set by adopting a run (cleared again when no run is going). */
let adoptedNotice = false;

async function restoreRuns() {
  const prefs = readPrefs();
  const sid = prefs.sessionId;
  // the session shown after this step (a signal just written still reads the old value)
  let shownSession = sessionId();
  if (sid && rounds().length === 0) {
    try {
      const s = await rpc<{ sessionId: string; projectName: string; projectPath: string; turns: CouncilTurn[]; plan?: string | null; ready?: boolean }>(
        METHOD.sessionGet,
        { sessionId: sid },
      );
      if (sameFolder(s.projectPath, projectPath()) || !projectPath()) {
        setSessionId(s.sessionId);
        shownSession = s.sessionId;
        setRounds(withRestoredPlan(s.turns.map((t, i) => viewFromTurn(`restored-${i}`, t, s.projectName, s.projectPath)), s.plan, s.ready));
      }
    } catch {
      writePrefs({ sessionId: undefined });
    }
  }
  // the run this page followed before the reload or reconnect (read before showRun marks a newer one as active)
  const followed = activeRunId();
  try {
    const list = await rpc<{ runs: RunSummary[] }>(METHOD.runs, { projectPath: projectPath() || undefined });
    const mine = list.runs.filter((r) => sameFolder(r.projectPath, projectPath()));
    const live = mine.find((r) => r.running);
    // the last execution only belongs here when it ran the plan of the session on screen: a new discussion must not
    // show the result of an older, unrelated one
    const latestExec = mine.find((r) => r.mode === "execute" && Boolean(shownSession) && r.sessionId === shownSession);
    for (const r of [live, latestExec && latestExec !== live ? latestExec : undefined]) {
      if (!r) {
        continue;
      }
      showRun(r, await loadRunView(r));
    }
    // writes are batched: make the run marked active above visible to the check below
    flush();
    // the run this page followed ended while the connection was down: its "finished" event was missed
    if (followed && !list.runs.some((r) => r.runId === followed && r.running)) {
      const known = list.runs.find((r) => r.runId === followed);
      const mode = known?.mode ?? (exec()?.runId === followed ? "execute" : "discuss");
      let view: RunView | null = null;
      try {
        view = await loadRunView({ runId: followed, mode, running: false, projectPath: projectPath(), sessionId: sessionId() ?? "" });
      } catch {
        // the server no longer knows the run: what was shown stays, closed below
      }
      // one write (reads right after a write may still see the old value); never leave stages "working" for a run
      // the server no longer runs
      updateRun(followed, (shown) => closeRun(view ?? shown));
      if (activeRunId() === followed) {
        setActiveRunId(null);
        void refreshHistory();
      }
    }
  } catch {
    // nothing to restore
  }
}

export type StartProblem = {
  kind: "busy" | "roles";
  text: string;
  runId?: string;
  action?: "discuss" | "execute";
  suggested?: RoleConfig;
  /** The plan an execute start was refused for: a run shown since (adopted) must not make "Replace" lose it. */
  plan?: { plan: string; prompt: string };
};
/** A start that the server refused in a way the user can resolve with a button (stop/replace, use suggested roles). */
export const [startProblem, setStartProblem] = createSignal<StartProblem | null>(null);

type ErrDetails = { code?: string; runId?: string; roles?: { roleTitle?: string; memberName?: string; reason?: string }[]; suggestedRoles?: RoleConfig };

async function handleStartError(e: unknown, action: "discuss" | "execute", plan?: StartProblem["plan"]): Promise<void> {
  const d = ((e as { details?: ErrDetails } | null)?.details ?? {}) as ErrDetails;
  const msg = councilErrorText(e);
  if (d.code === "COUNCIL_BUSY" || /already active/iu.test(formatUiError(e))) {
    const adopted = await adoptRunningRun();
    setError(null);
    adoptedNotice = adopted !== null;
    setNotice(adopted === "execute" ? tc("noticeAdoptedExec") : adopted ? tc("noticeAdopted") : null);
    setStartProblem({ kind: "busy", text: tc("errBusy"), runId: d.runId, action, plan });
    return;
  }
  if (d.code === "COUNCIL_ROLES_UNAVAILABLE") {
    const lines = (d.roles ?? []).map((r) => `${r.roleTitle ?? ""}: ${r.memberName ?? ""}${r.reason ? ` (${r.reason})` : ""}`).join("; ");
    setError(null);
    setStartProblem({ kind: "roles", text: `${tc("errRolesUnavailable")} ${lines}`, suggested: d.suggestedRoles, action, plan });
    return;
  }
  setError(msg);
}

/** "Replace": stop the other run and start this one again. */
export async function retryWithTakeover(uiLang: CouncilLang) {
  const p = startProblem();
  setStartProblem(null);
  setActiveRunId(null);
  setNotice(null);
  // writes are batched: without this, the start below still reads the adopted run as active and does nothing
  flush();
  if (p?.action === "execute") {
    await executePlan(uiLang, { takeover: true, plan: p.plan });
  } else {
    await discuss(uiLang, { takeover: true });
  }
}

/** "Stop it": abort the run that holds the project. */
export async function stopBusyRun() {
  const p = startProblem();
  try {
    await rpc(METHOD.abort, { runId: p?.runId ?? activeRunId() ?? "", projectPath: projectPath() || undefined });
    setStartProblem(null);
    setActiveRunId(null);
  } catch (e) {
    setError(councilErrorText(e));
  }
}

export function useSuggestedRoles() {
  const p = startProblem();
  if (p?.suggested) {
    applyRoleDraft(p.suggested);
  }
  setStartProblem(null);
}

export function bootstrap(app: ApplicationContext, uiLang: CouncilLang): Promise<void> {
  appRef = app;
  ensureSubscribed(app);
  const client = app.gateway.snapshot.client;
  if (bootstrapping) {
    // the connection was replaced while loading: load again on the new one once the current load is done (events
    // sent between the two connections were missed)
    return client && client !== bootstrappingClient ? bootstrapping.then(() => bootstrap(app, uiLang)) : bootstrapping;
  }
  if (client && client === bootstrappedClient) {
    // the page was opened again on the same connection: events kept flowing into the store, so the state is current
    // (a full reload here would replace unsaved role edits and the roles of a loaded session)
    void refreshHistory();
    return Promise.resolve();
  }
  const reconnect = bootstrappedClient !== null;
  bootstrappingClient = client;
  bootstrapping = (async () => {
    // each source loads on its own: one failing never hides the others (or their errors)
    let firstError: string | null = null;
    try {
      const [m] = await Promise.all([
        rpc<MembersPayload>(METHOD.members, {}).catch((e: unknown) => {
          firstError ??= councilErrorText(e);
          return null;
        }),
        loadAgentsQuiet(),
        refreshHistory(),
      ]);
      if (m) {
        setMembers(m);
      }
      try {
        await loadRoles(uiLang, undefined, reconnect);
      } catch (e) {
        firstError ??= councilErrorText(e);
      }
      await runScan();
      firstError ??= error();
      await restoreRuns();
      setError(firstError);
      if (client && firstError === null) {
        bootstrappedClient = client;
      }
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

export async function chooseProject(rawPath: string, name: string, uiLang: CouncilLang) {
  // one spelling per folder, so roles saved for it are found again whichever list entry is picked
  const path = canonicalFolder(rawPath);
  if (folderKey(path) === folderKey(projectPath())) {
    return;
  }
  if (activeRunId()) {
    // switching would clear the rounds of the run that is still going (it could then not be followed or stopped)
    setError(tc("projectBusy"));
    return;
  }
  setProjectPathSignal(path);
  setProjectName(name);
  writePrefs({ projectPath: path, projectName: name, sessionId: undefined });
  newSession();
  // an emptied folder field loads the default roles: the previous project's roles must not stay on screen
  try {
    await loadRoles(uiLang, path);
  } catch (e) {
    setError(councilErrorText(e));
  }
  // a run already going for this project (another window, left over): show it, with its approval cards
  if (path && !activeRunId()) {
    const adopted = await adoptRunningRun(path);
    if (adopted) {
      adoptedNotice = true;
      setNotice(adopted === "execute" ? tc("noticeAdoptedExec") : tc("noticeAdopted"));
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

export const [savingRoles, setSavingRoles] = createSignal(false);

export async function saveRoles(uiLang: CouncilLang) {
  const draft = rolesDraft();
  if (!draft || savingRoles()) {
    return;
  }
  const path = projectPath();
  const generation = rolesGeneration;
  setSavingRoles(true);
  try {
    const res = await rpc<RolesPayload>(METHOD.rolesSet, { projectPath: path || undefined, roles: draft, lang: uiLang });
    if (generation !== rolesGeneration || path !== projectPath()) {
      return; // another project was chosen meanwhile: the saved roles are not the ones on screen now
    }
    setRoles(res);
    // edits made while the save was on its way stay
    if (rolesDraft() === draft) {
      setRolesDraft(res.roles);
      setRoleSwaps([]);
    }
    setError(null);
  } catch (e) {
    setError(councilErrorText(e));
  } finally {
    setSavingRoles(false);
  }
}


export function newRunId(): string {
  const c = globalThis.crypto;
  return (typeof c?.randomUUID === "function" ? c.randomUUID() : `${Date.now().toString(36)}${Math.random().toString(36).slice(2)}`).replace(/[^A-Za-z0-9_-]/gu, "");
}

/**
 * A start (discussion or execution) is on its way. A plain variable, not a signal: signal writes are batched, so a
 * second click in the same tick would still read the old value and start a second run.
 */
let starting = false;
/** When the last run was started (ms): a Stop click right after a start is the second click of a double click. */
let startedAtMs = 0;
const DOUBLE_CLICK_MS = 600;
/** A Stop asked for while the start was still on its way: sent once the server knows the run. */
let abortWhenStarted: string | null = null;

function beginStart(): boolean {
  if (starting) {
    return false;
  }
  starting = true;
  startedAtMs = Date.now();
  abortWhenStarted = null;
  return true;
}

async function endStart(runId: string, ok: boolean) {
  starting = false;
  const abort = abortWhenStarted === runId;
  abortWhenStarted = null;
  if (ok && abort && activeRunId() === runId) {
    await abortRun();
  }
}

export async function discuss(uiLang: CouncilLang, opts: { takeover?: boolean } = {}) {
  const text = prompt().trim();
  const path = projectPath().trim();
  if (!text || !path || activeRunId() || !beginStart()) {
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
  setNotice(null);
  setStartProblem(null);
  setScrollTick(scrollTick() + 1);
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
      ...(opts.takeover ? { takeover: true } : {}),
    });
    setSessionId(res.sessionId);
    writePrefs({ sessionId: res.sessionId });
    await endStart(runId, true);
  } catch (e) {
    void endStart(runId, false);
    setActiveRunId(null);
    setRounds(rounds().filter((r) => r.runId !== runId));
    setPrompt(text);
    await handleStartError(e, "discuss");
  }
}

export async function executePlan(uiLang: CouncilLang, opts: { takeover?: boolean; plan?: StartProblem["plan"] } = {}) {
  const path = projectPath().trim();
  const lastRound = rounds()[rounds().length - 1];
  const last = opts.plan ?? (lastRound?.run.plan ? { plan: lastRound.run.plan, prompt: lastRound.prompt } : undefined);
  if (!path || activeRunId() || !last?.plan || !beginStart()) {
    return;
  }
  const runId = newRunId();
  const prevExec = exec();
  const run = emptyRun(runId, "execute");
  run.projectPath = path;
  run.projectName = projectName();
  setExec(run);
  setActiveRunId(runId);
  setError(null);
  setNotice(null);
  setStartProblem(null);
  setScrollTick(scrollTick() + 1);
  try {
    await rpc(METHOD.execute, {
      runId,
      projectPath: path,
      projectName: projectName() || undefined,
      sessionId: sessionId() ?? undefined,
      plan: last.plan,
      prompt: last.prompt,
      lang: pickLang(uiLang),
      roles: rolesDraft() ?? undefined,
      ...(opts.takeover ? { takeover: true } : {}),
    });
    await endStart(runId, true);
  } catch (e) {
    void endStart(runId, false);
    // only undo what this start did: a refused start must not clear a run shown since (busy: the adopted one)
    if (activeRunId() === runId) {
      setActiveRunId(null);
    }
    if (exec()?.runId === runId) {
      setExec(prevExec); // the previous execution's result stays readable after a refused start
    }
    await handleStartError(e, "execute", last);
  }
}

/** Allow once / Deny for an approval card of the run (same method the approvals inbox uses). */
export async function resolveApproval(id: string, decision: "allow-once" | "deny") {
  try {
    await rpc("approval.resolve", { id, kind: "exec", decision });
    dropApprovalCard(id);
  } catch (err) {
    setError(councilErrorText(err));
  }
}

/** The server no longer runs `id` and its "finished" event was missed: close it here so nothing stays on "Working". */
function closeMissedRun(id: string) {
  if (activeRunId() !== id) {
    return;
  }
  updateRun(id, closeRun);
  setActiveRunId(null);
  void refreshHistory();
}

/** Run whose stop request is on its way (a second click on Stop sends nothing more). */
export const [stopping, setStopping] = createSignal<string | null>(null);

export async function abortRun() {
  const id = activeRunId();
  if (!id || stopping() === id || stoppingId === id) {
    return;
  }
  if (starting) {
    // the Stop button took the place of the start button: a click right after the start is the second click of a
    // double click, not a stop; a later one waits until the server knows the run (else it answers "unknown run")
    if (Date.now() - startedAtMs >= DOUBLE_CLICK_MS) {
      abortWhenStarted = id;
    }
    return;
  }
  stoppingId = id;
  setStopping(id);
  try {
    const res = await rpc<{ aborted?: boolean }>(METHOD.abort, { runId: id });
    if (res?.aborted === false) {
      closeMissedRun(id);
    }
  } catch (e) {
    // "unknown run": the server forgot it (restarted). Anything else: say why the stop failed.
    let gone = false;
    try {
      const list = await rpc<{ runs: RunSummary[] }>(METHOD.runs, {});
      gone = !list.runs.some((r) => r.runId === id && r.running);
    } catch {
      // cannot tell: keep showing the run
    }
    if (gone) {
      closeMissedRun(id);
    } else {
      setError(councilErrorText(e));
    }
  } finally {
    stoppingId = null;
    if (stopping() === id) {
      setStopping(null);
    }
  }
}

/** Plain twin of `stopping` for the same-tick check (signal writes are batched). */
let stoppingId: string | null = null;

export async function openHistory(fileName: string): Promise<{ markdown: string; turns: CouncilTurn[]; projectPath: string; project: string } | null> {
  try {
    const res = await rpc<{ markdown: string; data?: { turns?: CouncilTurn[]; projectPath?: string; project?: string } | null }>(METHOD.historyGet, { fileName });
    return { markdown: res.markdown, turns: res.data?.turns ?? [], projectPath: res.data?.projectPath ?? "", project: res.data?.project ?? "" };
  } catch (e) {
    setError(councilErrorText(e));
    return null;
  }
}

/** Older servers list sessions without a title: read the first task of the newest few reports once. */
export async function loadHistoryTitles(entries: HistoryEntry[], limit = 12) {
  const todo = entries.filter((h) => !h.title && historyTitles()[h.fileName] === undefined).slice(0, limit);
  for (const h of todo) {
    try {
      const res = await rpc<{ data?: { turns?: CouncilTurn[] } | null }>(METHOD.historyGet, { fileName: h.fileName });
      setHistoryTitles({ ...historyTitles(), [h.fileName]: historyTitleFromTurns(res.data?.turns) });
    } catch {
      setHistoryTitles({ ...historyTitles(), [h.fileName]: "" });
    }
  }
}

let resuming = false;

/** Continue a saved session: the server rebuilds the session (rounds, plan, roles) and returns its id. */
export async function resumeHistory(fileName: string, uiLang: CouncilLang) {
  if (activeRunId()) {
    setError(tc("historyBusy"));
    return;
  }
  if (resuming) {
    return; // a double click must not build two server sessions
  }
  type Resumed = {
    sessionId: string;
    project: string;
    projectPath: string;
    projectExists?: boolean;
    turns: CouncilTurn[];
    plan?: string;
    ready?: boolean;
    roles?: RolesPayload;
  };
  let res: Resumed;
  resuming = true;
  try {
    res = await rpc<Resumed>(METHOD.historyResume, { fileName });
  } catch (e) {
    const d = (e as { details?: { code?: string } } | null)?.details;
    setError(d?.code === "COUNCIL_HISTORY_EMPTY" ? tc("historyNoData") : councilErrorText(e));
    return;
  } finally {
    resuming = false;
  }
  if (activeRunId()) {
    // a run started while the session was being rebuilt: switching now would hide it
    setError(tc("historyBusy"));
    return;
  }
  await chooseProject(res.projectPath, res.project, uiLang);
  flush();
  if (activeRunId()) {
    // choosing the project showed a run that is still going there: keep it on screen (its notice says so)
    return;
  }
  newSession();
  setSessionId(res.sessionId);
  writePrefs({ sessionId: res.sessionId });
  // one write: reads right after a write still see the old value (writes are batched)
  setRounds(
    res.turns.map((t, i) => {
      const round = viewFromTurn(`restored-${i}`, t, res.project, res.projectPath);
      return i === res.turns.length - 1
        ? { ...round, run: { ...round.run, plan: res.ready ? (res.plan ?? "") : "", planReady: Boolean(res.ready) } }
        : round;
    }),
  );
  if (res.roles?.roles) {
    setRoles(res.roles);
    applyRoleDraft(res.roles.roles);
  }
  setError(null);
  setNotice(
    res.projectExists === false
      ? `${tc("noticeResumed", { n: res.turns.length, project: res.project })} ${tc("noticeNoFolder")}`
      : tc("noticeResumed", { n: res.turns.length, project: res.project }),
  );
  setScrollTick(scrollTick() + 1);
}
