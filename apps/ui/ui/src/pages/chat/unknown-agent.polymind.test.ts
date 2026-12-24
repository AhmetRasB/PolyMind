// S2-107: a link to an agent that does not exist shows a not-found page instead of an empty chat.
import { describe, expect, it, vi } from "vitest";
import { loadChatRoute } from "./route-loader.ts";
import { isUnknownAgent } from "./route-loader-session-reference.ts";

type Agent = { id: string };
type Options = {
  held?: Agent[] | null;
  server?: Agent[] | null;
  phase?: string;
  pendingAgent?: Agent;
};

function setup({ held = [{ id: "main" }], server = held, phase = "connected", pendingAgent }: Options = {}) {
  const list = (agents: Agent[]) => ({ defaultId: "main", mainKey: "main", scope: "per-sender", agents });
  const state = { agentsList: held && list(held), pendingAgent };
  const read = async () => {
    if (server) {
      state.agentsList = list(server);
    }
    return server && state.agentsList;
  };
  const refreshList = vi.fn(read);
  const ensureList = vi.fn(async () => state.agentsList ?? (await read()));
  const request = vi.fn(async () => ({ ok: false }));
  const context = {
    basePath: "",
    agents: { state, ensureList, refreshList },
    agentSelection: { state: { selectedId: "main" } },
    gateway: {
      snapshot: { phase, client: { request }, hello: null, assistantAgentId: "main" },
      subscribe: () => () => undefined,
    },
    sessions: {
      state: { result: null },
      presentation: { result: null },
      whenCachedRosterSettled: async () => undefined,
    },
  } as unknown as Parameters<typeof loadChatRoute>[0];
  return { context, refreshList, ensureList };
}

const open = (context: Parameters<typeof loadChatRoute>[0], pathname: string, face: "chat" | "dashboard") =>
  loadChatRoute(context, { pathname, search: "", hash: "" }, face, new AbortController().signal);

describe("chat links to an unknown agent", () => {
  it("/chat/does-not-exist and /dashboard/zzz are not found, with a way to a real chat", async () => {
    for (const [pathname, face] of [
      ["/chat/does-not-exist", "chat"],
      ["/dashboard/zzz", "dashboard"],
      ["/chat/does-not-exist/main", "chat"],
    ] as const) {
      const data = await open(setup().context, pathname, face);
      expect(data, pathname).toMatchObject({ kind: "missing-session", missingAgent: true, face });
      expect((data as { currentSessionHref: string }).currentSessionHref, pathname).toMatch(/^\/chat\/main/u);
    }
  });

  it("opens the chat of an agent that exists", async () => {
    const { context } = setup({ held: [{ id: "main" }, { id: "writer" }] });
    expect(await open(context, "/chat/writer", "chat")).toMatchObject({
      kind: "session",
      sessionKey: "agent:writer:main",
    });
    expect(await open(context, "/chat/main", "chat")).toMatchObject({ kind: "session" });
  });
});

describe("isUnknownAgent", () => {
  it("asks the server once more before it says an agent is unknown", async () => {
    const fresh = setup({ held: [{ id: "main" }], server: [{ id: "main" }, { id: "new-one" }] });
    expect(await isUnknownAgent(fresh.context, "new-one")).toBe(false);
    expect(fresh.refreshList).toHaveBeenCalledTimes(1);
    const first = setup({ held: null, server: [{ id: "main" }] });
    expect(await isUnknownAgent(first.context, "zzz")).toBe(true);
    expect(first.refreshList).not.toHaveBeenCalled();
  });

  it("does not call an agent unknown while the list cannot be read", async () => {
    expect(await isUnknownAgent(setup({ held: null, server: null }).context, "zzz")).toBe(false);
    expect(await isUnknownAgent(setup({ phase: "reconnecting" }).context, "zzz")).toBe(false);
  });

  it("knows the default agent and one that is being created without asking", async () => {
    const { context, ensureList } = setup({ held: null, pendingAgent: { id: "bot-1" } });
    expect(await isUnknownAgent(context, "main")).toBe(false);
    expect(await isUnknownAgent(context, "bot-1")).toBe(false);
    expect(ensureList).not.toHaveBeenCalled();
  });
});
