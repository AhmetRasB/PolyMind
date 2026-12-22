import { describe, expect, it } from "vitest";
import { cleanSecretValue, hasKey, knownServerError, validateSecretForm, withoutResult } from "./logic.ts";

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

  it("refuses keys with inner whitespace or that are too long, each with its own message", () => {
    expect(validateSecretForm({ ...base, value: "sk-a bc" })).toBe("dlgValueSpace");
    expect(validateSecretForm({ ...base, value: "sk-a\nbc" })).toBe("dlgValueSpace");
    expect(validateSecretForm({ ...base, value: "x".repeat(4097) })).toBe("dlgValueLong");
    expect(validateSecretForm({ ...base, value: "x".repeat(4096) })).toBeNull();
  });

  it("counts the length in UTF-8 bytes and treats NEL as a space, like the server", () => {
    // 3000 Cyrillic characters are 6000 bytes: too long, not "contains spaces".
    expect(validateSecretForm({ ...base, value: "ключ".repeat(750) })).toBe("dlgValueLong");
    expect(validateSecretForm({ ...base, value: "sk-a\u0085bc" })).toBe("dlgValueSpace");
    expect(validateSecretForm({ ...base, value: "sk-a\u00a0bc" })).toBe("dlgValueSpace");
  });

  it("refuses keys that are not printable ASCII", () => {
    expect(validateSecretForm({ ...base, value: "ключ" })).toBe("dlgValueChars");
    expect(validateSecretForm({ ...base, value: "🔑🔑🔑🔑" })).toBe("dlgValueChars");
    expect(validateSecretForm({ ...base, value: "sk-é" })).toBe("dlgValueChars");
  });

  it("drops invisible characters a paste carries", () => {
    expect(cleanSecretValue("\ufeffsk-a\u200bbc\u2060 ")).toBe("sk-abc");
    expect(validateSecretForm({ ...base, value: "sk\u200b-abc" })).toBeNull();
    expect(validateSecretForm({ ...base, value: "\u200b\u200b" })).toBe("dlgValuePh");
  });

  it("checks the label like the server does", () => {
    expect(validateSecretForm({ ...base, label: "my key_2.b-c" })).toBeNull();
    expect(validateSecretForm({ ...base, label: "env" })).toBe("dlgLabelBad");
    expect(validateSecretForm({ ...base, label: "ENV" })).toBe("dlgLabelBad");
    expect(validateSecretForm({ ...base, label: "anahtar-ş" })).toBe("dlgLabelBad");
    expect(validateSecretForm({ ...base, label: "a/b" })).toBe("dlgLabelBad");
    expect(validateSecretForm({ ...base, label: "x".repeat(41) })).toBe("dlgLabelBad");
  });

  it("does not let Add overwrite an existing key, while Replace may", () => {
    expect(validateSecretForm({ ...base, label: "work" })).toBe("dlgLabelTaken");
    expect(validateSecretForm({ ...base, label: " work " })).toBe("dlgLabelTaken");
    expect(validateSecretForm({ ...base, mode: "replace", label: "work" })).toBeNull();
  });

  it("refuses a Replace whose key was deleted meanwhile", () => {
    expect(validateSecretForm({ ...base, mode: "replace", label: "gone" })).toBe("dlgReplaceGone");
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
    expect(knownServerError("that does not look like an API key (no spaces or line breaks allowed)")).toBe("dlgValueSpace");
    expect(knownServerError("invalid params: label may use letters, digits, space, '-', '_' and '.' (max 40)")).toBe("dlgLabelBad");
    expect(knownServerError("CLI providers use their own sign-in; Polymind never stores their credentials")).toBe("dlgCliProvider");
    expect(knownServerError("apiKey required")).toBe("dlgValuePh");
  });

  it("maps connection loss and an already deleted key", () => {
    expect(knownServerError("gateway not connected")).toBe("offline");
    expect(knownServerError("Not connected")).toBe("offline");
    expect(knownServerError("not found: key 'key-1' of 'fireworks'")).toBe("keyGone");
  });

  it("leaves other errors alone", () => {
    expect(knownServerError("keychain is locked")).toBeNull();
    expect(knownServerError("")).toBeNull();
  });
});

describe("hasKey", () => {
  const listing = { providers: [{ provider: "groq", keys: [{ label: "key-1" }] }] };
  it("tells whether a key is still listed", () => {
    expect(hasKey(listing, "groq", "key-1")).toBe(true);
    expect(hasKey(listing, "groq", "key-2")).toBe(false);
    expect(hasKey(listing, "other", "key-1")).toBe(false);
    expect(hasKey(null, "groq", "key-1")).toBe(true);
  });
});
