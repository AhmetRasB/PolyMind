import { describe, expect, it } from "vitest";
import { refreshesGrants } from "./change-events.ts";

describe("grant change events (S2-10)", () => {
  it("re-reads the grants after a grant or revoke in another window", () => {
    expect(refreshesGrants("polymind.grants.changed")).toBe(true);
    expect(refreshesGrants("sessions.changed")).toBe(false);
    expect(refreshesGrants("polymind.templates.changed")).toBe(false);
  });
});
