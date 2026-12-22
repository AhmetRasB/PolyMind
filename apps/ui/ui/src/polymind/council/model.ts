// POLYMIND: Council wire types, gateway calls and the event reducer (plain data, no Solid).
import { isCancelledText, looksLikeFailure } from "./errors.ts";

export type CouncilLang = "en" | "tr";

export type AgentResponse = {
  agentId: string;
  name: string;
  role: string;
  success: boolean;
  content: string;
  executionTimeSecs: number;
  error?: string | null;
  isLimited: boolean;
  /** Newer servers state the outcome explicitly ("failed" | "cancelled" | "limited" | "completed"). */
  status?: string;
};

export type CouncilTurn = { userPrompt: string; responses: AgentResponse[] };

export type RoleConfig = {
  analyst: string;
  coder: string;
  reviewer: string;
  security: string;
  tester: string;
  activeSteps: string[];
};

export const ROLE_KEYS = ["analyst", "coder", "reviewer", "security", "tester"] as const;
export type RoleKey = (typeof ROLE_KEYS)[number];

export type RoleRow = {
  step: number;
  role: RoleKey;
  roleTitle: string;
  roleIcon: string;
  description: string;
  memberId: string;
  memberName: string;
  provider: string;
  active: boolean;
};

export type RolesPayload = {
  roles: RoleConfig;
  table: RoleRow[];
  scope: "project" | "default" | "builtin" | "saved";
  unavailable?: { role: string; member: string; reason: string }[];
};

export type CliMember = {
  id: string;
  name: string;
  provider: string;
  icon: string;
  installed: boolean;
  modelPin?: string | null;
  /** Newer servers: false when installed but not working (`reason` says why). */
  usable?: boolean;
  reason?: string | null;
};
export type ModelMember = {
  id: string;
  name: string;
  provider: string;
  providerName?: string;
  available: boolean;
  local?: boolean;
  free?: boolean;
};
export type AliasMember = { id: string; name: string };
export type MembersPayload = { cli: CliMember[]; models: ModelMember[]; aliases: AliasMember[] };

export type AgentAvailability = {
  id: string;
  name: string;
  provider: string;
  icon: string;
  installed: boolean;
  binPath: string;
  version?: string | null;
  modelPin?: string | null;
  roleEn: string;
  roleTr: string;
  usable?: boolean;
  broken?: boolean;
  reason?: string | null;
};

export type ProjectInfo = { index: number; name: string; path: string; modified: string; hasGit: boolean };
export type ScanPayload = {
  sourceDir: string;
  projects: ProjectInfo[];
  registered: { name: string; path: string }[];
};

export type HistoryEntry = {
  fileName: string;
  project: string;
  timestamp: string;
  sizeBytes: number;
  /** Newer servers send the first task as a title; older ones do not. */
  title?: string;
};

export type SummaryRow = {
  agentId: string;
  name: string;
  role: string;
  status: "completed" | "failed" | "limited" | "cancelled" | "denied";
  statusLabel: string;
  success: boolean;
  isLimited: boolean;
  seconds: number;
};
export type CouncilSummary = {
  title: string;
  rows: SummaryRow[];
  totalSeconds: number;
  succeeded: number;
  failed: number;
  limited: number;
};

// --------------------------------------------------------------- run view

export type StageStatus = "running" | "done" | "failed" | "limited" | "cancelled" | "denied";

export type StageView = {
  stage: number;
  total: number;
  role: string;
  roleTitle: string;
  agentId: string;
  agentName: string;
  message: string;
  status: StageStatus;
  response?: AgentResponse;
  /** Short failure text sent by newer servers (the response carries the long one). */
  error?: string;
};

export type CommandResult = {
  kind: "test" | "build" | "deploy";
  passed: boolean;
  skipped: boolean;
  command?: string | null;
  exitCode?: number | null;
  outputTail: string;
  /** The command does not exist on this computer: it was not run (shown as "not run", never as a failure). */
  notAvailable?: boolean;
};

export type AttemptView = {
  attempt: number;
  maxAttempts: number;
  agentId: string;
  agentName: string;
  message: string;
  outputs: AgentResponse[];
  modified?: string;
  review?: { approved: boolean; feedback: string; reviewerName: string; unavailable?: boolean };
  result?: CommandResult;
  swaps: { from: string; to: string; reason: string }[];
};

export type PhaseView = { phase: number; name: string; attempts: AttemptView[] };

export type LogLine = { level: "info" | "success" | "warn" | "error"; text: string };

export type PendingApproval = { id: string; action: string; detail: string };

