import { describe, expect, it } from "vitest";
import { validateSecretForm, withoutResult } from "./logic.ts";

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
