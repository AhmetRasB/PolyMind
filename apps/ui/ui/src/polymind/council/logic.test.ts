import { describe, expect, it } from "vitest";
import { classifyError, councilErrorKey, councilErrorText, isCancelledText, looksLikeFailure, truncateText } from "./errors.ts";
import {
  canonicalFolder,
  dedupeByFolder,
  folderKey,
  formatHistoryTimestamp,
  historyTitleFromTurns,
  memberDisplayName,
  memberIssue,
  parseAgentWriteDetail,
  replaceUnusableMembers,
  roleKeyFromTitle,
  rolesFromTurn,
  sameFolder,
  stripVendorPrefix,
  synthesisExists,
  versionIsError,
  withoutRepeatedTitle,
} from "./logic.ts";
import { closeRun, phaseState, reduceCouncilEvent, emptyRun, pendingApprovalsOfRun, stageStatusOf, withRestoredPlan, type AgentResponse, type RoleConfig } from "./model.ts";

const resp = (over: Partial<AgentResponse> = {}): AgentResponse => ({
  agentId: "claude",
  name: "Claude Code",
  role: "Architect & System Analyst",
  success: true,
  content: "A real answer.",
  executionTimeSecs: 1,
  isLimited: false,
  ...over,
});

describe("folders", () => {
  it("treats /private/var and /var as the same folder", () => {
    expect(sameFolder("/private/var/folders/x/acme-api", "/var/folders/x/acme-api")).toBe(true);
    expect(canonicalFolder("/private/var/folders/x/")).toBe("/var/folders/x");
    expect(canonicalFolder("/private/tmp")).toBe("/tmp");
    expect(canonicalFolder("/private/other")).toBe("/private/other");
    expect(folderKey("C:\\Work\\App\\")).toBe("c:/work/app");
  });
  it("keeps the first spelling and drops the duplicate, across lists too", () => {
    const scanned = [
      { name: "acme-api", path: "/private/var/x/acme-api" },
      { name: "other", path: "/Users/me/other" },
    ];
    const registered = [{ name: "acme-api", path: "/var/x/acme-api" }];
    const seen = new Set<string>();
    expect(dedupeByFolder(scanned, seen).map((p) => p.name)).toEqual(["acme-api", "other"]);
    expect(dedupeByFolder(registered, seen)).toEqual([]);
  });
});

describe("internal folders", () => {
  it("hides Polymind data folders only when its council-history folder is there", async () => {
    const { hideInternalFolders } = await import("./logic.ts");
    const withData = [{ name: "acme" }, { name: "council-history" }, { name: "documents" }, { name: "media" }];
    expect(hideInternalFolders(withData).map((p) => p.name)).toEqual(["acme"]);
    const user = [{ name: "acme" }, { name: "documents" }];
    expect(hideInternalFolders(user).map((p) => p.name)).toEqual(["acme", "documents"]);
  });
});

