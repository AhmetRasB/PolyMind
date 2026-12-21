import { describe, expect, it } from "vitest";
import { branchSlug, defaultStartBranch, selectableBranches } from "./logic.ts";

describe("worktrees logic", () => {
  it("makes folder names from branch names", () => {
    expect(branchSlug("feature/Login page")).toBe("feature-login-page");
    expect(branchSlug("  --Fix:Bug!! ")).toBe("fix-bug");
    expect(branchSlug("")).toBe("");
    expect(branchSlug("a".repeat(100))).toHaveLength(64);
  });

  it("starts new branches from the default branch, then the current one", () => {
    const branches = [
      { name: "main", kind: "local" as const },
      { name: "dev", kind: "local" as const },
      { name: "origin/main", kind: "remote" as const },
    ];
    expect(defaultStartBranch({ branches, defaultBranch: "main", headBranch: "dev" })).toBe("main");
    expect(defaultStartBranch({ branches, defaultBranch: "gone", headBranch: "dev" })).toBe("dev");
    expect(defaultStartBranch({ branches, defaultBranch: "x", headBranch: "y" })).toBe("");
  });

  it("lists local branches and remote branches without a local twin", () => {
    const rows = selectableBranches([
      { name: "origin/main", kind: "remote" },
      { name: "origin/topic", kind: "remote" },
      { name: "main", kind: "local" },
    ]);
    expect(rows.map((r) => r.name)).toEqual(["main", "origin/topic"]);
  });
});
