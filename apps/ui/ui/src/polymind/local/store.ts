// POLYMIND: Local models state + gateway calls (`polymind.local.*`). Module level so downloads keep streaming
// (`polymind.local.progress`) while the user looks at another page.
import { createSignal } from "solid-js";
import type { ApplicationContext } from "../../app/context-types.ts";
import { isGatewayMethodAdvertised } from "../../lib/gateway-methods.ts";
import { gatewayRevision, trackGateway } from "../shell/gateway-revision.ts";
import { activeJobIds, formatEtaUnits, formatNumber, mergeServerJobs } from "./logic.ts";
import { getLocale } from "../../lib/reactive/i18n.ts";
import { localErrorOf, tl } from "./strings.ts";

export type Fit = "gpu" | "offload" | "cpu" | "too_big";
export type Speed = "fast" | "ok" | "slow";
export type UseCaseId = "chat" | "coding" | "vision" | "embedding" | "small" | "uncensored";
export type RuntimeId = "ollama" | "lmstudio";

export type GpuView = { vendor: string; name: string; vramMb: number; freeVramMb: number | null; unified: boolean; driver: string | null; source: string };
export type HardwareView = {
  os: string;
  appleSilicon: boolean;
  cpu: { brand: string; physicalCores: number; logicalCores: number; arch: string; avx2: boolean; avx512: boolean; neon: boolean };
  ram: { totalMb: number; freeMb: number };
  gpus: GpuView[];
  disk: { path: string; freeGb: number; totalGb: number };
};

export type RecModel = {
  id: string;
  name: string;
  family: string;
  quant: string;
  ollamaTag: string;
  lmstudio: string;
  lmstudioExact: boolean;
  sizeGb: number;
  paramsB: number;
  activeB: number | null;
  moe: boolean;
  ctx: number;
  numCtx: number;
  ctxMax: number;
  vision: boolean;
  tools: boolean;
  thinking: boolean;
  embedding: boolean;
  uncensored: boolean;
  license: string;
  /** `license` in Turkish (pm-local recommend.rs); missing on an older server. */
  licenseTr?: string;
  note: string;
  /** `note` in Turkish ("" when there is no note); missing on an older server. */
  noteTr?: string;
  useCases: UseCaseId[];
  quality: number;
  fit: Fit;
  needMb: number;
  weightsMb: number;
  kvMb: number;
  gpuFraction: number;
  estTps: number;
  speed: Speed;
  diskOk: boolean;
  alternatives: { quant: string; ollamaTag: string; sizeGb: number; fit: Fit; needMb: number }[];
  installed: boolean;
};

export type UseCaseSet = { id: UseCaseId; models: string[]; fast: string | null; balanced: string | null; best: string | null };

export type RecommendView = {
  ts: number;
  hardware: HardwareView;
  budget: { gpuMb: number; cpuMb: number; unified: boolean; gpuName: string | null; gpuBwGbs: number };
  ctx: number;
  class: "gpu" | "unified" | "cpu";
  models: RecModel[];
  useCases: UseCaseSet[];
  showUncensored: boolean;
};

export type InstallPlan = { method: "winget" | "brew" | "manual"; command: string | null; url: string; available: boolean; reason: string | null };
export type RuntimeView = {
  id: RuntimeId;
  name: string;
  installed: boolean;
  path: string | null;
  version: string | null;
  running: boolean;
  baseUrl: string;
  modelCount: number;
  cliReady: boolean;
  canStart: boolean;
  startCommand: string | null;
  install: InstallPlan;
  note: string | null;
};

export type InstalledModel = {
  runtime: RuntimeId;
  id: string;
  name: string;
  sizeBytes: number;
  params: string | null;
  quant: string | null;
  family: string | null;
  modifiedAt: string | null;
  kind: "llm" | "embedding" | "vlm";
};

export type JobStatus = "awaiting_approval" | "running" | "done" | "error" | "cancelled" | "denied";
export type JobView = {
  id: string;
  kind: "pull" | "install";
  runtime: RuntimeId;
  model: string | null;
  status: JobStatus;
  phase: string;
  message: string;
  percent: number | null;
  completed: number;
  total: number;
  speedBps: number | null;
  etaSecs: number | null;
  error?: string;
  ts: number;
};

export const METHOD = {
  recommend: "polymind.local.recommend",
  runtimes: "polymind.local.runtimes",
  models: "polymind.local.models",
  install: "polymind.local.install",
  start: "polymind.local.start",
  pull: "polymind.local.pull",
  cancel: "polymind.local.cancel",
  delete: "polymind.local.delete",
  tune: "polymind.local.tune",
  settings: "polymind.local.settings",
  saveCustom: "polymind.providers.saveCustom",
  providers: "polymind.providers.list",
} as const;
export const EVENT = "polymind.local.progress";
/** Settings changed in another window (the uncensored switch): reload. */
export const CHANGED_EVENT = "polymind.local.changed";