describe("errors", () => {
  it("shortens a Node stack trace to its first line and classifies it", () => {
    const raw = "Error: spawn /opt/homebrew/bin/codex ENOENT\n    at ChildProcess._handle.onexit (node:internal)\n    spawnargs: ['exec', 'a very long prompt']";
    const c = classifyError(raw);
    expect(c.kind).toBe("notFound");
    expect(c.short).toBe("spawn /opt/homebrew/bin/codex ENOENT");
  });
  it("recognises sign-in problems, timeouts and cancellations", () => {
    expect(classifyError("Failed to authenticate. API Error: 401").kind).toBe("auth");
    expect(classifyError("operation timed out after 300s").kind).toBe("timeout");
    expect(classifyError("İptal edildi.").kind).toBe("cancelled");
    expect(isCancelledText("Cancelled")).toBe(true);
    expect(isCancelledText("Compilation failed")).toBe(false);
  });
  it("turns the server's refusals into sentences by details.code, not by their text (S2-142)", () => {
    const coded = (message: string, code: string) => Object.assign(new Error(message), { details: { code } });
    expect(councilErrorText(coded("unknown run", "COUNCIL_UNKNOWN_RUN"))).not.toMatch(/unknown run/u);
    expect(councilErrorText(coded("prompt too long", "COUNCIL_PROMPT_TOO_LONG"))).toContain("60");
    expect(councilErrorText(coded("project folder not found: /x", "COUNCIL_PROJECT_NOT_FOUND"))).not.toMatch(/^project folder/u);
    expect(councilErrorText(coded("at least one step must stay active", "COUNCIL_NO_ACTIVE_STEP"))).not.toMatch(/^at least/u);
    // S2-180: only COUNCIL_NO_ACTIVE_STEP reads "at least one role must stay active"
    expect(councilErrorKey(coded("at least one step must stay active", "COUNCIL_NO_ACTIVE_STEP"))).toBe("errNoActiveStep");
    expect(councilErrorKey(coded("roles must be an object", "COUNCIL_INVALID_ROLES"))).toBe("errInvalidRoles");
    // a Turkish (or any other) server text with a known code reads the same
    expect(councilErrorText(coded("bilinmeyen çalıştırma", "COUNCIL_UNKNOWN_RUN"))).toBe(councilErrorText(coded("unknown run", "COUNCIL_UNKNOWN_RUN")));
    expect(councilErrorText(coded("no plan: run a discussion first", "COUNCIL_NO_PLAN"))).not.toMatch(/^no plan/u);
    expect(councilErrorText(coded("unknown council session", "COUNCIL_UNKNOWN_SESSION"))).not.toMatch(/^unknown council/u);
    for (const code of ["COUNCIL_MEMBER_UNAVAILABLE", "COUNCIL_ROLES_UNAVAILABLE", "COUNCIL_INVALID_MODEL", "COUNCIL_RUN_ID_USED", "COUNCIL_PROJECT_IS_ROOT", "COUNCIL_FOLDER_IS_ROOT"]) {
      expect(councilErrorText(coded("raw server text", code)), code).not.toContain("raw server text");
    }
    expect(councilErrorKey(coded("x", "COUNCIL_SOMETHING_NEW"))).toBeNull();
    expect(councilErrorText(new Error("something else"))).toContain("something else");
  });
  it("does not repeat the card title in the final message", () => {
    expect(withoutRepeatedTitle("Finished with problems: the tests failed.")).toBe("the tests failed.");
    expect(withoutRepeatedTitle("Sorunlarla tamamlandı: testler başarısız.")).toBe("testler başarısız.");
    expect(withoutRepeatedTitle("All good.")).toBe("All good.");
  });
  it("knows the Turkish role titles with and without the old English brackets", () => {
    expect(roleKeyFromTitle("Geliştirici & Kodlama Uzmanı")).toBe("coder");
    expect(roleKeyFromTitle("Geliştirici & Kodlama Uzmanı (Coder)")).toBe("coder");
    expect(roleKeyFromTitle("Kıdemli Kod İnceleyici")).toBe("reviewer");
  });
  it("cuts very long first lines", () => {
    expect(classifyError("x".repeat(500), 50).short.length).toBe(50);
  });
  it("spots an error printed as an answer", () => {
    expect(looksLikeFailure("Failed to authenticate. API Error: 401 {...}")).toBe(true);
    expect(looksLikeFailure("Use Result<T, E> and the ? operator to propagate errors.")).toBe(false);
    expect(looksLikeFailure("x".repeat(900) + " failed to authenticate")).toBe(false);
  });
});