export type RunView = {
  runId: string;
  mode: "discuss" | "execute";
  projectName: string;
  projectPath: string;
  message: string;
  stages: StageView[];
  summary?: CouncilSummary;
  phases: PhaseView[];
  log: LogLine[];
  plan?: string;
  /** Newer servers say whether the plan can be executed (enough stages answered) and why not. */
  planReady?: boolean;
  planMessage?: string;
  historyFile?: string | null;
  finished?: { success: boolean; message: string; cancelled?: boolean; status?: string };
  outcome?: Record<string, unknown>;
  approvals: PendingApproval[];
  /** Number of events folded in (used to resume with `run.get after=`). */
  seen: number;
};

export function emptyRun(runId: string, mode: "discuss" | "execute"): RunView {
  return {
    runId,
    mode,
    projectName: "",
    projectPath: "",
    message: "",
    stages: [],
    phases: [],
    log: [],
    approvals: [],
    seen: 0,
  };
}

type Ev = Record<string, unknown> & { kind?: string };

const str = (v: unknown, d = ""): string => (typeof v === "string" ? v : d);
const num = (v: unknown, d = 0): number => (typeof v === "number" ? v : d);
const bool = (v: unknown): boolean => v === true;

/** A member response from an event, with every field present (a malformed event must not break the page). */
function asResponse(v: unknown): AgentResponse {
  const r = (v && typeof v === "object" ? v : {}) as Record<string, unknown>;
  const error = r.error;
  return {
    ...(r as Partial<AgentResponse>),
    agentId: str(r.agentId),
    name: str(r.name),
    role: str(r.role),
    success: bool(r.success),
    content: str(r.content),
    executionTimeSecs: num(r.executionTimeSecs),
    error: typeof error === "string" ? error : null,
    isLimited: bool(r.isLimited),
    ...(typeof r.status === "string" ? { status: r.status } : {}),
  } as AgentResponse;
}

const LOG_LEVELS: readonly LogLine["level"][] = ["info", "success", "warn", "error"];

function asSummary(v: unknown): CouncilSummary | undefined {
  const s = v && typeof v === "object" ? (v as Partial<CouncilSummary>) : null;
  if (!s || !Array.isArray(s.rows)) {
    return undefined;
  }
  return {
    title: str(s.title),
    rows: s.rows
      .filter((row): row is SummaryRow => Boolean(row) && typeof row === "object")
      .map((row) => ({
        ...row,
        agentId: str(row.agentId),
        name: str(row.name),
        role: str(row.role),
        statusLabel: str(row.statusLabel),
        success: bool(row.success),
        isLimited: bool(row.isLimited),
        seconds: num(row.seconds),
      })),
    totalSeconds: num(s.totalSeconds),
    succeeded: num(s.succeeded),
    failed: num(s.failed),
    limited: num(s.limited),
  };
}

/** Outcome of one stage. Unknown or missing `status` values behave like the older success/limited flags. */
export function stageStatusOf(r: AgentResponse, declared?: string): StageStatus {
  const d = declared || r.status || "";
  if (d === "cancelled") {
    return "cancelled";
  }
  if (d === "denied") {
    return "denied";
  }
  if (d === "failed") {
    return "failed";
  }
  if (d === "limited" || r.isLimited) {
    return "limited";
  }
  if (!r.success) {
    return isCancelledText(r.error || r.content) ? "cancelled" : "failed";
  }
  return looksLikeFailure(r.content) ? "failed" : "done";
}

/** A stage that is not "done" never renders its text as an answer: the error (or the odd "answer") becomes the error. */
function normalizeResponse(r: AgentResponse, status: StageStatus, evError: string): AgentResponse {
  if (status === "done") {
    return r;
  }
  const error = evError || r.error || (r.success ? r.content : "") || "";
  return { ...r, success: false, error, content: r.success ? "" : r.content };
}

function phaseOf(run: RunView, phase: number, name?: string): PhaseView {
  let p = run.phases.find((x) => x.phase === phase);
  if (!p) {
    p = { phase, name: name ?? "", attempts: [] };
    run.phases = [...run.phases, p].toSorted((a, b) => a.phase - b.phase);
  } else if (name && !p.name) {
    p.name = name;
  }
  return p;
}

function latestAttempt(run: RunView, phase: number): AttemptView {
  const p = phaseOf(run, phase);
  let a = p.attempts[p.attempts.length - 1];
  if (!a) {
    a = { attempt: 1, maxAttempts: 1, agentId: "", agentName: "", message: "", outputs: [], swaps: [] };
    p.attempts.push(a);
  }
  return a;
}

function cloneRun(run: RunView): RunView {
  return {
    ...run,
    stages: run.stages.map((s) => ({ ...s })),
    phases: run.phases.map((p) => ({
      ...p,
      attempts: p.attempts.map((a) => ({ ...a, outputs: [...a.outputs], swaps: [...a.swaps] })),
    })),
    log: [...run.log],
    approvals: [...run.approvals],
  };
}