let appRef: ApplicationContext | undefined;
let subscribed = false;

export const [data, setData] = createSignal<RecommendView | null>(null);
export const [runtimes, setRuntimes] = createSignal<RuntimeView[] | null>(null);
export const [installed, setInstalled] = createSignal<InstalledModel[] | null>(null);
export const [jobs, setJobs] = createSignal<JobView[]>([]);
export const [loadError, setLoadError] = createSignal<string | null>(null);
export const [loading, setLoading] = createSignal(false);
export const [notice, setNotice] = createSignal<{ tone: "success" | "danger" | "info"; text: string } | null>(null);
/** The approval-requested notice of an install job, removed when that job ends. */
let installNoticeJob: string | null = null;

export function bindApp(app: ApplicationContext) {
  appRef = app;
  trackGateway(app);
  if (!subscribed) {
    subscribed = true;
    app.gateway.subscribeEvents((e) => {
      const ev = e as { event?: string; payload?: unknown };
      if (ev.event === EVENT && ev.payload) {
        onProgress(ev.payload as JobView);
      } else if (ev.event === CHANGED_EVENT && data() !== null) {
        clearTimeout(reloadTimer);
        reloadTimer = setTimeout(() => void load(true), 300);
      }
    });
  }
}

export function advertised(method: string): boolean {
  gatewayRevision(); // re-evaluate when the gateway `hello` arrives
  return appRef ? isGatewayMethodAdvertised(appRef.gateway.snapshot, method) === true : false;
}

/** The `hello` frame arrived, so `advertised()` is a real answer (before it, "not available" would only flash). */
export function helloKnown(method: string): boolean {
  gatewayRevision();
  return appRef ? isGatewayMethodAdvertised(appRef.gateway.snapshot, method) !== null : false;
}

/** Connected to the gateway right now (actions are disabled while offline). */
export function online(): boolean {
  gatewayRevision();
  return appRef?.gateway.snapshot.phase === "connected" && Boolean(appRef.gateway.snapshot.client);
}

function call<T>(method: string, params: unknown = {}): Promise<T> {
  const client = appRef?.gateway.snapshot.client;
  if (!client) {
    return Promise.reject(new Error("not connected"));
  }
  return client.request<T>(method, params);
}

type Notice = { tone: "success" | "danger" | "info"; text: string };

export function say(tone: Notice["tone"], text: string) {
  const mine: Notice = { tone, text };
  setNotice(mine);
  if (tone === "success") {
    // Compare the notice itself: a second identical notice keeps its own full 4 s.
    setTimeout(() => setNotice((n) => (n === mine ? null : n)), 4000);
  }
}

export function fail(e: unknown) {
  say("danger", localErrorOf(e));
}

const TERMINAL: JobStatus[] = ["done", "error", "cancelled", "denied"];
let reloadTimer: ReturnType<typeof setTimeout> | undefined;
/** Finished jobs stay visible for a while (so the result is readable), then disappear. */
const FINISHED_MS = 12_000;
/** Jobs that reached a final state here. A late or replayed "running" event for one of them is ignored. */
const finishedIds = new Set<string>();

function rememberFinished(id: string) {
  finishedIds.add(id);
  if (finishedIds.size > 200) {
    const oldest = finishedIds.values().next().value;
    if (oldest !== undefined) {
      finishedIds.delete(oldest);
    }
  }
}

function onProgress(p: JobView) {
  const terminal = TERMINAL.includes(p.status);
  if (!terminal && finishedIds.has(p.id)) {
    return;
  }
  if (terminal) {
    rememberFinished(p.id);
  }
  setJobs((list) => {
    const i = list.findIndex((j) => j.id === p.id);
    if (i === -1) {
      return [...list, p];
    }
    const next = list.slice();
    next[i] = { ...next[i], ...p };
    return next;
  });
  if (terminal && p.id === installNoticeJob) {
    installNoticeJob = null;
    setNotice((n) => (n?.tone === "info" ? null : n));
  }
  if (terminal) {
    clearTimeout(reloadTimer);
    reloadTimer = setTimeout(() => void load(true), 400);
    if (p.status === "done" || p.status === "cancelled") {
      setTimeout(() => setJobs((l) => l.filter((j) => j.id !== p.id || !TERMINAL.includes(j.status))), FINISHED_MS);
    }
  }
}

