// S2-24: the empty approval history does not promise a 30-day window the server does not keep (it keeps the newest
// 300 rows, crates/pm-ui-server approvals.rs HISTORY_MAX).
import { describe, expect, it } from "vitest";
import { t } from "../../i18n/index.ts";
import { registerApprovalsEnglish } from "../../i18n/locales/en-approvals.ts";

registerApprovalsEnglish();

describe("approval history wording", () => {
  it("names no retention period", () => {
    expect(t("approvalHistory.empty")).toBe("No resolved approvals yet.");
  });
});
