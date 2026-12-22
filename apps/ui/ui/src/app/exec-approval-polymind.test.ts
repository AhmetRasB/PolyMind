import { describe, expect, it } from "vitest";
import { execRequestTitle } from "../components/exec-approval-gate.ts";
import { isPolymindEditTool, parseApprovalRequestedEvent } from "./exec-approval.ts";

describe("isPolymindEditTool", () => {
  it("recognises the file edit tools", () => {
    expect(isPolymindEditTool("edit_file")).toBe(true);
    expect(isPolymindEditTool("write_file")).toBe(true);
  });
  it("leaves other tools alone", () => {
    expect(isPolymindEditTool("run_command")).toBe(false);
    expect(isPolymindEditTool(undefined)).toBe(false);
  });
});

describe("exec request title (S2-132)", () => {
  const payload = (request: Record<string, unknown>) => ({
    id: "a1",
    createdAtMs: 1,
    expiresAtMs: 2,
    request: { command: "brew install ollama", ...request },
  });

  it("keeps the server's title of a local install, so the card shows it", () => {
    const parsed = parseApprovalRequestedEvent("exec.approval.requested", payload({ title: " Install Ollama " }));
    expect(parsed?.request.title).toBe("Install Ollama");
    expect(parsed && execRequestTitle(parsed)).toBe("Install Ollama");
  });

  it("leaves a plain command without a title", () => {
    const parsed = parseApprovalRequestedEvent("exec.approval.requested", payload({ title: "  " }));
    expect(parsed?.request.title).toBeUndefined();
    expect(parsed && execRequestTitle(parsed)).toBeUndefined();
  });
});
