import { flush } from "solid-js";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ApplicationContext } from "../../app/context-types.ts";
import { emptyRun, type RunView } from "./model.ts";

vi.mock("../../lib/format-error.ts", () => ({
  formatUiError: (e: unknown) => (e instanceof Error ? e.message : String((e as { message?: string })?.message ?? e)),
}));
vi.mock("../../lib/gateway-methods.ts", () => ({ isGatewayMethodAdvertised: () => true }));
vi.mock("./strings.ts", () => ({ tc: (key: string) => key }));

type Handler = (params: Record<string, unknown>) => unknown;

const ROLES = { analyst: "a", coder: "a", reviewer: "a", security: "a", tester: "a", activeSteps: [] as string[] };

function defaults(): Record<string, Handler> {
  return {
    "polymind.council.members": () => ({ cli: [], models: [], aliases: [] }),
    "polymind.council.agents": () => ({ agents: [] }),
    "polymind.council.history.list": () => ({ entries: [] }),
    "polymind.council.roles.get": () => ({ roles: ROLES, table: [], scope: "builtin" }),
    "polymind.council.projects.scan": (p) => ({ sourceDir: (p.sourceDir as string) ?? "/src", projects: [], registered: [] }),
    "polymind.council.runs": () => ({ runs: [] }),
    "polymind.council.run.get": () => ({ events: [] }),
    "exec.approval.list": () => [],
  };
}

function fakeClient(over: Record<string, Handler> = {}) {
  const handlers = { ...defaults(), ...over };
  const request = vi.fn(async (method: string, params?: unknown) => {
    const h = handlers[method];
    if (!h) {
      throw new Error(`unexpected ${method}`);
    }
    return h((params ?? {}) as Record<string, unknown>);
  });
  return { request, handlers };
}

function fakeApp(client: { request: unknown }) {
  const snapshot = { phase: "connected", client };
  const app = {
    gateway: { snapshot, subscribe: () => () => undefined, subscribeEvents: () => () => undefined },
  } as unknown as ApplicationContext;
  return { app, snapshot };
}

async function freshStore() {
  vi.resetModules();
  return import("./store.ts");
}

const calls = (c: { request: { mock: { calls: unknown[][] } } }, method: string) =>
  c.request.mock.calls.filter(([m]) => m === method);

function runningRound(runId: string): { runId: string; prompt: string; run: RunView } {
  const run = emptyRun(runId, "discuss");
  run.stages = [{ stage: 1, total: 5, role: "analyst", roleTitle: "Architect", agentId: "a", agentName: "A", message: "", status: "running" }];
  return { runId, prompt: "q", run };
}

beforeEach(() => {
  vi.restoreAllMocks();
});

