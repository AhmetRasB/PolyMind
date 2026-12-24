// POLYMIND: S2-211 / S2-293. "No mode of its own" stays with the mode it belongs to: after a reload of the list, a session
// event and the answer to a change.
import { describe, expect, it, vi } from "vitest";
import type { GatewaySessionRow } from "../../api/types.ts";
import { createSessionPermissionProjection, showsInheritedMode } from "./session-permission-projection.ts";
import { createSessionCapabilityHarness, sessionsResult } from "./session-capability.test-support.ts";

const KEY = "agent:main:main";
type Row = GatewaySessionRow;
const row = (permissionMode: Row["permissionMode"], permissionModeInherited: boolean, updatedAt = 1): Row =>
  ({ key: KEY, kind: "direct", sessionId: "s", updatedAt, permissionMode, permissionModeInherited }) as Row;

function projection(published?: Row) {
  const roster = {
    requestRevision: 1,
    observations: {
      rowRevision: () => 1,
      inheritRow: (next: Row) => next,
      publishedRow: () => published,
    },
  };
  const gateway = { snapshot: { sessionKey: KEY, assistantAgentId: "main", hello: null } };
  return createSessionPermissionProjection(
    gateway as unknown as Parameters<typeof createSessionPermissionProjection>[0],
    () => roster as unknown as ReturnType<Parameters<typeof createSessionPermissionProjection>[1]>,
  );
}
const shown = (r: Row) => [r.permissionMode, r.permissionModeInherited];

describe("an inherited permission mode", () => {
  it("is shown only when the server says so", () => {
    expect(showsInheritedMode(row("full", true))).toBe(true);
    expect(showsInheritedMode(row("full", false))).toBe(false);
    expect(showsInheritedMode({})).toBe(false);
    expect(showsInheritedMode(undefined)).toBe(false);
  });

  it("is not put back over the same mode the user just chose", () => {
    const p = projection(row("guarded", true));
    const claim = p.claim(KEY, "main", "s");
    expect(claim.confirm(row("guarded", false, 2))).toBe("confirmed");
    // an older list answer arrives late: same mode, but it still says "inherited"
    expect(shown(p.applyRow(row("guarded", true, 1), 1, "main"))).toEqual(["guarded", false]);
    expect(shown(p.observeEventRow(row("guarded", true, 1), undefined, {} as never, "main"))).toEqual(["guarded", false]);
  });

  it("comes back when the user goes back to the default", () => {
    const p = projection(row("full", false));
    expect(p.claim(KEY, "main", "s").confirm(row("guarded", true, 2))).toBe("confirmed");
    expect(shown(p.applyRow(row("full", false, 1), 1, "main"))).toEqual(["guarded", true]);
  });

  it("follows a newer row from the server", () => {
    const p = projection(row("guarded", false));
    p.claim(KEY, "main", "s").confirm(row("guarded", false, 2));
    expect(shown(p.reconcileRow(row("workspace", true, 3), 2, "main"))).toEqual(["workspace", true]);
  });

  it("is taken from the answer to a change, before the list is read again", async () => {
    const list = sessionsResult([row("guarded", true)]);
    const request = vi.fn(async (method: string) => {
      if (method === "sessions.patch") {
        return { ok: true, key: KEY, path: "", entry: row("guarded", false, 2) };
      }
      return method === "sessions.list" ? list : {};
    });
    const { sessions } = createSessionCapabilityHarness(request as never);
    await sessions.refresh();
    const own = () => shown(sessions.state.result!.sessions[0]!);
    expect(own()).toEqual(["guarded", true]);
    await sessions.patch(KEY, { permissionMode: "guarded" }, { deferListRefresh: true });
    expect(own()).toEqual(["guarded", false]);
  });
});
