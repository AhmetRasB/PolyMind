// S2-36 and S2-107: where "Back to app" goes, and which chat replaces one that cannot be opened.
import { describe, expect, it, vi } from "vitest";
import { ShellNavigationOwner, type ShellNavigationHost } from "./app-shell-navigation.ts";

function setup(activeSessionKey: string, agents: string[], selectedId = "main") {
  const navigate = vi.fn();
  const replace = vi.fn();
  const context = {
    basePath: "",
    navigate,
    replace,
    agents: {
      state: {
        agentsList: { defaultId: "main", mainKey: "main", scope: "per-sender", agents: agents.map((id) => ({ id })) },
      },
    },
    agentSelection: { state: { selectedId }, set: vi.fn(), setScope: vi.fn(), select: vi.fn() },
    chatSubmissions: { creation: null },
    placementStartup: { get: () => null },
    gateway: {
      snapshot: { phase: "connected", client: null, hello: null, assistantAgentId: "main" },
      setSessionKey: vi.fn(),
    },
    sessions: { state: { result: null }, presentation: { result: null }, deletionState: () => undefined },
  };
  const host = {
    context,
    activeSessionKey,
    routeState: { routeId: "chat", location: { pathname: "/chat", search: "", hash: "" } },
    lastWorkspaceLocation: null,
    firstUse: false,
    didConsiderNativeRouteRestore: true,
    settingsSearchQuery: "",
    closeNavDrawer: vi.fn(),
    ensureAgentsList: vi.fn(),
  } as unknown as ShellNavigationHost;
  return { owner: new ShellNavigationOwner(host), host, navigate, replace };
}

describe("leaving Settings", () => {
  it("returns to the page that was open before Settings", () => {
    const { owner, host, navigate } = setup("agent:main:main", ["main"]);
    host.lastWorkspaceLocation = { routeId: "chat", pathname: "/chat/main/abc", search: "", hash: "" };
    owner.exitSettings();
    expect(navigate).toHaveBeenCalledWith("chat", { pathname: "/chat/main/abc", search: "", hash: "" });
  });

  it("opens the last chat when the app was started inside Settings", () => {
    const { owner, navigate } = setup("agent:writer:main", ["main", "writer"]);
    owner.exitSettings();
    expect(navigate).toHaveBeenCalledWith("chat", expect.objectContaining({ pathname: "/chat/writer" }));
  });
});

describe("replaceChatWithCurrentSession", () => {
  it("keeps the last chat of an agent that exists", () => {
    const { owner, replace } = setup("agent:writer:main", ["main", "writer"]);
    owner.replaceChatWithCurrentSession();
    expect(replace).toHaveBeenCalledWith("chat", expect.objectContaining({ pathname: "/chat/writer" }));
  });

  it("opens the default agent when the agent of the last chat was deleted", () => {
    const { owner, replace } = setup("agent:gone:main", ["main"], "gone");
    owner.replaceChatWithCurrentSession();
    expect(replace).toHaveBeenCalledWith("chat", expect.objectContaining({ pathname: "/chat/main" }));
  });
});
