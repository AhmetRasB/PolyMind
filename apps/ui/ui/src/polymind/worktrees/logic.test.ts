import { describe, expect, it } from "vitest";
import { branchSlug, defaultStartBranch, existingBranchFolder, selectableBranches, worktreeError } from "./logic.ts";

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

  it("keeps the base letter of Turkish and accented characters", () => {
    expect(branchSlug("Giriş sayfası")).toBe("giris-sayfasi");
    expect(branchSlug("İçerik/Öneri ÇÜĞ")).toBe("icerik-oneri-cug");
    expect(branchSlug("café")).toBe("cafe");
  });

  it("names the folder of a remote branch after its local twin", () => {
    const rows = [
      { name: "origin/feature/x", kind: "remote" as const },
      { name: "team/y", kind: "local" as const },
    ];
    expect(existingBranchFolder("origin/feature/x", rows)).toBe("feature-x");
    expect(existingBranchFolder("team/y", rows)).toBe("team-y");
    expect(existingBranchFolder("", rows)).toBe("");
  });

  it("recognises the server's fixed worktree errors", () => {
    expect(worktreeError("/a/b-worktrees/x already exists and is not empty.")).toEqual({ key: "errExistsNotEmpty", params: { path: "/a/b-worktrees/x" } });
    expect(worktreeError("Branch 'dev' is already checked out in /r/dev. Pick another branch or create a new one.")).toEqual({
      key: "errBranchInUse",
      params: { branch: "dev", path: "/r/dev" },
    });
    expect(worktreeError("'a b' is not a valid branch name. Use letters, digits")?.key).toBe("errBadBranch");
    expect(worktreeError("'origin/zz' is not a known branch.")?.params).toEqual({ branch: "origin/zz" });
    expect(worktreeError("'nope' is not a known commit or branch.")?.params).toEqual({ ref: "nope" });
    expect(worktreeError("fatal: a branch named 'topic' already exists")?.params).toEqual({ branch: "topic" });
    expect(worktreeError('A run in "Fix it" is still working in this worktree. Stop it first.')?.params).toEqual({ title: "Fix it" });
    expect(worktreeError("anything", "LOCKED")?.key).toBe("errLocked");
    expect(worktreeError("something else entirely")).toBeNull();
  });
});
