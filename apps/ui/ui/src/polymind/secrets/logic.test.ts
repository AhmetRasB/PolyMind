import { describe, expect, it } from "vitest";
import { cleanSecretValue, hasKey, knownServerCode, knownServerError, secretSetParams, validateSecretForm, withoutResult } from "./logic.ts";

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
    expect(validateSecretForm({ ...base, label: "kişisel" })).toBeNull();
    expect(validateSecretForm({ ...base, label: "ş".repeat(40) })).toBeNull();
    expect(validateSecretForm({ ...base, label: "😀".repeat(40) })).toBeNull();
    expect(validateSecretForm({ ...base, label: "wo\u200brk" })).toBe("dlgLabelBad");
    expect(validateSecretForm({ ...base, label: "\u202ekrow" })).toBe("dlgLabelBad");
    expect(validateSecretForm({ ...base, label: "\u3164" })).toBe("dlgLabelBad");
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

describe("secrets server codes (S2-171, S2-92)", () => {
  it("maps the key codes to the page's own translated messages", () => {
    expect(knownServerCode("key_exists")).toBe("dlgLabelTaken");
    expect(knownServerCode("key_label_invalid")).toBe("dlgLabelBad");
    expect(knownServerCode("key_too_long")).toBe("dlgValueLong");
    expect(knownServerCode("key_invisible_chars")).toBe("dlgValueChars");
    expect(knownServerCode("key_not_ascii")).toBe("dlgValueChars");
    expect(knownServerCode("key_has_spaces")).toBe("dlgValueSpace");
    expect(knownServerCode("key_empty")).toBe("dlgValuePh");
    expect(knownServerCode("not_found", "replace")).toBe("dlgReplaceGone");
    expect(knownServerCode("not_found")).toBe("keyGone");
    expect(knownServerCode("other")).toBeNull();
    expect(knownServerCode(null)).toBeNull();
  });

  it("Add sends isNew and Replace sends replace", () => {
    expect(secretSetParams("add", "openai", " work ", "sk")).toEqual({ provider: "openai", apiKey: "sk", label: "work", isNew: true });
    expect(secretSetParams("add", "openai", "", "sk")).toEqual({ provider: "openai", apiKey: "sk", isNew: true });
    expect(secretSetParams("replace", "openai", "work", "sk")).toEqual({ provider: "openai", apiKey: "sk", label: "work", replace: true });
  });
});