describe("stage status", () => {
  it("failed responses are failed, whatever the old flags say", () => {
    expect(stageStatusOf(resp())).toBe("done");
    expect(stageStatusOf(resp({ success: false, error: "boom" }))).toBe("failed");
    expect(stageStatusOf(resp({ content: "Failed to authenticate. API Error: 401" }))).toBe("failed");
    expect(stageStatusOf(resp({ success: false, error: "İptal edildi." }))).toBe("cancelled");
    expect(stageStatusOf(resp(), "failed")).toBe("failed");
    expect(stageStatusOf(resp({ success: false, isLimited: true }))).toBe("limited");
    expect(stageStatusOf(resp(), "somethingNew")).toBe("done");
  });
  it("a finished stage with an auth error as its answer does not render as an answer", () => {
    const run = reduceCouncilEvent(emptyRun("r", "discuss"), {
      kind: "stageFinished",
      stage: 1,
      role: "analyst",
      response: resp({ content: "Failed to authenticate. API Error: 401" }),
    });
    const s = run.stages[0]!;
    expect(s.status).toBe("failed");
    expect(s.response?.success).toBe(false);
    expect(s.response?.error).toContain("Failed to authenticate");
  });
  it("uses status and error sent by newer servers", () => {
    const run = reduceCouncilEvent(emptyRun("r", "discuss"), {
      kind: "stageFinished",
      stage: 2,
      role: "coder",
      status: "failed",
      error: "Codex is not installed",
      response: resp({ success: true, content: "" }),
    });
    expect(run.stages[0]!.status).toBe("failed");
    expect(run.stages[0]!.response?.error).toBe("Codex is not installed");
  });
  it("a cancelled run is flagged as cancelled", () => {
    const run = reduceCouncilEvent(emptyRun("r", "discuss"), { kind: "finished", success: false, message: "İptal edildi." });
    expect(run.finished?.cancelled).toBe(true);
    const failed = reduceCouncilEvent(emptyRun("r", "discuss"), { kind: "finished", success: false, message: "All members failed" });
    expect(failed.finished?.cancelled).toBe(false);
  });
  it("a reviewer that could not run is not a verdict", () => {
    let run = reduceCouncilEvent(emptyRun("r", "execute"), { kind: "phaseStarted", phase: 2, name: "Review", attempt: 1, maxAttempts: 3 });
    run = reduceCouncilEvent(run, { kind: "reviewResult", approved: false, feedback: "", reviewerName: "Cursor", unavailable: true });
    expect(run.phases[0]!.attempts[0]!.review?.unavailable).toBe(true);
  });
});

describe("member names", () => {
  const members = { models: [{ id: "model:groq/openai/gpt-oss-120b", name: "gpt-oss 120B", provider: "groq", providerName: "Groq" }] };
  it("uses the picker label for known models and strips prefixes otherwise", () => {
    expect(memberDisplayName(members, "model:groq/openai/gpt-oss-120b", "groq/openai/gpt-oss-120b")).toBe("Groq · gpt-oss 120B");
    expect(memberDisplayName(null, "model:x/y/z-1", "x/y/z-1")).toBe("z-1");
    expect(memberDisplayName(members, "claude", "Claude Code")).toBe("Claude Code");
    // only the model name is known: unique match gives the picker label, otherwise the stripped name
    expect(memberDisplayName(members, "", "gpt-oss-120b")).toBe("Groq · gpt-oss 120B");
    expect(memberDisplayName(members, "", "unknown-1")).toBe("unknown-1");
    expect(stripVendorPrefix("alias:@bob")).toBe("@bob");
    expect(stripVendorPrefix("openai/gpt-4o")).toBe("gpt-4o");
  });
});

describe("usable members", () => {
  const members = {
    cli: [
      { id: "claude", name: "Claude Code", provider: "anthropic", icon: "", installed: true },
      { id: "codex", name: "Codex", provider: "openai", icon: "", installed: true },
      { id: "cursor", name: "Cursor", provider: "cursor", icon: "", installed: false },
    ],
    models: [
      { id: "model:groq/a", name: "A", provider: "groq", available: true },
      { id: "model:x/b", name: "B", provider: "x", available: false },
    ],
  };
  const draft: RoleConfig = { analyst: "claude", coder: "codex", reviewer: "cursor", security: "model:x/b", tester: "grok", activeSteps: ["analyst", "coder", "reviewer", "security", "tester"] };
  it("reports why a member cannot run", () => {
    expect(memberIssue(members, new Set(), "cursor")).toBe("notInstalled");
    expect(memberIssue(members, new Set(["codex"]), "codex")).toBe("broken");
    expect(memberIssue(members, new Set(), "model:x/b")).toBe("noKey");
    expect(memberIssue(members, new Set(), "claude")).toBeNull();
    expect(memberIssue(members, new Set(), "alias:me")).toBeNull();
  });
  it("detects a version field that holds an error text", () => {
    expect(versionIsError("Error: spawn /opt/homebrew/bin/codex ENOENT")).toBe(true);
    expect(versionIsError("codex-cli 0.46.0")).toBe(false);
    expect(versionIsError(null)).toBe(false);
  });
  it("swaps unusable members of active roles for usable ones", () => {
    const res = replaceUnusableMembers(draft, members, new Set(["codex"]));
    expect(res.draft.analyst).toBe("claude");
    expect(res.replaced.map((r) => r.role)).toEqual(["coder", "reviewer", "security"]);
    expect(res.draft.coder).toBe("claude");
    expect(res.draft.reviewer).toBe("model:groq/a");
    expect(res.draft.tester).toBe("grok");
    expect(res.unresolved).toEqual([]);
  });
  it("leaves skipped roles alone and reports roles it cannot fix", () => {
    const only = { ...draft, activeSteps: ["reviewer"] };
    const none = replaceUnusableMembers(only, { cli: [members.cli[2]!], models: [] }, new Set());
    expect(none.unresolved).toEqual(["reviewer"]);
    expect(none.draft.reviewer).toBe("cursor");
  });
});

