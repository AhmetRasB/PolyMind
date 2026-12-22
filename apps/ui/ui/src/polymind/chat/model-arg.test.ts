import { describe, expect, it } from "vitest";
import { modelRefOf, resolveModelArg } from "./model-arg.ts";

const models = [
  { id: "auto", provider: "polymind", name: "Auto (free first)", available: true },
  { id: "gpt-oss-120b", provider: "openai", name: "gpt-oss 120B", available: false },
  { id: "gpt-oss-120b", provider: "ovh", name: "gpt-oss 120B", available: true },
  { id: "sonnet", provider: "claude-cli", name: "Claude Sonnet", available: true },
];

describe("resolveModelArg", () => {
  it("accepts a full provider/model id and reports a missing key", () => {
    expect(resolveModelArg(models, "openai/gpt-oss-120b")).toEqual({ kind: "ok", ref: "openai/gpt-oss-120b", available: false });
  });
  it("accepts a unique short name", () => {
    expect(resolveModelArg(models, "sonnet")).toEqual({ kind: "ok", ref: "claude-cli/sonnet", available: true });
  });
  it("asks for the full name when several match", () => {
    const r = resolveModelArg(models, "gpt-oss-120b");
    expect(r.kind).toBe("ambiguous");
    expect(r.kind === "ambiguous" && r.suggestions[0]).toBe("ovh/gpt-oss-120b");
  });
  it("rejects an unknown id with suggestions", () => {
    const r = resolveModelArg(models, "nosuch/model");
    expect(r.kind).toBe("unknown");
    expect(r.kind === "unknown" && r.suggestions.length).toBeGreaterThan(0);
  });
  it("passes aliases, auto and presets through", () => {
    expect(resolveModelArg(models, "@fast").kind).toBe("ok");
    expect(resolveModelArg(models, "auto")).toEqual({ kind: "ok", ref: "auto", available: true });
    expect(resolveModelArg(models, "preset/coding").kind).toBe("ok");
  });
  it("lets the server decide when there is no catalog", () => {
    expect(resolveModelArg([], "groq/llama-3.3-70b")).toEqual({ kind: "ok", ref: "groq/llama-3.3-70b", available: true });
  });
  it("matches case-insensitively and ignores surrounding spaces", () => {
    expect(resolveModelArg(models, "  OVH/GPT-OSS-120B ")).toEqual({ kind: "ok", ref: "ovh/gpt-oss-120b", available: true });
  });
  it("suggests models that share a word when nothing contains the text", () => {
    const r = resolveModelArg(models, "gpt-x");
    expect(r.kind).toBe("unknown");
    expect(r.kind === "unknown" && r.suggestions).toEqual(["openai/gpt-oss-120b", "ovh/gpt-oss-120b"]);
  });
  it("lists refs that resolve back to the same model", () => {
    for (const m of models.filter((e) => e.id !== "auto")) {
      const r = resolveModelArg(models, modelRefOf(m));
      expect(r.kind === "ok" && r.ref).toBe(modelRefOf(m));
    }
    expect(modelRefOf({ id: "openai/gpt", provider: "openai" })).toBe("openai/gpt");
  });
});
