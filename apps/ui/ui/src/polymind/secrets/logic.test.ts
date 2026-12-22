import { describe, expect, it } from "vitest";
import { knownServerError, validateSecretForm, withoutResult } from "./logic.ts";

const base = { mode: "add" as const, provider: "openai", label: "", value: "sk-abc", existingLabels: ["key-1", "work"] };

describe("validateSecretForm", () => {
  it("accepts a plain key with no label", () => {
    expect(validateSecretForm(base)).toBeNull();
    expect(validateSecretForm({ ...base, value: "  sk-abc  " })).toBeNull();
  });

  it("needs a provider and a value", () => {
    expect(validateSecretForm({ ...base, provider: "" })).toBe("dlgPickProvider");
    expect(validateSecretForm({ ...base, value: "   " })).toBe("dlgValuePh");
  });

  it("refuses keys with inner whitespace or that are too long", () => {
    expect(validateSecretForm({ ...base, value: "sk-a bc" })).toBe("dlgValueBad");
    expect(validateSecretForm({ ...base, value: "sk-a\nbc" })).toBe("dlgValueBad");
    expect(validateSecretForm({ ...base, value: "x".repeat(4097) })).toBe("dlgValueBad");
    expect(validateSecretForm({ ...base, value: "x".repeat(4096) })).toBeNull();
  });

  it("counts the length in UTF-8 bytes and treats NEL as a space, like the server", () => {
    // 2048 two-byte characters are 4096 bytes: allowed; one more byte is not.
    expect(validateSecretForm({ ...base, value: "é".repeat(2048) })).toBeNull();
    expect(validateSecretForm({ ...base, value: "é".repeat(2048) + "x" })).toBe("dlgValueBad");
    expect(validateSecretForm({ ...base, value: "sk-a\u0085bc" })).toBe("dlgValueBad");
    expect(validateSecretForm({ ...base, value: "sk-a\u00a0bc" })).toBe("dlgValueBad");
  });

  it("checks the label like the server does", () => {
    expect(validateSecretForm({ ...base, label: "my key_2.b-c" })).toBeNull();
    expect(validateSecretForm({ ...base, label: "env" })).toBe("dlgLabelBad");
    expect(validateSecretForm({ ...base, label: "anahtar-ş" })).toBe("dlgLabelBad");
    expect(validateSecretForm({ ...base, label: "a/b" })).toBe("dlgLabelBad");
    expect(validateSecretForm({ ...base, label: "x".repeat(41) })).toBe("dlgLabelBad");
  });

  it("does not let Add overwrite an existing key, while Replace may", () => {
    expect(validateSecretForm({ ...base, label: "work" })).toBe("dlgLabelTaken");
    expect(validateSecretForm({ ...base, label: " work " })).toBe("dlgLabelTaken");
    expect(validateSecretForm({ ...base, mode: "replace", label: "work" })).toBeNull();
  });
});

describe("withoutResult", () => {
  it("drops one provider's result", () => {
    expect(withoutResult({ a: 1, b: 2 }, "a")).toEqual({ b: 2 });
    const same = { b: 2 };
    expect(withoutResult(same, "a")).toBe(same);
  });
});

describe("knownServerError", () => {
  it("maps the refusals of polymind.keys.add to translated messages", () => {
    expect(knownServerError("that does not look like an API key (no spaces or line breaks allowed)")).toBe("dlgValueBad");
    expect(knownServerError("invalid params: label may use letters, digits, space, '-', '_' and '.' (max 40)")).toBe("dlgLabelBad");
    expect(knownServerError("CLI providers use their own sign-in; Polymind never stores their credentials")).toBe("dlgCliProvider");
    expect(knownServerError("apiKey required")).toBe("dlgValuePh");
  });

  it("leaves other errors alone", () => {
    expect(knownServerError("keychain is locked")).toBeNull();
    expect(knownServerError("")).toBeNull();
  });
});