describe("rounds from a saved session", () => {
  const base: RoleConfig = { analyst: "claude", coder: "codex", reviewer: "cursor", security: "grok", tester: "agy", activeSteps: [] };
  it("maps role titles of both languages", () => {
    expect(roleKeyFromTitle("Mimar & Sistem Analisti")).toBe("analyst");
    expect(roleKeyFromTitle("QA & Synthesis Lead")).toBe("tester");
    expect(roleKeyFromTitle("tester")).toBe("tester");
    expect(roleKeyFromTitle("Custom Role")).toBeNull();
  });
  it("restores which member answered in which role", () => {
    const turn = {
      userPrompt: "x",
      responses: [
        resp({ agentId: "model:groq/a", role: "Mimar & Sistem Analisti" }),
        resp({ agentId: "model:groq/b", role: "Test & Sentez Lideri" }),
      ],
    };
    const r = rolesFromTurn(turn, base)!;
    expect(r.analyst).toBe("model:groq/a");
    expect(r.tester).toBe("model:groq/b");
    expect(r.coder).toBe("codex");
    expect(r.activeSteps).toEqual(["analyst", "tester"]);
    expect(rolesFromTurn({ userPrompt: "", responses: [resp({ role: "Weird" })] }, base)).toBeNull();
  });
  it("the plan exists only when the last stage produced content", () => {
    expect(synthesisExists([])).toBe(false);
    expect(synthesisExists([{ stage: 1, status: "done", response: { content: "a" } }, { stage: 5, status: "failed", response: { content: "" } }])).toBe(false);
    expect(synthesisExists([{ stage: 1, status: "failed" }, { stage: 5, status: "done", response: { content: "plan" } }])).toBe(true);
  });
});

describe("approval text", () => {
  it("pulls the agent and folder out of the English write detail", () => {
    const d = "OpenAI Codex (codex) will get WRITE access to folder /Users/me/acme; it can edit files and run commands there (flags: exec --full-auto)";
    expect(parseAgentWriteDetail(d)).toEqual({ name: "OpenAI Codex", id: "codex", folder: "/Users/me/acme" });
    expect(parseAgentWriteDetail("Groq · gpt-oss 20B will get WRITE access to folder /var/x; it can edit files and run commands there (Polymind model)")).toEqual({ name: "Groq · gpt-oss 20B", id: "", folder: "/var/x" });
    expect(parseAgentWriteDetail("pnpm test")).toBeNull();
  });
});

describe("history", () => {
  it("formats the file timestamp as a local date", () => {
    expect(formatHistoryTimestamp("2026-12-21_20-00-07", "en-US")).toMatch(/Dec 21, 2026/u);
    expect(formatHistoryTimestamp("garbage", "en-US")).toBe("garbage");
  });
  it("titles a session with the first line of its first task", () => {
    expect(historyTitleFromTurns([{ userPrompt: "\n  Explain   error handling in Rust\nand more", responses: [] }])).toBe("Explain error handling in Rust");
    expect(historyTitleFromTurns([{ userPrompt: "a".repeat(200), responses: [] }], 20)).toHaveLength(20);
    expect(historyTitleFromTurns(undefined)).toBe("");
  });
});

