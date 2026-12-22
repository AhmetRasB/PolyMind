import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { branchKeptError, isUnbornHead, worktreeError } from "./logic.ts";
import { tw } from "./strings.ts";

/** The server's fixed sentence for each code (crates/pm-ui-server/src/methods/feat_system.rs). */
const SERVER: [code: string, message: string][] = [
  ["GIT_FAILED", "git could not do this."],
  ["GIT_TIMEOUT", "git took too long"],
  ["git_timeout", "git took too long"],
  ["GIT_MISSING", "git is not installed or not on the PATH"],
  ["PERMISSION", "git could not write there: permission denied."],
  ["GIT_BUSY", "Another git command is running in this repository. Try again in a moment."],
  ["UNKNOWN_REF", "git does not know that branch or commit."],
  ["EXISTS", "That folder or branch already exists."],
  ["CANNOT_CREATE", "Cannot create the folder /r/x-worktrees."],
  ["MAIN_CHECKOUT", "The main checkout of a repository cannot be removed here."],
  ["PICK_BRANCH", "Pick either an existing branch to check out or a new branch name."],
  ["BRANCH_IN_USE", "That branch is already checked out in another folder."],
  ["folder_gone", "The folder does not exist any more."],
];

describe("worktree server codes", () => {
  it("gives every new code an English and a Turkish text", () => {
    for (const [code, message] of SERVER) {
      const known = worktreeError(message, code);
      expect(known, code).not.toBeNull();
      locale.value = "en";
      const en = tw(known!.key, known!.params);
      locale.value = "tr";
      const tr = tw(known!.key, known!.params);
      locale.value = "en";
      expect(en, code).not.toMatch(/\{\w+\}/);
      expect(tr, code).not.toMatch(/\{\w+\}/);
      expect(tr, code).not.toBe(en);
    }
  });

  it("keeps the folder of CANNOT_CREATE", () => {
    expect(worktreeError("Cannot create the folder /r/x-worktrees.", "CANNOT_CREATE")).toEqual({
      key: "errCannotCreate",
      params: { path: "/r/x-worktrees" },
    });
  });

  it("still reads values from the message before falling back to the code", () => {
    expect(worktreeError("A branch named 'topic' already exists.", "BRANCH_EXISTS")).toEqual({
      key: "errBranchExists",
      params: { branch: "topic" },
    });
    expect(worktreeError("Branch 'dev' is already checked out in /r/dev. Pick another branch or create a new one.", "BRANCH_IN_USE")?.key).toBe(
      "errBranchInUse",
    );
  });

  it("explains a kept branch from branchErrorCode", () => {
    expect(branchKeptError("The branch is not fully merged, so it was kept.", "BRANCH_NOT_MERGED")?.key).toBe("branchNotMerged");
    expect(branchKeptError("anything", "BRANCH_NOT_MERGED")?.key).toBe("branchNotMerged");
    expect(branchKeptError("git could not do this.", "GIT_FAILED")?.key).toBe("errGitFailed");
    expect(branchKeptError("git took too long", "GIT_TIMEOUT")?.key).toBe("errGitTimeout");
    locale.value = "tr";
    expect(tw("branchNotMerged")).toContain("birleştirilmemiş");
    locale.value = "en";
  });

  it("leaves unknown codes to the server's text", () => {
    expect(worktreeError("something new", "SOMETHING_NEW")).toBeNull();
  });

  it("does not show the all-zero head of a repository without commits", () => {
    expect(isUnbornHead("00000000")).toBe(true);
    expect(isUnbornHead("0000000000000000000000000000000000000000")).toBe(true);
    expect(isUnbornHead("0a1b2c3d")).toBe(false);
    expect(isUnbornHead("")).toBe(false);
    locale.value = "tr";
    expect(tw("noCommitsYet")).toBe("henüz commit yok");
    locale.value = "en";
    expect(tw("noCommitsYet")).toBe("no commits yet");
  });
});
