import { describe, expect, it } from "vitest";
import {
  appStateKind,
  checkStatusKind,
  fixKey,
  formatBytes,
  formatDuration,
  parsePort,
  presetKey,
  setMatrixKey,
} from "./logic.ts";
import { ACCESS_STRINGS } from "./strings.ts";

describe("access logic", () => {
  it("formats sizes and durations", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(5 * 1024 * 1024)).toBe("5.0 MB");
    expect(formatBytes(null)).toBe("");
    expect(formatDuration(450)).toBe("450 ms");
    expect(formatDuration(65_000)).toBe("1 min 5 s");
    expect(formatDuration(-1)).toBe("");
  });

  it("maps states to status kinds", () => {
    expect(appStateKind("ok")).toBe("ok");
    expect(appStateKind("off")).toBe("muted");
    expect(appStateKind("error")).toBe("danger");
    expect(checkStatusKind("missing")).toBe("warn");
  });

  it("validates ports", () => {
    expect(parsePort("4141")).toBe(4141);
    expect(parsePort(" 8080 ")).toBe(8080);
    for (const bad of ["80", "70000", "abc", "", "41.5"]) {
      expect(parsePort(bad)).toBeNull();
    }
  });

  it("keeps wide and narrow permission switches consistent", () => {
    const base = { readProject: true, readAll: false, editProject: false, editAll: false, executeSafe: false, executeAll: false };
    expect(setMatrixKey(base, "editAll", true)).toMatchObject({ editAll: true, editProject: true });
    expect(setMatrixKey({ ...base, editProject: true, editAll: true }, "editProject", false)).toMatchObject({ editAll: false, editProject: false });
    expect(setMatrixKey(base, "executeAll", true)).toMatchObject({ executeSafe: true });
  });

  it("builds string keys for presets and fixes that exist in the strings", () => {
    expect(presetKey("read-only", "name")).toBe("rolRead_only");
    expect(presetKey("coder", "desc")).toBe("rolDescCoder");
    for (const id of ["read-only", "coder", "full"]) {
      expect(ACCESS_STRINGS).toHaveProperty(presetKey(id, "name"));
      expect(ACCESS_STRINGS).toHaveProperty(presetKey(id, "desc"));
    }
    expect(fixKey({ id: "git", status: "missing" })).toBe("infFix_git_missing");
    expect(fixKey({ id: "keychain", status: "warn", detail: "no-dbus" })).toBe("infFix_keychain_warn_no_dbus");
    expect(fixKey({ id: "keychain", status: "warn", detail: "no-keyring" })).toBe("infFix_keychain_warn_no_keyring");
    expect(fixKey({ id: "keychain", status: "error", detail: "security" })).toBe("infFix_keychain_error");
    for (const k of ["infFix_git_missing", "infFix_keychain_warn_no_dbus", "infFix_node_error", "infFix_ollama_warn"]) {
      expect(ACCESS_STRINGS).toHaveProperty(k);
    }
  });

  it("has a Turkish text for every English text", () => {
    for (const [key, [en, tr]] of Object.entries(ACCESS_STRINGS)) {
      expect(en.length, key).toBeGreaterThan(0);
      expect(tr.length, key).toBeGreaterThan(0);
      // placeholders must survive the translation
      const holes = (s: string) => (s.match(/\{[a-z]+\}/g) ?? []).sort().join(",");
      expect(holes(tr), key).toBe(holes(en));
    }
  });
});