describe("pendingApprovalsOfRun", () => {
  const card = (id: string, runId: string, toolName = "run_tests", command = "[run_tests] npm test") => ({
    id,
    createdAtMs: 1,
    request: { command, toolName, runId, sessionKey: "k" },
  });

  it("keeps the open council cards of the run, without the action prefix", () => {
    const list = [card("a1", "run-1"), card("a2", "run-2"), card("a3", "run-1", "deploy", "[deploy] ./deploy.sh")];
    expect(pendingApprovalsOfRun(list, "run-1")).toEqual([
      { id: "a1", action: "run_tests", detail: "npm test" },
      { id: "a3", action: "deploy", detail: "./deploy.sh" },
    ]);
  });

  it("ignores approvals that are not council actions, duplicates and bad answers", () => {
    expect(pendingApprovalsOfRun([card("b1", "run-1", "bash", "ls"), card("a1", "run-1"), card("a1", "run-1")], "run-1")).toHaveLength(1);
    expect(pendingApprovalsOfRun(null, "run-1")).toEqual([]);
    expect(pendingApprovalsOfRun({ items: [] }, "run-1")).toEqual([]);
    expect(pendingApprovalsOfRun([card("a1", "run-1")], "")).toEqual([]);
  });
});

describe("withRestoredPlan", () => {
  const round = (id: string) => ({ runId: id, prompt: "p", run: emptyRun(id, "discuss") });

  it("puts the server's plan on the last restored turn so Execute Plan is offered again", () => {
    const out = withRestoredPlan([round("r0"), round("r1")], "THE PLAN", true);
    expect(out[1]!.run.plan).toBe("THE PLAN");
    expect(out[1]!.run.planReady).toBe(true);
    expect(out[0]!.run.plan).toBeUndefined();
  });

  it("leaves the turns alone when the last discussion is not a plan", () => {
    const rounds = [round("r0")];
    expect(withRestoredPlan(rounds, "", true)).toBe(rounds);
    expect(withRestoredPlan(rounds, "PLAN", false)).toBe(rounds);
    expect(withRestoredPlan(rounds, null, undefined)).toBe(rounds);
    expect(withRestoredPlan([], "PLAN", true)).toEqual([]);
  });
});

describe("malformed events", () => {
  it("a stage or output event without a response does not throw", () => {
    const run = reduceCouncilEvent(emptyRun("r", "discuss"), { kind: "stageFinished", stage: 1, role: "analyst", status: "failed", error: "boom" });
    expect(run.stages[0]!.status).toBe("failed");
    expect(run.stages[0]!.response?.error).toBe("boom");
    const ex = reduceCouncilEvent(emptyRun("r", "execute"), { kind: "agentOutput", phase: 1, response: null });
    expect(ex.phases[0]!.attempts[0]!.outputs[0]!.success).toBe(false);
  });
  it("keeps the denied flag of an execution output", () => {
    const ex = reduceCouncilEvent(emptyRun("r", "execute"), { kind: "agentOutput", phase: 1, response: { ...resp(), success: false, denied: true } });
    expect(ex.phases[0]!.attempts[0]!.outputs[0]!.status).toBe("denied");
  });
  it("drops a summary without rows and fills missing row fields", () => {
    expect(reduceCouncilEvent(emptyRun("r", "discuss"), { kind: "summary", summary: { title: "x" } }).summary).toBeUndefined();
    const s = reduceCouncilEvent(emptyRun("r", "discuss"), { kind: "summary", summary: { rows: [{ agentId: "a" }, null] } }).summary!;
    expect(s.rows).toHaveLength(1);
    expect(s.rows[0]!.role).toBe("");
    expect(s.rows[0]!.seconds).toBe(0);
  });
  it("maps unknown log levels to info", () => {
    let run = reduceCouncilEvent(emptyRun("r", "execute"), { kind: "message", level: "loud", text: "a" });
    run = reduceCouncilEvent(run, { kind: "message", level: "warning", text: "b" });
    run = reduceCouncilEvent(run, { kind: "message", level: "error", text: "c" });
    expect(run.log.map((l) => l.level)).toEqual(["info", "warn", "error"]);
  });
});

