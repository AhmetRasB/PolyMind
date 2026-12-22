import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { friendlyCheckpointLabel, friendlySummary, friendlyToolName, friendlyWarning, isBeforeToolCheckpoint } from "./friendly.ts";

describe("friendly names", () => {
  it("names tools and checkpoints in English", () => {
    locale.value = "en";
    expect(friendlyToolName("edit_file")).toBe("Edit file");
    expect(friendlyToolName("some_plugin_tool")).toBe("some_plugin_tool");
    expect(friendlyCheckpointLabel("before edit_file")).toBe("Before file edit");
    expect(friendlyCheckpointLabel("ide: before revert")).toBe("Before revert (Code view)");
    expect(friendlyCheckpointLabel("edit_file")).toBe("After file edit");
    expect(friendlyCheckpointLabel("my own label")).toBe("my own label");
    expect(friendlyCheckpointLabel(null)).toBeNull();
    expect(friendlySummary("Edit src/a.rs")).toBe("Edit src/a.rs");
  });

  it("names tools, summaries and checkpoints in Turkish", () => {
    locale.value = "tr";
    expect(friendlyToolName("edit_file")).toBe("Dosya düzenleme");
    expect(friendlyCheckpointLabel("before edit_file")).toBe("Dosya düzenleme öncesi");
    expect(friendlyCheckpointLabel("edit_file")).toBe("Dosya düzenleme sonrası");
    expect(friendlyCheckpointLabel("before discard")).toBe("Git geri alma öncesi (Kod görünümü)");
    expect(friendlySummary("Edit src/a.rs")).toBe("Düzenle: src/a.rs");
    expect(friendlySummary("Run: ls -la")).toBe("Çalıştır: ls -la");
    // same wording as the approval history rows
    expect(friendlySummary("Read output of job-1")).toBe("Çıktıyı oku: job-1");
    expect(friendlySummary("Open https://x.test in browser")).toBe("Tarayıcıda aç: https://x.test");
    expect(friendlySummary("Grep `todo`")).toBe("İçerikte ara (grep): `todo`");
    expect(friendlySummary("Something new")).toBe("Something new");
    locale.value = "tr-TR";
    expect(friendlySummary("Edit a")).toBe("Düzenle: a");
    locale.value = "tr";
    expect(friendlyWarning("This action is classified as dangerous.")).toBe("Bu işlem tehlikeli olarak sınıflandırıldı.");
    expect(friendlyWarning("Something else")).toBe("Something else");
    expect(friendlyWarning(null)).toBeNull();
  });

  it("knows a checkpoint taken before a tool call", () => {
    expect(isBeforeToolCheckpoint("before edit_file")).toBe(true);
    expect(isBeforeToolCheckpoint("ide: before revert")).toBe(false);
    expect(isBeforeToolCheckpoint("before discard")).toBe(false);
    expect(isBeforeToolCheckpoint(null)).toBe(false);
  });
});
