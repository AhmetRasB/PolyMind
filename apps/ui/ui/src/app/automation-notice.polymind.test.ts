// A result delivered as an app notification shows as a toast that opens its automation.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ToastOptions } from "../lib/toast.ts";

const locale = vi.hoisted(() => ({ current: "en" }));
vi.mock("../lib/reactive/i18n.ts", async (original) => ({
  ...(await original<typeof import("../lib/reactive/i18n.ts")>()),
  getLocale: () => locale.current,
}));
const shown = vi.hoisted(() => [] as ToastOptions[]);
vi.mock("../lib/toast.ts", () => ({ showToast: (options: ToastOptions) => shown.push(options) }));

import { AUTOMATION_NOTICE_EVENT, bindAutomationNotices } from "./automation-notice.ts";

function setup(visibilityState = "visible") {
  vi.stubGlobal("document", { visibilityState });
  let emit = (_event: { event: string; payload?: unknown }) => {};
  const opened: string[] = [];
  const stop = bindAutomationNotices(
    {
      subscribeEvents: (listener: typeof emit) => ((emit = listener), () => (emit = () => {})),
    } as never,
    (jobId) => opened.push(jobId),
  );
  return {
    opened,
    stop,
    send: (payload: unknown, event = AUTOMATION_NOTICE_EVENT) => emit({ event, payload }),
  };
}

afterEach(() => {
  shown.length = 0;
  locale.current = "en";
  vi.unstubAllGlobals();
});

describe("automation notices", () => {
  it("shows the name and the answer, and opens the automation", () => {
    const w = setup();
    w.send({ jobId: "j1", name: "Morning news", text: "Three new items", ts: 1 });
    expect(shown).toHaveLength(1);
    expect(shown[0]).toMatchObject({
      message: "Morning news",
      description: "Three new items",
      severity: "info",
    });
    expect(shown[0]!.durationMs).toBeGreaterThan(0);
    shown[0]!.onAction?.();
    expect(w.opened).toEqual(["j1"]);
    w.stop();
    w.send({ jobId: "j1", name: "Morning news", text: "Later" });
    expect(shown).toHaveLength(1);
  });

  it("shows a failed run as an error with its reason, in the UI language", () => {
    const w = setup();
    const failed = { jobId: "j1", name: "Morning news", status: "error", ts: 1 };
    w.send({ ...failed, text: "Pick another model." });
    expect(shown[0]).toMatchObject({
      message: "Automation failed: Morning news",
      description: "Pick another model.",
      severity: "error",
    });
    shown[0]!.onAction?.();
    expect(w.opened).toEqual(["j1"]);
    locale.current = "tr";
    w.send({ ...failed, text: "" });
    expect(shown[1]).toMatchObject({
      message: "Otomasyon başarısız oldu: Morning news",
      severity: "error",
    });
    expect(shown[1]!.description).toBeUndefined();
  });

  it("keeps a result that arrives while the window is hidden, and cuts a long one", () => {
    setup("hidden").send({ jobId: "j1", name: "", text: "😀".repeat(500) });
    expect(shown[0]!.durationMs).toBeNull();
    expect(shown[0]!.message).toBe("j1");
    expect([...shown[0]!.description!]).toHaveLength(280);
  });

  it("ignores other events and broken payloads", () => {
    const w = setup();
    w.send({ jobId: "j1", name: "n", text: "t" }, "cron");
    for (const bad of [
      null,
      undefined,
      {},
      { jobId: "j1" },
      { jobId: "j1", text: "  " },
      { jobId: 1, text: "t" },
    ]) {
      w.send(bad);
    }
    expect(shown).toEqual([]);
  });
});
