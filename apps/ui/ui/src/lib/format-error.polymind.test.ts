// S2-132, S2-31: Polymind server errors with a known detail code are worded in the UI language on every screen.
import { describe, expect, it, vi } from "vitest";

const locale = { value: "en" };
vi.mock("./reactive/i18n.ts", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  getLocale: () => locale.value,
}));

const { formatUiError } = await import("./format-error.ts");

function coded(code: string, message: string): Error {
  return Object.assign(new Error(message), { details: { code } });
}

describe("formatUiError with chat server codes", () => {
  it("words a protected Main session in English and Turkish", () => {
    const error = coded("main_session_protected", "the main session cannot be archived");
    locale.value = "en";
    expect(formatUiError(error)).toBe("The Main chat cannot be archived. New work lands there.");
    locale.value = "tr";
    expect(formatUiError(error)).toBe("Ana sohbet arşivlenemez. Yeni işler oraya gelir.");
  });

  it("words the other detail codes instead of the server's English text", () => {
    locale.value = "tr";
    expect(formatUiError(coded("session_not_found", "session not found: abc"))).toMatch(/^Bu sohbet artık yok/u);
    for (const code of [
      "attachment_too_large",
      "attachment_invalid",
      "attachment_store_failed",
      "unknown_model",
      "malformed_request",
      "device_revoked",
      "message_empty",
    ]) {
      const text = formatUiError(coded(code, "server english text"));
      expect(text, code).not.toBe("server english text");
      expect(text, code).not.toBe("");
    }
    expect(formatUiError(coded("attachment_too_many", "at most 8 attachments"))).toContain("8");
  });

  it("keeps the server's text for an unknown code", () => {
    locale.value = "en";
    expect(formatUiError(coded("something_new", "plain server text"))).toBe("plain server text");
  });
});
