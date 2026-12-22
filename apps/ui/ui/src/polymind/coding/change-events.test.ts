import { describe, expect, it } from "vitest";
import { refreshesGrants } from "./change-events.ts";

describe("grant change events (S2-10)", () => {
  it("re-reads the grants after a grant or revoke in another window", () => {
    expect(refreshesGrants("polymind.grants.changed")).toBe(true);
    expect(refreshesGrants("sessions.changed")).toBe(false);
    expect(refreshesGrants("polymind.templates.changed")).toBe(false);
  });
});

describe("template and worktree change events (S2-10)", () => {
  it("match the names the server sends (changes.rs)", async () => {
    const { TEMPLATES_CHANGED, WORKTREES_CHANGED } = await import("./change-events.ts");
    expect(TEMPLATES_CHANGED).toBe("polymind.templates.changed");
    expect(WORKTREES_CHANGED).toBe("polymind.worktrees.changed");
  });
});