describe("closeRun", () => {
  it("closes a run whose finished event was missed, stopping its working stages", () => {
    const run = reduceCouncilEvent(emptyRun("r", "discuss"), { kind: "stageStarted", stage: 1, total: 5, role: "analyst" });
    const closed = closeRun(run);
    expect(closed.finished?.cancelled).toBe(true);
    expect(closed.stages[0]!.status).toBe("cancelled");
  });
  it("leaves a finished run alone", () => {
    const done = reduceCouncilEvent(emptyRun("r", "discuss"), { kind: "finished", success: true, message: "ok", status: "completed" });
    expect(closeRun(done)).toBe(done);
  });
});

/** No lone half of a surrogate pair (what cutting an emoji in the middle leaves behind). */
const wellFormed = (s: string) =>
  Array.from(s).every((ch) => {
    const c = ch.codePointAt(0)!;
    return c < 0xd800 || c > 0xdfff;
  });

describe("unicode-safe shortening", () => {
  it("never cuts an emoji in half", () => {
    const text = `${"a".repeat(8)}😀😀😀`;
    const out = truncateText(text, 10);
    expect(out).toBe(`${"a".repeat(8)}😀…`);
    expect(wellFormed(out)).toBe(true);
  });
  it("leaves short text alone (an emoji counts as one character)", () => {
    expect(truncateText("😀😀", 2)).toBe("😀😀");
    expect(truncateText("İstanbul", 20)).toBe("İstanbul");
  });
  it("history titles and error lines stay well formed", () => {
    const title = historyTitleFromTurns([{ userPrompt: `${"ş".repeat(88)}🚀🚀🚀`, responses: [] }]);
    expect(wellFormed(title)).toBe(true);
    expect(Array.from(title)).toHaveLength(90);
    const short = classifyError(`Error: ${"x".repeat(199)}🔥🔥`).short;
    expect(wellFormed(short)).toBe(true);
    expect(short.endsWith("…")).toBe(true);
  });
});

describe("Windows drive roots", () => {
  it("keeps the separator of a drive root", () => {
    expect(canonicalFolder("C:\\")).toBe("C:\\");
    expect(canonicalFolder("D:/")).toBe("D:/");
    expect(canonicalFolder("C:\\Users\\me\\")).toBe("C:\\Users\\me");
    expect(sameFolder("C:\\", "c:/")).toBe(true);
  });
});

describe("phaseState of a stopped execution", () => {
  it("a phase that was working when the run was stopped is stopped, not failed", () => {
    let run = reduceCouncilEvent(emptyRun("x", "execute"), { kind: "phaseStarted", phase: 1, name: "code", attempt: 1, maxAttempts: 1 });
    expect(phaseState(run, 1)).toBe("running");
    run = reduceCouncilEvent(run, { kind: "finished", success: false, message: "", status: "cancelled" });
    expect(phaseState(run, 1)).toBe("cancelled");
    expect(phaseState(run, 3)).toBe("pending");
  });
  it("a phase still open when the run failed is failed", () => {
    let run = reduceCouncilEvent(emptyRun("x", "execute"), { kind: "phaseStarted", phase: 1, name: "code", attempt: 1, maxAttempts: 1 });
    run = reduceCouncilEvent(run, { kind: "finished", success: false, message: "boom", status: "failed" });
    expect(phaseState(run, 1)).toBe("failed");
  });
  it("a developer answer that was stopped marks the code phase stopped", () => {
    let run = reduceCouncilEvent(emptyRun("x", "execute"), { kind: "phaseStarted", phase: 1, name: "code", attempt: 1, maxAttempts: 1 });
    run = reduceCouncilEvent(run, {
      kind: "agentOutput",
      phase: 1,
      status: "cancelled",
      response: { agentId: "c", name: "C", role: "coder", success: false, content: "", error: "cancelled", executionTimeSecs: 1, isLimited: false },
    });
    expect(phaseState(run, 1)).toBe("cancelled");
  });
});
