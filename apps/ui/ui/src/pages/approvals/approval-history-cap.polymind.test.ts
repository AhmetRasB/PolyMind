// S2-23: the approval history says when it shows the whole kept history (the server keeps the newest 300).
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { t } from "../../i18n/index.ts";
import { registerApprovalsEnglish } from "../../i18n/locales/en-approvals.ts";
import { APPROVAL_HISTORY_KEPT, approvalHistoryCapNote } from "./approval-history-cap.ts";

registerApprovalsEnglish();

describe("approval history cap (S2-23)", () => {
  it("shows the note only at the end of a full history", () => {
    expect(approvalHistoryCapNote(300, false)).toBe(APPROVAL_HISTORY_KEPT);
    expect(approvalHistoryCapNote(300, true)).toBeNull();
    expect(approvalHistoryCapNote(42, false)).toBeNull();
  });

  it("matches the server's limit and has text", () => {
    const server = readFileSync(
      new URL("../../../../../../crates/pm-ui-server/src/methods/approvals.rs", import.meta.url),
      "utf8",
    );
    expect(server).toMatch(new RegExp(`const HISTORY_MAX: usize = ${APPROVAL_HISTORY_KEPT};`));
    expect(t("approvalHistory.capped", { count: "300" })).toBe(
      "Only the newest 300 resolved approvals are kept.",
    );
    const page = readFileSync(new URL("./approvals-page.tsx", import.meta.url), "utf8");
    expect(page).toContain('t("approvalHistory.capped", { count: String(kept) })');
  });
});
