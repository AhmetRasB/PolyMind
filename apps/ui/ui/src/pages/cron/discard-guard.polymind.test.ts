// S2-21: leaving the automation editor with unsaved edits asks "Discard unsaved changes?" first.
import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import { createCronDiscardGuard } from "./discard-guard.ts";

describe("automation editor discard guard (S2-21)", () => {
  it("leaves at once when nothing was edited", async () => {
    const confirm = vi.fn(async () => true);
    const leave = vi.fn();
    await createCronDiscardGuard(() => false, confirm)(leave);
    expect(confirm).not.toHaveBeenCalled();
    expect(leave).toHaveBeenCalledTimes(1);
  });

  it("asks with edits, and stays when the user keeps editing", async () => {
    const leave = vi.fn();
    await createCronDiscardGuard(() => true, async () => false)(leave);
    expect(leave).not.toHaveBeenCalled();
    await createCronDiscardGuard(() => true, async () => true)(leave);
    expect(leave).toHaveBeenCalledTimes(1);
  });

  it("opens one dialog for a double click or a second Esc", async () => {
    let answer!: (ok: boolean) => void;
    const confirm = vi.fn(() => new Promise<boolean>((resolve) => (answer = resolve)));
    const leave = vi.fn();
    const guard = createCronDiscardGuard(() => true, confirm);
    const first = guard(leave);
    await guard(leave);
    expect(confirm).toHaveBeenCalledTimes(1);
    answer(true);
    await first;
    expect(leave).toHaveBeenCalledTimes(1);
  });

  it("guards Cancel, Back and the create form's Cancel on the page", () => {
    const page = readFileSync(new URL("./cron-page.tsx", import.meta.url), "utf8");
    expect(page).toContain("createCronDiscardGuard(() => props.page.hasUnsavedEdits())");
    expect(page).toMatch(/onClosePanel=\{\(\) =>\s*void leaveEditor\(/);
    expect(page).toContain("onCancelEdit={() => void leaveEditor(() => viewProps().onCancelEdit())}");
    const state = readFileSync(new URL("./cron-page-state.ts", import.meta.url), "utf8");
    // a new automation counts as edited only after the user changed it, not when it opens prefilled
    expect(state).toContain("createEdited = false; // a prefilled form is not an edit");
    expect(state).toMatch(/hasUnsavedEdits: \(\) =>\s*cron\.cronEditingJob \? cron\.cronFormEdited : cron\.cronCreateOpen && createEdited/);
  });
});
