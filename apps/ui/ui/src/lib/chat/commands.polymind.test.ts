import { describe, expect, it } from "vitest";
import { buildFallbackSlashCommands, buildSlashCommandsFromEntries, getSlashCommandDescription } from "./commands.ts";

const names = (list: { name: string }[]) => list.map((c) => c.name);

describe("Polymind slash commands", () => {
  it("hides the OpenClaw leftovers the engine cannot run", () => {
    const local = names(buildFallbackSlashCommands());
    for (const gone of ["status", "whoami", "models", "openclaw", "restart", "tts", "usage", "elevated", "think", "fast", "verbose", "reset", "redirect", "steer", "agents", "context", "tools"]) {
      expect(local).not.toContain(gone);
    }
  });
  it("keeps the ones the UI really executes", () => {
    const list = buildFallbackSlashCommands();
    const local = list.filter((c) => c.executeLocal).map((c) => c.name);
    for (const keep of ["plan", "act", "new", "clear", "model", "help", "stop"]) {
      expect(local).toContain(keep);
    }
  });
  it("sends /compact and the engine's own commands to the server as text", () => {
    const list = buildSlashCommandsFromEntries([
      { name: "compact", description: "Summarize older turns", source: "native", scope: "text", acceptsArgs: true, category: "session" },
      { name: "review", description: "Review", source: "native", scope: "text", acceptsArgs: true, category: "session" },
      { name: "plan", description: "Plan", source: "native", scope: "text", acceptsArgs: true, category: "session" },
    ] as never);
    const compact = list.find((c) => c.name === "compact");
    expect(compact?.executeLocal).toBe(false);
    expect(list.find((c) => c.name === "review")?.executeLocal).toBe(false);
    // /plan stays the local one (it drives the Plan | Act switch)
    expect(list.filter((c) => c.name === "plan")).toHaveLength(1);
    expect(list.find((c) => c.name === "plan")?.executeLocal).toBe(true);
  });
  it("describes commands from the Polymind dictionary", () => {
    const plan = buildFallbackSlashCommands().find((c) => c.name === "plan")!;
    expect(getSlashCommandDescription(plan)).toMatch(/Plan mode/);
  });
});