/** Fold one `polymind.council.event` payload into a run view (returns a fresh object). */
export function reduceCouncilEvent(prev: RunView, ev: Ev): RunView {
  const run = cloneRun(prev);
  run.seen += 1;
  switch (ev.kind) {
    case "started":
      run.projectName = str(ev.projectName);
      run.projectPath = str(ev.projectPath);
      run.message = str(ev.message);
      break;
    case "stageStarted": {
      const stage = num(ev.stage);
      const view: StageView = {
        stage,
        total: num(ev.total, 5),
        role: str(ev.role),
        roleTitle: str(ev.roleTitle),
        agentId: str(ev.agentId),
        agentName: str(ev.agentName),
        message: str(ev.message),
        status: "running",
      };
      run.stages = [...run.stages.filter((s) => s.stage !== stage), view].toSorted((a, b) => a.stage - b.stage);
      break;
    }
    case "stageFinished": {
      const stage = num(ev.stage);
      const raw = asResponse(ev.response);
      const status = stageStatusOf(raw, str(ev.status));
      const response = { ...normalizeResponse(raw, status, str(ev.error)), status };
      const existing = run.stages.find((s) => s.stage === stage);
      if (existing) {
        existing.response = response;
        existing.status = status;
        existing.error = str(ev.error) || undefined;
      } else {
        run.stages = [
          ...run.stages,
          {
            stage,
            total: 5,
            role: str(ev.role),
            roleTitle: str(ev.role),
            agentId: response.agentId,
            agentName: response.name,
            message: "",
            status,
            response,
            error: str(ev.error) || undefined,
          },
        ].toSorted((a, b) => a.stage - b.stage);
      }
      break;
    }
    case "phaseStarted": {
      const p = phaseOf(run, num(ev.phase), str(ev.name));
      p.attempts.push({
        attempt: num(ev.attempt, 1),
        maxAttempts: num(ev.maxAttempts, 1),
        agentId: str(ev.agentId),
        agentName: str(ev.agentName),
        message: str(ev.message),
        outputs: [],
        swaps: [],
      });
      break;
    }
    case "agentOutput": {
      const raw = asResponse(ev.response);
      const denied = (raw as { denied?: unknown }).denied === true;
      const status = stageStatusOf(raw, denied ? "denied" : str(ev.status));
      latestAttempt(run, num(ev.phase)).outputs.push({ ...normalizeResponse(raw, status, str(ev.error)), status });
      break;
    }
    case "modifiedFiles":
      latestAttempt(run, 1).modified = str(ev.status);
      break;
    case "reviewResult": {
      const a = latestAttempt(run, 2);
      const unavailable =
        bool(ev.unavailable) || ["unavailable", "skipped", "error", "failed"].includes(str(ev.status));
      a.review = {
        approved: bool(ev.approved),
        feedback: str(ev.feedback),
        reviewerName: str(ev.reviewerName),
        ...(unavailable ? { unavailable: true } : {}),
      };
      if (!a.maxAttempts || a.maxAttempts === 1) {
        a.attempt = num(ev.attempt, a.attempt);
        a.maxAttempts = num(ev.maxAttempts, a.maxAttempts);
      }
      break;
    }
    case "testResult":
    case "buildResult": {
      const phase = ev.kind === "testResult" ? 3 : 4;
      const a = latestAttempt(run, phase);
      a.result = {
        kind: ev.kind === "testResult" ? "test" : "build",
        passed: bool(ev.passed),
        skipped: bool(ev.skipped),
        command: (ev.command as string | null) ?? null,
        exitCode: (ev.exitCode as number | null) ?? null,
        outputTail: str(ev.outputTail),
        ...(bool(ev.notAvailable) ? { notAvailable: true } : {}),
      };
      a.attempt = num(ev.attempt, a.attempt);
      a.maxAttempts = num(ev.maxAttempts, a.maxAttempts);
      break;
    }
    case "deployResult": {
      const a = latestAttempt(run, 5);
      a.result = {
        kind: "deploy",
        passed: bool(ev.success),
        skipped: bool(ev.skipped),
        command: (ev.command as string | null) ?? null,
        exitCode: (ev.exitCode as number | null) ?? null,
        outputTail: str(ev.outputTail),
      };
      break;
    }
    case "coderSwapped": {
      const swap = { from: str(ev.from), to: str(ev.to), reason: str(ev.reason) };
      // the swap belongs to the phase currently being worked on (code, or the one that failed)
      const open = [...run.phases].toReversed().find((p) => p.attempts.length > 0);
      if (open) {
        open.attempts[open.attempts.length - 1]!.swaps.push(swap);
      }
      break;
    }
    case "message":
      run.log.push({
        level: LOG_LEVELS.find((l) => l === ev.level) ?? (ev.level === "warning" ? "warn" : "info"),
        text: str(ev.text),
      });
      if (run.log.length > 400) {
        run.log.splice(0, run.log.length - 400);
      }
      break;
    case "summary":
      run.summary = asSummary(ev.summary);
      break;
    case "planReady":
      run.plan = str(ev.plan);
      run.planReady = typeof ev.ready === "boolean" ? ev.ready : undefined;
      run.planMessage = str(ev.message) || undefined;
      run.historyFile = (ev.historyFile as string | null) ?? null;
      break;
    case "outcome":
      run.outcome = ev.outcome as Record<string, unknown>;
      break;
    case "finished":
      run.finished = {
        success: bool(ev.success),
        message: str(ev.message),
        status: str(ev.status) || undefined,
        cancelled: bool(ev.cancelled) || str(ev.status) === "cancelled" || (!bool(ev.success) && isCancelledText(str(ev.message))),
      };
      for (const s of run.stages) {
        if (s.status === "running") {
          s.status = "cancelled";
        }
      }
      run.approvals = [];
      break;
    default:
      break;
  }
  return run;
}

