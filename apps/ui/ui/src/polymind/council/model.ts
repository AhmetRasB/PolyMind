// POLYMIND: Council wire types, gateway calls and the event reducer (plain data, no Solid).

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
  scope: "project" | "default" | "builtin";
};

export type CliMember = {
  id: string;
  name: string;
  provider: string;
  icon: string;
  installed: boolean;
  modelPin?: string | null;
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
};

export type SummaryRow = {
  agentId: string;
  name: string;
  role: string;
  status: "completed" | "failed" | "limited";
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

export type StageStatus = "running" | "done" | "failed" | "limited" | "cancelled";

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
};

export type CommandResult = {
  kind: "test" | "build" | "deploy";
  passed: boolean;
  skipped: boolean;
  command?: string | null;
  exitCode?: number | null;
  outputTail: string;
};

export type AttemptView = {
  attempt: number;
  maxAttempts: number;
  agentId: string;
  agentName: string;
  message: string;
  outputs: AgentResponse[];
  modified?: string;
  review?: { approved: boolean; feedback: string; reviewerName: string };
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
  historyFile?: string | null;
  finished?: { success: boolean; message: string };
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

function stageStatusOf(r: AgentResponse): StageStatus {
  return r.isLimited ? "limited" : r.success ? "done" : "failed";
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
      const response = ev.response as AgentResponse;
      const existing = run.stages.find((s) => s.stage === stage);
      if (existing) {
        existing.response = response;
        existing.status = stageStatusOf(response);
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
            status: stageStatusOf(response),
            response,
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
    case "agentOutput":
      latestAttempt(run, num(ev.phase)).outputs.push(ev.response as AgentResponse);
      break;
    case "modifiedFiles":
      latestAttempt(run, 1).modified = str(ev.status);
      break;
    case "reviewResult": {
      const a = latestAttempt(run, 2);
      a.review = { approved: bool(ev.approved), feedback: str(ev.feedback), reviewerName: str(ev.reviewerName) };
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
      run.log.push({ level: (str(ev.level, "info") as LogLine["level"]) ?? "info", text: str(ev.text) });
      if (run.log.length > 400) {
        run.log.splice(0, run.log.length - 400);
      }
      break;
    case "summary":
      run.summary = ev.summary as CouncilSummary;
      break;
    case "planReady":
      run.plan = str(ev.plan);
      run.historyFile = (ev.historyFile as string | null) ?? null;
      break;
    case "outcome":
      run.outcome = ev.outcome as Record<string, unknown>;
      break;
    case "finished":
      run.finished = { success: bool(ev.success), message: str(ev.message) };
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

// -------------------------------------------------- derived execution info

export type PhaseState = "pending" | "running" | "passed" | "failed" | "skipped";

export function phaseState(run: RunView, phase: number): PhaseState {
  const p = run.phases.find((x) => x.phase === phase);
  const last = p?.attempts[p.attempts.length - 1];
  if (!p || !last) {
    return "pending";
  }
  if (phase === 2) {
    if (last.review) {
      return last.review.approved ? "passed" : "failed";
    }
  } else if (phase >= 3) {
    if (last.result) {
      return last.result.skipped ? "skipped" : last.result.passed ? "passed" : "failed";
    }
  } else if (last.outputs.length > 0) {
    const ok = last.outputs[last.outputs.length - 1]!.success;
    return ok ? "passed" : "failed";
  }
  return run.finished ? "failed" : "running";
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