export function dismissJob(id: string) {
  setJobs((l) => l.filter((j) => j.id !== id));
}

let loadGen = 0;

export async function load(quiet = false, refresh = false) {
  // Only the newest load may publish: a slow earlier reply must not overwrite a newer one.
  const gen = ++loadGen;
  const activeBefore = activeJobIds(jobs());
  if (!quiet) {
    setLoading(true);
  }
  try {
    setLoadError(null);
    const [rec, rt, models] = await Promise.all([
      call<RecommendView>(METHOD.recommend, refresh ? { refresh: true } : {}),
      call<{ runtimes: RuntimeView[]; jobs: JobView[] }>(METHOD.runtimes),
      call<{ models: InstalledModel[]; jobs: JobView[] }>(METHOD.models),
    ]);
    if (gen !== loadGen) {
      return;
    }
    setData(rec);
    setRuntimes(rt.runtimes);
    setInstalled(models.models);
    // One update: drop jobs whose final progress event was lost (reconnect, sleep), which would otherwise spin
    // forever, and add jobs that were started before this page opened.
    setJobs((list) => mergeServerJobs(list, activeBefore, rt.jobs ?? [], finishedIds));
  } catch (e) {
    // A quiet reload that replaced the first visible load must still explain an empty page.
    if (gen === loadGen && (!quiet || data() === null)) {
      setLoadError(localErrorOf(e));
    }
  } finally {
    if (gen === loadGen) {
      setLoading(false);
    }
  }
}

export async function installRuntime(runtime: RuntimeId) {
  const r = await call<{ id: string; command: string; approvalId: string }>(METHOD.install, { runtime });
  installNoticeJob = r.id;
  say("info", tl("rtApprovalAsked", { name: runtime === "ollama" ? "Ollama" : "LM Studio", cmd: r.command }));
  return r;
}

export async function startRuntime(runtime: RuntimeId) {
  await call(METHOD.start, { runtime });
  await load(true);
}

export async function pullModel(runtime: RuntimeId, model: string) {
  await call(METHOD.pull, { runtime, model });
}

export async function cancelJob(id: string) {
  await call(METHOD.cancel, { id });
}

export async function deleteModel(runtime: RuntimeId, model: string) {
  await call(METHOD.delete, { runtime, model });
  await load(true);
}

export async function tuneModel(model: string, numCtx: number) {
  const r = await call<{ name: string }>(METHOD.tune, { model, numCtx });
  await load(true);
  return r.name;
}

export async function setShowUncensored(value: boolean) {
  await call(METHOD.settings, { showUncensored: value });
  await load(true);
}

/** The providers the gateway knows (to warn before a custom server replaces one with the same id). */
export async function providerList(): Promise<{ id: string; builtin?: boolean }[]> {
  const r = await call<{ providers?: { id: string; builtin?: boolean }[] }>(METHOD.providers);
  return r.providers ?? [];
}

/** `isNew`: the form did not find a server with this id, so the server must refuse one saved meanwhile (provider_exists)
 * instead of replacing it without the confirmation the form asks for. */
export async function saveCustomEndpoint(input: { id: string; displayName: string; baseUrl: string; apiKey: string; models: string[] }, isNew = false) {
  // A server the user runs (this machine or another one on the network) is local, never a paid cloud provider: the
  // gateway would otherwise class every non-loopback address as paid.
  await call(METHOD.saveCustom, { ...input, apiKey: input.apiKey || undefined, tier: "local", ...(isNew ? { isNew: true } : {}) });
}

// ----------------------------------------------------------------- formatting

/** A number in the UI language (Turkish uses a decimal comma), at most `digits` decimals. */
export function num(v: number, digits = 1): string {
  return formatNumber(v, getLocale() === "tr" ? "tr-TR" : "en-US", digits);
}

export function gb(mb: number): string {
  const v = mb / 1024;
  return v >= 10 ? num(Math.round(v), 0) : num(v, 1);
}

export function formatBytes(n: number): string {
  if (n >= 1e9) {
    return `${num(n / 1e9, n >= 1e10 ? 0 : 1)} GB`;
  }
  if (n >= 1e6) {
    return `${num(Math.round(n / 1e6), 0)} MB`;
  }
  return `${num(Math.round(n / 1e3), 0)} KB`;
}

export function formatEta(secs: number): string {
  return formatEtaUnits(secs, { h: tl("unitH"), m: tl("unitM"), s: tl("unitS") });
}

export function formatCtx(n: number): string {
  return n >= 1024 ? `${Math.round(n / 1024)}K` : String(n);
}
