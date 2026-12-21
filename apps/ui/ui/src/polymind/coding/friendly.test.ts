import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { friendlyCheckpointLabel, friendlySummary, friendlyToolName, isBeforeToolCheckpoint } from "./friendly.ts";

describe("friendly names", () => {
  it("names tools and checkpoints in English", () => {
    locale.value = "en";
    expect(friendlyToolName("edit_file")).toBe("Edit file");
    expect(friendlyToolName("some_plugin_tool")).toBe("some_plugin_tool");
    expect(friendlyCheckpointLabel("before edit_file")).toBe("Before file edit");
    expect(friendlyCheckpointLabel("ide: before revert")).toBe("ide: before revert");
    expect(friendlyCheckpointLabel(null)).toBeNull();
    expect(friendlySummary("Edit src/a.rs")).toBe("Edit src/a.rs");
  });

  it("names tools, summaries and checkpoints in Turkish", () => {
    locale.value = "tr";
    expect(friendlyToolName("edit_file")).toBe("Dosya düzenleme");
    expect(friendlyCheckpointLabel("before edit_file")).toBe("Dosya düzenleme öncesi");
    expect(friendlySummary("Edit src/a.rs")).toBe("Düzenle: src/a.rs");
    expect(friendlySummary("Run: ls -la")).toBe("Çalıştır: ls -la");
  });

  it("knows a checkpoint taken before a tool call", () => {
    expect(isBeforeToolCheckpoint("before edit_file")).toBe(true);
    expect(isBeforeToolCheckpoint("ide: before revert")).toBe(false);
    expect(isBeforeToolCheckpoint(null)).toBe(false);
  });
});
