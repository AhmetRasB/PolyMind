// S2-05: git and OS errors get a translated headline; the raw text is folded under it, never the headline itself.
import { describe, expect, it, vi } from "vitest";

const locale = { value: "tr" };
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));
const shown: Array<{ message: unknown; description?: string }> = [];
vi.mock("../../lib/toast.ts", () => ({ showToast: (t: { message: unknown; description?: string }) => void shown.push(t) }));

import { errorToastParts, showErrorToast } from "./error-toast.ts";

describe("IDE error toasts (S2-05)", () => {
  it("a known server error is one translated line", () => {
    locale.value = "tr";
    expect(errorToastParts("tree.restoreFailed", new Error("trash item not found"))).toEqual({
      headline: "Geri getirilemedi: Bu öğe artık Polymind çöp kutusunda değil.",
      raw: null,
    });
  });

  it("an unknown git or OS message gets a translated headline and is kept as the folded detail", () => {
    locale.value = "tr";
    const raw = "fatal: unable to write new index file: Permission denied (os error 13)";
    const p = errorToastParts("review.revertFailed", new Error(raw));
    expect(p.raw).toBe(raw);
    expect(p.headline).not.toContain("fatal");
    expect(p.headline).toContain("sistem bir hata bildirdi");
    locale.value = "en";
    expect(errorToastParts("review.revertFailed", new Error(raw)).headline).toContain("the system reported an error");
  });

  it("an empty message still says something", () => {
    locale.value = "en";
    expect(errorToastParts("save.failed", new Error("")).headline).toContain("Something went wrong.");
  });

  it("without a DOM the raw text goes to the toast's second line", () => {
    locale.value = "en";
    shown.length = 0;
    showErrorToast("tree.deleteFailed", new Error("EBUSY: resource busy or locked"));
    expect(shown[0]?.description).toBe("EBUSY: resource busy or locked");
    expect(String(shown[0]?.message)).not.toContain("EBUSY");
  });
});
