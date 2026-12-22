import { describe, expect, it } from "vitest";
import { approvalSummaryTr } from "./approval-summary.ts";

describe("approvalSummaryTr", () => {
  it("translates the verb and keeps the argument", () => {
    expect(approvalSummaryTr("Run: git status")).toBe("Çalıştır: git status");
    expect(approvalSummaryTr("Edit src/main.rs")).toBe("Düzenle: src/main.rs");
    expect(approvalSummaryTr("Write notes/a b.md")).toBe("Yaz: notes/a b.md");
    expect(approvalSummaryTr("Fetch https://example.com/x")).toBe("Getir: https://example.com/x");
    expect(approvalSummaryTr("Search: rust async")).toBe("Web'de ara: rust async");
    expect(approvalSummaryTr("Open https://a.test in browser")).toBe("Tarayıcıda aç: https://a.test");
    expect(approvalSummaryTr("Update todo list (3 items)")).toBe("Yapılacaklar listesini güncelle (3 öğe)");
  });

  it("prefers the specific form over the general one", () => {
    expect(approvalSummaryTr("Read output of job-1")).toBe("Çıktıyı oku: job-1");
    expect(approvalSummaryTr("Read README.md")).toBe("Oku: README.md");
    expect(approvalSummaryTr("Run 3 sub-agents in parallel")).toBe("3 alt ajanı paralel çalıştır");
    expect(approvalSummaryTr("Search knowledge: invoices")).toBe("Bilgi tabanında ara: invoices");
  });

  it("leaves unknown summaries (MCP tools, raw tool calls) unchanged", () => {
    expect(approvalSummaryTr("github › create_issue title=x")).toBe("github › create_issue title=x");
    expect(approvalSummaryTr("Unknown")).toBe("Unknown");
  });
});
