import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { localizeErrorValue, serverCodeText, serverDetailCode } from "./server-errors.ts";

const coded = (code: string, message = "server text", extra: Record<string, unknown> = {}) =>
  Object.assign(new Error(message), { details: { code, ...extra } });

describe("shared server detail codes (S2-171, S2-172)", () => {
  const codes = [
    "key_exists",
    "provider_exists",
    "key_empty",
    "key_has_spaces",
    "key_too_long",
    "key_invisible_chars",
    "FILE_NOT_ALLOWED",
    "FILE_TYPE_NOT_OPENABLE",
    "private_network_url",
    "provider_id_reserved",
    "url_has_password",
    "name_hidden_chars",
    "MCP_UNKNOWN_TOOL",
    "APPROVAL_DECISION_NOT_OFFERED",
    "unknown_model",
  ];

  it.each(codes)("%s has its own English and Turkish text, whatever the server wrote", (code: string) => {
    const en = serverCodeText(coded(code, "irrelevant server text"), "en");
    const tr = serverCodeText(coded(code, "irrelevant server text"), "tr");
    expect(en).toBeTruthy();
    expect(tr).toBeTruthy();
    expect(en).not.toBe(tr);
    expect(en).not.toContain("irrelevant");
    expect(tr).not.toContain("irrelevant");
  });

  it("words the key codes the add forms meet", () => {
    expect(serverCodeText(coded("key_exists"), "en")).toMatch(/already exists/);
    expect(serverCodeText(coded("key_exists"), "tr")).toMatch(/zaten var/);
    expect(serverCodeText(coded("provider_exists"), "tr")).toMatch(/sağlayıcı zaten var/);
    expect(serverCodeText(coded("key_too_long"), "en")).toContain("4096");
    expect(serverCodeText(coded("key_invisible_chars"), "tr")).toMatch(/görünmeyen/);
  });

  it("names the refs of unknown_model when the server lists them (settings saves)", () => {
    const e = coded("unknown_model", "model: unknown model a/x, b/y", { refs: ["a/x", "b/y"] });
    expect(serverCodeText(e, "en")).toBe("Polymind does not know these models: a/x, b/y. Pick models from the list.");
    expect(serverCodeText(e, "tr")).toBe("Polymind bu modelleri tanımıyor: a/x, b/y. Listeden model seçin.");
    // without refs (channels) a plain sentence
    expect(serverCodeText(coded("unknown_model"), "en")).toMatch(/^That model is not known/);
    // a huge echoed ref is clipped
    const long = serverCodeText(coded("unknown_model", "", { refs: ["m".repeat(5000)] }), "en") ?? "";
    expect(long.length).toBeLessThan(600);
  });

  it("leaves unknown codes and plain errors to the caller", () => {
    expect(serverCodeText(coded("something_else"), "en")).toBeNull();
    expect(serverCodeText(new Error("plain"), "en")).toBeNull();
    expect(serverCodeText(null, "en")).toBeNull();
    expect(serverDetailCode({ details: { code: 3 } })).toBeNull();
    expect(serverDetailCode(coded("x"))).toBe("x");
  });

  it("localizeErrorValue uses the code first, in the UI language", () => {
    locale.value = "tr";
    expect(localizeErrorValue(coded("FILE_NOT_ALLOWED", "this file cannot be used"))).toMatch(/^Bu dosya kullanılamaz/);
    locale.value = "en";
    expect(localizeErrorValue(coded("FILE_TYPE_NOT_OPENABLE", "Buradan yalnızca"))).toMatch(/^Only documents/);
  });
});
