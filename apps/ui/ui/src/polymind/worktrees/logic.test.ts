import { describe, expect, it } from "vitest";
import { badBranchName, branchSlug, defaultStartBranch, existingBranchFolder, selectableBranches, validFolderName, worktreeError, branchKeptKey } from "./logic.ts";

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

  it("checks folder names the way the server does", () => {
    expect(validFolderName("feature-x_1.2")).toBe(true);
    expect(validFolderName("")).toBe(false);
    expect(validFolderName(".hidden")).toBe(false);
    expect(validFolderName("giriş")).toBe(false);
    expect(validFolderName("a b")).toBe(false);
    expect(validFolderName("a/b")).toBe(false);
    expect(validFolderName("a".repeat(64))).toBe(true);
    expect(validFolderName("a".repeat(65))).toBe(false);
    // every slug the page suggests is accepted
    for (const name of ["feature/Login page", "Giriş sayfası", "  --Fix:Bug!! ", "x".repeat(70) + "-y"]) {
      const slug = branchSlug(name);
      expect(slug === "" || validFolderName(slug)).toBe(true);
    }
  });

  it("spots branch names git always refuses, and nothing else", () => {
    for (const bad of ["feature/Giriş sayfası", "a..b", "a~1", "a^", "x:y", "what?", "a*", "a[1]", "a\\b", "-x", "@", "a@{1}", "a/", "/a", "a//b", "a/.b", "a.lock", "a.", "tab\tname"]) {
      expect(badBranchName(bad), bad).toBe(true);
    }
    for (const good of ["", "main", "feature/login-page", "fix/giriş", "release-1.2", "user@host", "a.b/c_d"]) {
      expect(badBranchName(good), good).toBe(false);
    }
  });
  it("words the plain server and git errors too", () => {
    expect(worktreeError("name required")?.key).toBe("errNameRequired");
    expect(worktreeError("The worktree folder must not contain '..'.", "BAD_PATH")?.key).toBe("errBadPath");
    expect(worktreeError("gateway not connected")?.key).toBe("errOffline");
    expect(worktreeError("The folder does not exist any more: /x")?.key).toBe("errFolderGone");
    expect(worktreeError("'HEAD' is not a known commit or branch.")?.key).toBe("errNoCommits");
    expect(branchKeptKey("error: The branch 'x' is not fully merged.")).toBe("branchNotMerged");
    expect(branchKeptKey("something else")).toBeNull();
  });
});
