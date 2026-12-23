// The server refuses `sessions.delete` for a Main chat, so no menu or bulk action offers it.
import { describe, expect, it, vi } from "vitest";
import { canDeleteSessionRows, isMainSessionRow } from "../../lib/sessions/session-key.ts";
import { EMPTY_SESSION_MENU_DATA, sessionMenuOffersDelete } from "../../components/session-menu-data.ts";
import { sessionMutationGatewayHello } from "../../test-helpers/gateway-methods.ts";
import { createSessionsPageMutations } from "./sessions-page-mutations.ts";

vi.mock("../../components/session-automation-confirm.tsx", () => ({
  confirmWithBoundAutomations: async () => true,
  withBoundAutomationNotice: (options: unknown) => options,
}));

const main = { key: "agent:main:main", sessionId: "m" };
const chat = { key: "agent:main:dashboard:1", sessionId: "c" };
const other = { key: "agent:main:dashboard:2", sessionId: "o" };

describe("the Main chat cannot be deleted", () => {
  it("is recognised for every agent, and only there", () => {
    expect(isMainSessionRow(main, "main")).toBe(true);
    expect(isMainSessionRow({ key: "agent:coder:main" }, "main")).toBe(true);
    expect(isMainSessionRow(chat, "main")).toBe(false);
    expect(isMainSessionRow({ key: "" }, undefined)).toBe(false);
  });

  it("is refused even when it was archived by an older version", () => {
    expect(canDeleteSessionRows([{ ...main, archived: true }], "main")).toBe(false);
    expect(canDeleteSessionRows([{ ...chat, archived: true }], "main")).toBe(true);
    expect(canDeleteSessionRows([chat, main], "main")).toBe(false);
  });

  it("has no Delete in its menu, other chats do", () => {
    const offers = (key?: string) =>
      sessionMenuOffersDelete({
        session: { ...EMPTY_SESSION_MENU_DATA, target: key ? { key } : undefined },
        mainKey: "main",
      });
    expect(offers(chat.key)).toBe(true);
    expect(offers()).toBe(true);
    expect(offers(main.key)).toBe(false);
  });

  it("is left out of a bulk delete", async () => {
    const deleteMany = vi.fn(async () => ({ deleted: [], errors: [], preservedWorktrees: [] }));
    const select = (...rows: (typeof main)[]) => new Map(rows.map((row) => [row.key, row]));
    const state = { selectedSessions: select(main), loading: false };
    const application = {
      gateway: { snapshot: { client: {}, phase: "connected", hello: sessionMutationGatewayHello() } },
      agents: { state: { agentsList: { mainKey: "main" } } },
      agentSelection: { state: { selectedId: "main", scopeId: null } },
      navigation: { snapshot: { sidebarEntries: [] } },
    };
    const mutations = createSessionsPageMutations({
      application,
      state,
      captureScope: () => ({
        context: application,
        gateway: application.gateway,
        sessions: { deleteMany },
      }),
      isCurrent: () => true,
      refresh: async () => {},
      reconcile: () => {},
      onDeleted: () => {},
    } as unknown as Parameters<typeof createSessionsPageMutations>[0]);

    expect(mutations.selectedDeleteDisabledReason()).toMatch(/^The Main chat cannot be/);
    await mutations.deleteSelected();
    expect(deleteMany).not.toHaveBeenCalled();

    state.selectedSessions = select(main, chat, other);
    expect(mutations.selectedDeleteDisabledReason()).toBeUndefined();
    await mutations.deleteSelected();
    expect(deleteMany).toHaveBeenCalledWith([
      expect.objectContaining({ key: chat.key }),
      expect.objectContaining({ key: other.key }),
    ]);
  });
});