/**
 * A run the server no longer runs, whose `finished` event this page missed (connection lost): close it as stopped so
 * no stage stays "working" and the composer is free again. A run that already finished is returned as it is.
 */
export function closeRun(run: RunView): RunView {
  return run.finished ? run : reduceCouncilEvent(run, { kind: "finished", success: false, message: "", status: "cancelled" });
}

// -------------------------------------------------- derived execution info

export type PhaseState = "pending" | "running" | "passed" | "failed" | "skipped" | "denied" | "cancelled";

export function phaseState(run: RunView, phase: number): PhaseState {
  const p = run.phases.find((x) => x.phase === phase);
  const last = p?.attempts[p.attempts.length - 1];
  if (!p || !last) {
    return "pending";
  }
  if (phase === 2) {
    if (last.review) {
      return last.review.unavailable ? "skipped" : last.review.approved ? "passed" : "failed";
    }
  } else if (phase >= 3) {
    if (last.result) {
      return last.result.skipped || last.result.notAvailable ? "skipped" : last.result.passed ? "passed" : "failed";
    }
  } else if (last.outputs.length > 0) {
    const lastOut = last.outputs[last.outputs.length - 1]!;
    return lastOut.success
      ? "passed"
      : lastOut.status === "denied"
        ? "denied"
        : lastOut.status === "cancelled"
          ? "cancelled"
          : "failed";
  }
  // a phase that was still working when the run was stopped was stopped, it did not fail
  return run.finished ? (run.finished.cancelled ? "cancelled" : "failed") : "running";
}

export function parseApprovalEvent(
  payload: unknown,
): { id: string; action: string; detail: string; runId: string } | null {
  const p = payload as { id?: string; request?: { command?: string; toolName?: string; runId?: string } } | null;
  const id = p?.id;
  const req = p?.request;
  if (!id || !req || typeof req.command !== "string") {
    return null;
  }
  const action = req.toolName ?? "";
  if (!["run_tests", "ui_build", "deploy", "agent_write"].includes(action)) {
    return null;
  }
  const detail = req.command.replace(/^\[[a-z_]+\]\s*/u, "");
  return { id, action, detail, runId: req.runId ?? "" };
}

/**
 * The approval cards of `runId` that are still open on the server, from an `exec.approval.list` answer. The live
 * `exec.approval.requested` events of a run are gone after a page reload; the list brings its open cards back.
 */
export function pendingApprovalsOfRun(list: unknown, runId: string): PendingApproval[] {
  if (!Array.isArray(list) || !runId) {
    return [];
  }
  const out: PendingApproval[] = [];
  for (const item of list) {
    const a = parseApprovalEvent(item);
    if (a && a.runId === runId && !out.some((x) => x.id === a.id)) {
      out.push({ id: a.id, action: a.action, detail: a.detail });
    }
  }
  return out;
}

/**
 * The plan of the last restored turn, as the server computed it (`session.get` answers `plan` and `ready`). Without it
 * a reloaded page would not offer "Execute Plan" for a discussion that finished before the reload.
 */
export function withRestoredPlan<R extends { run: RunView }>(rounds: R[], plan: string | null | undefined, ready: boolean | undefined): R[] {
  const last = rounds[rounds.length - 1];
  if (!last || !plan || ready !== true) {
    return rounds;
  }
  return [...rounds.slice(0, -1), { ...last, run: { ...last.run, plan, planReady: true } }];
}