describe("council store", () => {
  it("Replace after a busy Execute Plan starts the refused plan, even with the other run now shown", async () => {
    const S = await freshStore();
    let executeCalls = 0;
    const client = fakeClient({
      "polymind.council.execute": () => {
        executeCalls += 1;
        if (executeCalls === 1) {
          throw Object.assign(new Error("busy"), { details: { code: "COUNCIL_BUSY", runId: "other" } });
        }
        return {};
      },
      "polymind.council.runs": () => ({
        runs: [{ runId: "other", mode: "discuss", running: true, projectPath: "/p", sessionId: "s2" }],
      }),
    });
    S.attach(fakeApp(client).app);
    S.setProjectPathSignal("/p");
    const planned = emptyRun("r1", "discuss");
    planned.plan = "THE PLAN";
    planned.finished = { success: true, message: "" };
    S.setRounds([{ runId: "r1", prompt: "build it", run: planned }]);
    flush();

    await S.executePlan("en");
    flush();
    expect(S.startProblem()?.kind).toBe("busy");
    // the adopted run is now the last round (it has no plan) and the active one
    expect(S.activeRunId()).toBe("other");
    expect(S.rounds().at(-1)?.runId).toBe("other");

    await S.retryWithTakeover("en");
    const exec = calls(client, "polymind.council.execute");
    expect(exec).toHaveLength(2);
    expect(exec[1]![1]).toMatchObject({ plan: "THE PLAN", prompt: "build it", takeover: true });
  });

  it("Replace after a busy discussion really starts the discussion again", async () => {
    const S = await freshStore();
    let n = 0;
    const client = fakeClient({
      "polymind.council.discuss": () => {
        n += 1;
        if (n === 1) {
          throw Object.assign(new Error("busy"), { details: { code: "COUNCIL_BUSY", runId: "other" } });
        }
        return { sessionId: "s9" };
      },
      "polymind.council.runs": () => ({
        runs: [{ runId: "other", mode: "discuss", running: true, projectPath: "/p", sessionId: "s2" }],
      }),
    });
    S.attach(fakeApp(client).app);
    S.setProjectPathSignal("/p");
    S.setPrompt("why?");
    flush();
    await S.discuss("en");
    flush();
    expect(S.activeRunId()).toBe("other");
    await S.retryWithTakeover("en");
    const sent = calls(client, "polymind.council.discuss");
    expect(sent).toHaveLength(2);
    expect(sent[1]![1]).toMatchObject({ prompt: "why?", takeover: true });
  });

  it("a second click on Stop sends one request, and a run the server no longer runs is closed", async () => {
    const S = await freshStore();
    let release: (v: unknown) => void = () => undefined;
    const client = fakeClient({
      "polymind.council.abort": () => new Promise((r) => (release = r)),
    });
    S.attach(fakeApp(client).app);
    S.setRounds([runningRound("r1")]);
    S.setActiveRunId("r1");
    flush();
    const first = S.abortRun();
    flush();
    const second = S.abortRun();
    release({ runId: "r1", aborted: false });
    await Promise.all([first, second]);
    flush();
    expect(calls(client, "polymind.council.abort")).toHaveLength(1);
    expect(S.activeRunId()).toBeNull();
    expect(S.rounds()[0]!.run.finished?.cancelled).toBe(true);
    expect(S.rounds()[0]!.run.stages[0]!.status).toBe("cancelled");
    expect(S.stopping()).toBeNull();
  });

  it("Stop on a run the server forgot (restart) closes it instead of showing an error", async () => {
    const S = await freshStore();
    const client = fakeClient({
      "polymind.council.abort": () => {
        throw new Error("unknown run");
      },
    });
    S.attach(fakeApp(client).app);
    S.setRounds([runningRound("r1")]);
    S.setActiveRunId("r1");
    flush();
    await S.abortRun();
    flush();
    expect(S.activeRunId()).toBeNull();
    expect(S.error()).toBeNull();
  });

  it("Stop that fails while the run is still going shows why", async () => {
    const S = await freshStore();
    const client = fakeClient({
      "polymind.council.abort": () => {
        throw new Error("boom");
      },
      "polymind.council.runs": () => ({ runs: [{ runId: "r1", mode: "discuss", running: true, projectPath: "/p", sessionId: "s" }] }),
    });
    S.attach(fakeApp(client).app);
    S.setRounds([runningRound("r1")]);
    S.setActiveRunId("r1");
    flush();
    await S.abortRun();
    flush();
    expect(S.activeRunId()).toBe("r1");
    expect(S.error()).toBe("boom");
  });

  it("an older, slower scan answer never replaces a newer one", async () => {
    const S = await freshStore();
    const pending: Record<string, (v: unknown) => void> = {};
    const client = fakeClient({
      "polymind.council.projects.scan": (p) => new Promise((r) => (pending[p.sourceDir as string] = r)),
    });
    S.attach(fakeApp(client).app);
    const older = S.runScan("/old");
    const newer = S.runScan("/new");
    pending["/new"]!({ sourceDir: "/new", projects: [{ index: 1, name: "n", path: "/new/n", modified: "", hasGit: false }], registered: [] });
    await newer;
    pending["/old"]!({ sourceDir: "/old", projects: [], registered: [] });
    await older;
    flush();
    expect(S.sourceDir()).toBe("/new");
    expect(S.scan()?.projects.map((p) => p.name)).toEqual(["n"]);
    expect(S.scanning()).toBe(false);
  });

  it("roles saved for a project are not shown after another project was chosen meanwhile", async () => {
    const S = await freshStore();
    let release: (v: unknown) => void = () => undefined;
    const saved = { roles: { ...ROLES, analyst: "saved" }, table: [], scope: "project" };
    const other = { roles: { ...ROLES, analyst: "other" }, table: [], scope: "project" };
    const client = fakeClient({
      "polymind.council.roles.set": () => new Promise((r) => (release = r)),
      "polymind.council.roles.get": () => other,
    });
    S.attach(fakeApp(client).app);
    S.setProjectPathSignal("/a");
    S.setRolesDraft({ ...ROLES, analyst: "saved" });
    flush();
    const saving = S.saveRoles("en");
    await S.chooseProject("/b", "b", "en");
    release(saved);
    await saving;
    flush();
    expect(S.projectPath()).toBe("/b");
    expect(S.roles()?.roles.analyst).toBe("other");
    expect(S.savingRoles()).toBe(false);
  });

  it("emptying the project field loads the default roles instead of keeping the previous project's", async () => {
    const S = await freshStore();
    const client = fakeClient({
      "polymind.council.roles.get": (p) => ({ roles: { ...ROLES, analyst: p.projectPath ? "proj" : "default" }, table: [], scope: p.projectPath ? "project" : "default" }),
    });
    S.attach(fakeApp(client).app);
    await S.chooseProject("/a", "a", "en");
    flush();
    expect(S.roles()?.scope).toBe("project");
    await S.chooseProject("", "", "en");
    flush();
    expect(S.roles()?.scope).toBe("default");
    expect(S.rolesDraft()?.analyst).toBe("default");
  });

  it("a connection replaced while the page loads is loaded again", async () => {
    const S = await freshStore();
    let release: (v: unknown) => void = () => undefined;
    const c1 = fakeClient({ "polymind.council.members": () => new Promise((r) => (release = r)) });
    const c2 = fakeClient();
    const { app, snapshot } = fakeApp(c1);
    const first = S.bootstrap(app, "en");
    (snapshot as { client: unknown }).client = c2;
    const second = S.bootstrap(app, "en");
    release({ cli: [], models: [], aliases: [] });
    await first;
    await second;
    expect(calls(c2, "polymind.council.members")).toHaveLength(1);
    expect(calls(c2, "polymind.council.runs").length).toBeGreaterThan(0);
  });

  it("after a reconnect, a run that ended unseen is closed without hiding a newer live run", async () => {
    const S = await freshStore();
    const c1 = fakeClient();
    const { app, snapshot } = fakeApp(c1);
    await S.bootstrap(app, "en");
    S.setProjectPathSignal("/p");
    S.setRounds([runningRound("old")]);
    S.setActiveRunId("old");
    flush();
    const c2 = fakeClient({
      "polymind.council.runs": () => ({
        runs: [
          { runId: "live", mode: "discuss", running: true, projectPath: "/p", sessionId: "s" },
          { runId: "old", mode: "discuss", running: false, projectPath: "/p", sessionId: "s" },
        ],
      }),
      "polymind.council.run.get": (p) => ({ events: p.runId === "old" ? [{ kind: "finished", success: true, message: "" }] : [] }),
    });
    (snapshot as { client: unknown }).client = c2;
    await S.bootstrap(app, "en");
    flush();
    expect(S.activeRunId()).toBe("live");
    expect(S.rounds().find((r) => r.runId === "old")?.run.finished).toBeTruthy();
  });

  it("a double click on Load into council builds one session", async () => {
    const S = await freshStore();
    let release: (v: unknown) => void = () => undefined;
    const client = fakeClient({
      "polymind.council.history.resume": () => new Promise((r) => (release = r)),
    });
    S.attach(fakeApp(client).app);
    const a = S.resumeHistory("f.md", "en");
    const b = S.resumeHistory("f.md", "en");
    release({ sessionId: "s1", project: "p", projectPath: "/p", turns: [{ userPrompt: "q", responses: [] }] });
    await Promise.all([a, b]);
    flush();
    expect(calls(client, "polymind.council.history.resume")).toHaveLength(1);
    expect(S.sessionId()).toBe("s1");
    expect(S.rounds()).toHaveLength(1);
  });

  it("a double click on Execute Plan starts one run and shows no busy banner", async () => {
    const S = await freshStore();
    let release: (v: unknown) => void = () => undefined;
    const client = fakeClient({ "polymind.council.execute": () => new Promise((r) => (release = r)) });
    S.attach(fakeApp(client).app);
    S.setProjectPathSignal("/p");
    const planned = emptyRun("r1", "discuss");
    planned.plan = "THE PLAN";
    planned.finished = { success: true, message: "" };
    S.setRounds([{ runId: "r1", prompt: "build it", run: planned }]);
    flush();
    // both clicks in the same tick: the second still reads the old (batched) activeRunId
    const a = S.executePlan("en");
    const b = S.executePlan("en");
    release({});
    await Promise.all([a, b]);
    flush();
    expect(calls(client, "polymind.council.execute")).toHaveLength(1);
    expect(S.startProblem()).toBeNull();
  });

  it("the second click of a double click on Convene does not stop the run; a later Stop waits for the start", async () => {
    const S = await freshStore();
    let release: (v: unknown) => void = () => undefined;
    const client = fakeClient({
      "polymind.council.discuss": () => new Promise((r) => (release = r)),
      "polymind.council.abort": () => ({ aborted: true }),
    });
    S.attach(fakeApp(client).app);
    S.setProjectPathSignal("/p");
    S.setPrompt("why?");
    flush();
    const started = S.discuss("en");
    flush();
    // the Stop button is now where Convene was: the double click's second click lands on it
    await S.abortRun();
    expect(calls(client, "polymind.council.abort")).toHaveLength(0);
    expect(S.error()).toBeNull();
    // a real Stop after the double-click window, while the server has not answered yet: sent once it has
    const now = Date.now();
    vi.spyOn(Date, "now").mockReturnValue(now + 5_000);
    await S.abortRun();
    expect(calls(client, "polymind.council.abort")).toHaveLength(0);
    release({ sessionId: "s1" });
    await started;
    expect(calls(client, "polymind.council.abort")).toHaveLength(1);
  });

  it("a reload does not bring back the execution of another session", async () => {
    const S = await freshStore();
    const kv = new Map([["polymind.council.prefs.v1", JSON.stringify({ projectPath: "/p", sessionId: "new" })]]);
    vi.stubGlobal("localStorage", { getItem: (k: string) => kv.get(k) ?? null, setItem: (k: string, v: string) => kv.set(k, v) });
    const client = fakeClient({
      "polymind.council.session.get": () => ({ sessionId: "new", projectName: "p", projectPath: "/p", turns: [{ userPrompt: "q", responses: [] }] }),
      "polymind.council.runs": () => ({ runs: [{ runId: "x1", mode: "execute", running: false, projectPath: "/p", sessionId: "old" }] }),
    });
    S.setProjectPathSignal("/p");
    flush();
    await S.bootstrap(fakeApp(client).app, "en");
    flush();
    expect(S.exec()).toBeNull();
    expect(calls(client, "polymind.council.run.get")).toHaveLength(0);
    vi.unstubAllGlobals();
  });

  it("choosing a project shows a run that is already going there", async () => {
    const S = await freshStore();
    const client = fakeClient({
      "polymind.council.runs": (p) => ({
        runs: p.projectPath === "/q" ? [{ runId: "live", mode: "execute", running: true, projectPath: "/q", sessionId: "s" }] : [],
      }),
    });
    S.attach(fakeApp(client).app);
    await S.chooseProject("/q", "q", "en");
    flush();
    expect(S.activeRunId()).toBe("live");
    expect(S.exec()?.runId).toBe("live");
    expect(S.notice()).toBe("noticeAdoptedExec");
  });

  it("known server refusals are shown as sentences, not raw English", async () => {
    const S = await freshStore();
    const client = fakeClient({
      "polymind.council.discuss": () => {
        // matched by the stable code (S2-142), whatever language the text is in
        throw Object.assign(new Error("istem çok uzun"), { details: { code: "COUNCIL_PROMPT_TOO_LONG" } });
      },
    });
    S.attach(fakeApp(client).app);
    S.setProjectPathSignal("/p");
    S.setPrompt("x");
    flush();
    await S.discuss("en");
    flush();
    expect(S.error()).toBe("errPromptTooLong");
    expect(S.prompt()).toBe("x");
  });

  it("reads roles and agents again when another window changed them, and keeps unsaved role edits", async () => {
    const S = await freshStore();
    let emit: (e: { event: string; payload?: unknown }) => void = () => undefined;
    const client = fakeClient();
    const { app } = fakeApp(client);
    (app.gateway as unknown as { subscribeEvents: unknown }).subscribeEvents = (fn: typeof emit) => {
      emit = fn;
      return () => undefined;
    };
    await S.bootstrap(app, "en");
    flush();
    const rolesBefore = calls(client, "polymind.council.roles.get").length;
    const agentsBefore = calls(client, "polymind.council.agents").length;
    emit({ event: "polymind.council.event", payload: { kind: "agentsChanged", agentId: "a" } });
    emit({ event: "polymind.council.event", payload: { kind: "rolesChanged", projectPath: "/another/folder" } });
    expect(calls(client, "polymind.council.agents")).toHaveLength(agentsBefore + 1);
    expect(calls(client, "polymind.council.roles.get")).toHaveLength(rolesBefore);
    const edited = { ...S.rolesDraft()!, activeSteps: ["analyst"] } as never;
    S.setRolesDraft(edited);
    flush();
    emit({ event: "polymind.council.event", payload: { kind: "rolesChanged", projectPath: null } });
    expect(calls(client, "polymind.council.roles.get")).toHaveLength(rolesBefore + 1);
    await new Promise((r) => setTimeout(r, 0));
    flush();
    expect(S.rolesDraft()).toEqual(edited);
  });

  it("a finished run clears the busy banner and gets its question back", async () => {
    const S = await freshStore();
    let emit: (e: { event: string; payload?: unknown }) => void = () => undefined;
    const client = fakeClient({
      "polymind.council.session.get": () => ({ sessionId: "s1", projectName: "p", projectPath: "/p", turns: [{ userPrompt: "the question", responses: [] }] }),
    });
    const { app } = fakeApp(client);
    (app.gateway as unknown as { subscribeEvents: unknown }).subscribeEvents = (fn: typeof emit) => {
      emit = fn;
      return () => undefined;
    };
    S.attach(app);
    S.setSessionId("s1");
    S.setRounds([{ ...runningRound("r1"), prompt: "" }]);
    S.setActiveRunId("r1");
    S.setStartProblem({ kind: "busy", text: "errBusy" });
    flush();
    emit({ event: "polymind.council.event", payload: { runId: "r1", kind: "finished", success: true, message: "" } });
    flush();
    expect(S.startProblem()).toBeNull();
    expect(S.activeRunId()).toBeNull();
    await new Promise((r) => setTimeout(r, 0));
    flush();
    expect(S.rounds()[0]!.prompt).toBe("the question");
  });
});
